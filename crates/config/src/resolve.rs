//! Following `extends`, resolving tags and validating the schema.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mttx_domain::{SecretInfo, SecretName, SecretRef, SecretVersion, Sha256};
use serde::de::IntoDeserializer;
use serde_json::Value;

use crate::files::ConfigFiles;
use mttx_config_schema::{
    ASSET_POINTERS, AndroidPolicy, ApplePolicy, ApplePolicyContent, AssetFile,
    DefinitionSourceSpec, PolicyEntry, PolicySource, PolicySpec, ResolvedConfig, ServerContext,
    SourceConfig, WindowsPolicy, WindowsPolicyContent, is_image,
};
use mttx_domain::Issue;
use mttx_policy::{
    Catalog, DocumentKind, Invalid, compile_apple_yaml, compile_windows, parse_policy,
};
use mttx_source::{Diagnostic, Diagnostics, SourceFile, Span};

use mttx_source::{MapEntry, Node, NodeKind, parse_document, pointer_span, serde_error_span};

/// What a policy entry's file is, once its entry and extension are read.
enum PolicyKind {
    Android,
    Windows,
    Apple(apple_dm_policy::ApplePolicyKind),
}

/// A secret reference found while resolving, with the location it appeared at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretRefSite {
    /// The referenced secret version.
    pub reference: SecretRef,
    /// Where the reference was written.
    pub span: Span,
}

impl SecretRefSite {
    pub fn name(&self) -> &SecretName {
        &self.reference.name
    }
}

/// Where an asset came from on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetPath {
    pub path: PathBuf,
    pub file: AssetFile,
}

/// A definition source as a configuration lists it, and the directory its `path` resolves from:
/// the directory of the file that lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefinitionSpecSite {
    pub spec: DefinitionSourceSpec,
    pub base: PathBuf,
}

/// A successfully resolved configuration and the facts discovered on the way.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    /// The validated configuration document. Its definition bundles are attached by the client
    /// before it is deployed, so `config.definitions` is empty until then.
    pub config: ResolvedConfig,
    /// The local path of each policy in `config.policies`, in the same order.
    pub policy_paths: Vec<PathBuf>,
    /// Every secret reference in the document, in source order.
    pub secret_refs: Vec<SecretRefSite>,
    /// Unique binary assets referenced by the document, with their local source paths.
    pub asset_paths: Vec<AssetPath>,
    /// Definition sources the configuration lists, to be fetched or read and bundled.
    pub definition_specs: Vec<DefinitionSpecSite>,
    /// All files consulted during resolution, for rendering diagnostics later.
    pub sources: Vec<SourceFile>,
    /// Non-blocking warnings discovered while resolving.
    pub warnings: Vec<Diagnostic>,
}

impl Resolved {
    /// The unique binary assets the document references.
    pub fn assets(&self) -> impl Iterator<Item = &AssetFile> {
        self.asset_paths.iter().map(|asset| &asset.file)
    }

    /// Check every secret reference against the secrets the server knows about.
    ///
    /// A reference must point at the latest live version of an existing secret.
    pub fn check_secrets(&self, known: &[SecretInfo]) -> Diagnostics {
        let mut diagnostics = Vec::new();
        for site in &self.secret_refs {
            let Some(info) = known
                .iter()
                .find(|info| info.name == site.reference.name && info.deleted_at.is_none())
            else {
                diagnostics.push(
                    Diagnostic::new(
                        "missing-secret",
                        format!("secret `{}` does not exist", site.reference.name),
                        site.span.clone(),
                    )
                    .with_help(format!(
                        "create it with `mttx secret create {}`",
                        site.reference.name
                    )),
                );
                continue;
            };
            if site.reference.version != info.latest_version {
                diagnostics.push(
                    Diagnostic::new(
                        "stale-secret",
                        format!(
                            "secret `{}` is referenced at version {}, but the latest live version is {}",
                            site.reference.name, site.reference.version, info.latest_version
                        ),
                        site.span.clone(),
                    )
                    .with_help(format!(
                        "update the reference to `!Secret {}@{}`",
                        site.reference.name, info.latest_version
                    )),
                );
            }
        }
        Diagnostics::from_parts(diagnostics, self.sources.clone())
    }
}

/// Resolve and validate a configuration file and everything it extends or references.
pub fn resolve(path: impl AsRef<Path>, files: &dyn ConfigFiles) -> Result<Resolved, Diagnostics> {
    let path = path.as_ref();
    let mut resolver = Resolver {
        files,
        diagnostics: Vec::new(),
        warnings: Vec::new(),
        sources: Vec::new(),
        cache: BTreeMap::new(),
        loading: Vec::new(),
        secret_refs: Vec::new(),
        asset_paths: Vec::new(),
        root_path: path.to_path_buf(),
    };

    let merged = resolver.resolve_file(path, None);
    let mut config = None;
    let mut policy_paths = Vec::new();

    if let Some(root) = merged {
        let mut path_stack = Vec::new();
        let resolved_node = resolver.resolve_tags(root, &mut path_stack);
        let policy_spans = policy_entry_spans(&resolved_node);
        let mut definition_specs = Vec::new();

        let mut conversion_diagnostics = Vec::new();
        if let Some(value) = resolved_node.to_json(&mut conversion_diagnostics) {
            resolver.diagnostics.extend(conversion_diagnostics);
            match deserialize_source(value) {
                Ok(source) => {
                    let (policies, paths) = resolver.load_policies(source.policies, &policy_spans);
                    policy_paths = paths;
                    definition_specs =
                        resolver.definition_specs(source.definitions, &resolved_node);
                    let parsed = ResolvedConfig {
                        tenant: source.tenant,
                        policies,
                        definitions: Vec::new(),
                    };
                    let issues = parsed.validate(&ServerContext::Unknown).map_or_else(
                        |issues| issues,
                        mttx_config_schema::Validated::into_warnings,
                    );
                    for issue in issues {
                        let span = pointer_span(&resolved_node, &issue.pointer)
                            .unwrap_or_else(|| resolved_node.span.clone());
                        let diagnostic = Diagnostic::from_issue(issue, span);
                        if diagnostic.issue.is_error() {
                            resolver.diagnostics.push(diagnostic);
                        } else {
                            resolver.warnings.push(diagnostic);
                        }
                    }
                    config = Some(parsed);
                }
                Err(error) => {
                    let path = error.path().clone();
                    let inner_message = error.inner().to_string();
                    let message = error.to_string();
                    let span = serde_error_span(&resolved_node, &path, &inner_message);
                    let mut diagnostic = Diagnostic::new(schema_code(&path), message, span);
                    if let Some(help) = plain_only_help(&path, &inner_message) {
                        diagnostic = diagnostic.with_help(help);
                    }
                    if let Some(help) = definition_help(&path) {
                        diagnostic = diagnostic.with_help(help);
                    }
                    resolver.diagnostics.push(diagnostic);
                }
            }
        } else {
            resolver.diagnostics.extend(conversion_diagnostics);
        }

        if resolver.diagnostics.is_empty()
            && let Some(config) = config
        {
            return Ok(Resolved {
                config,
                policy_paths,
                secret_refs: resolver.secret_refs,
                asset_paths: resolver.asset_paths,
                definition_specs,
                sources: resolver.sources,
                warnings: resolver.warnings,
            });
        }
    }

    Err(Diagnostics::from_parts(
        resolver.diagnostics,
        resolver.sources,
    ))
}

const SECRET_HELP: &str = "write !Secret name@1, or {\"$secret\": \"name\", \"version\": 1}";

/// The secret reference a node spells: `name@version` text (from `!Secret` or
/// `{"$secret": "name@version"}`), or an object whose `$secret` is the name and whose
/// `version` is a separate number.
fn secret_reference(node: &Node) -> Result<SecretRef, Box<Diagnostic>> {
    let invalid = |message: String| {
        Box::new(Diagnostic::new("invalid-tag", message, node.span.clone()).with_help(SECRET_HELP))
    };
    let (text, version) = match &node.kind {
        NodeKind::String(text) => (text.as_str(), None),
        NodeKind::Map(entries) => {
            let mut name = None;
            let mut version = None;
            for entry in entries {
                match entry.key.as_str() {
                    "$secret" => name = Some(&entry.value),
                    "version" => version = Some(&entry.value),
                    key => {
                        return Err(Box::new(
                            Diagnostic::new(
                                "invalid-tag",
                                format!("unknown key `{key}` in secret reference"),
                                entry.key_span.clone(),
                            )
                            .with_help("a secret reference has only `$secret` and `version`"),
                        ));
                    }
                }
            }
            let text = name
                .and_then(|value| value.as_string())
                .ok_or_else(|| invalid("`$secret` expects a secret name string".to_owned()))?;
            (text, version)
        }
        _ => return Err(invalid("`!Secret` expects a secret reference".to_owned())),
    };

    let Some(version_node) = version else {
        if text.contains('@') {
            return SecretRef::parse(text)
                .map_err(|error| invalid(format!("invalid secret reference `{text}`: {error}")));
        }
        let name = SecretName::parse(text)
            .map_err(|error| invalid(format!("invalid secret name `{text}`: {error}")))?;
        return Err(Box::new(
            Diagnostic::new(
                "secret-version-required",
                format!("secret `{name}` must name a version"),
                node.span.clone(),
            )
            .with_help(format!("write !Secret {name}@1")),
        ));
    };
    let name = SecretName::parse(text)
        .map_err(|error| invalid(format!("invalid secret name `{text}`: {error}")))?;
    let number = match &version_node.kind {
        NodeKind::Int(value) => u32::try_from(*value).ok(),
        _ => None,
    };
    let version = number
        .and_then(|number| SecretVersion::new(number).ok())
        .ok_or_else(|| {
            Box::new(
                Diagnostic::new(
                    "invalid-tag",
                    "secret version must be a positive integer",
                    version_node.span.clone(),
                )
                .with_help("for example \"version\": 1"),
            )
        })?;
    Ok(SecretRef::new(name, version))
}

/// The resolved form of a secret reference: `{"$secret": name, "version": n}`.
fn secret_node(reference: &SecretRef, span: Span) -> Node {
    Node::new(
        NodeKind::Map(vec![
            MapEntry {
                key: "$secret".to_owned(),
                key_span: span.clone(),
                value: Node::new(NodeKind::String(reference.name.to_string()), span.clone()),
            },
            MapEntry {
                key: "version".to_owned(),
                key_span: span.clone(),
                value: Node::new(
                    NodeKind::Int(i64::from(reference.version.get())),
                    span.clone(),
                ),
            },
        ]),
        span,
    )
}

fn deserialize_source(
    value: Value,
) -> Result<SourceConfig, serde_path_to_error::Error<serde_json::Error>> {
    let deserializer = value.into_deserializer();
    serde_path_to_error::deserialize(deserializer)
}

/// The code for a schema error. Errors in a policy entry keep the code of the field they
/// are about, so an unknown kind is `policy-invalid-kind`.
fn schema_code(path: &serde_path_to_error::Path) -> &'static str {
    let mut segments = path.iter();
    let in_policies = matches!(segments.next(), Some(serde_path_to_error::Segment::Map { key }) if key == "policies")
        && matches!(
            segments.next(),
            Some(serde_path_to_error::Segment::Seq { .. })
        );
    match segments.next() {
        Some(serde_path_to_error::Segment::Map { key }) if in_policies => match key.as_str() {
            "kind" => "policy-invalid-kind",
            "conditions" => "policy-invalid-condition",
            _ => "schema",
        },
        _ => "schema",
    }
}

/// The help for a `definitions:` entry that matches none of the forms.
fn definition_help(path: &serde_path_to_error::Path) -> Option<&'static str> {
    let mut segments = path.iter();
    let in_definitions = matches!(
        segments.next(),
        Some(serde_path_to_error::Segment::Map { key }) if key == "definitions"
    );
    in_definitions.then_some(
        "each entry is `github: owner/repo@MAJOR.MINOR.PATCH`, `git: <url>` with `rev: <tag or commit>`, or `path: <directory>`",
    )
}

/// The location of each `policies:` entry, in order, before the entries are read.
fn policy_entry_spans(root: &Node) -> Vec<Span> {
    let NodeKind::Map(entries) = &root.kind else {
        return Vec::new();
    };
    let Some(entry) = entries.iter().find(|entry| entry.key == "policies") else {
        return Vec::new();
    };
    match &entry.value.kind {
        NodeKind::Seq(items) => items.iter().map(|item| item.span.clone()).collect(),
        _ => Vec::new(),
    }
}

/// The help for a `!Secret` written where only plain text is accepted.
fn plain_only_help(path: &serde_path_to_error::Path, inner_message: &str) -> Option<String> {
    let Some(serde_path_to_error::Segment::Map { key }) = path.iter().next_back() else {
        return None;
    };
    let plain_only = matches!(key.as_str(), "issuer" | "client_id" | "audience" | "domain");
    (plain_only && inner_message.starts_with("invalid type: map"))
        .then(|| format!("`{key}` is plain text; only `client_secret` takes a secret reference"))
}

struct Resolver<'a> {
    files: &'a dyn ConfigFiles,
    diagnostics: Vec<Diagnostic>,
    warnings: Vec<Diagnostic>,
    sources: Vec<SourceFile>,
    cache: BTreeMap<PathBuf, Option<Node>>,
    loading: Vec<(PathBuf, PathBuf)>,
    secret_refs: Vec<SecretRefSite>,
    asset_paths: Vec<AssetPath>,
    root_path: PathBuf,
}

impl Resolver<'_> {
    /// Checks each definition source in `definitions:`. Its `path` resolves from the file that lists it.
    fn definition_specs(
        &mut self,
        specs: Vec<DefinitionSourceSpec>,
        root: &Node,
    ) -> Vec<DefinitionSpecSite> {
        let mut sites = Vec::with_capacity(specs.len());
        for (index, spec) in specs.into_iter().enumerate() {
            let span = pointer_span(root, &format!("/definitions/{index}"))
                .unwrap_or_else(|| root.span.clone());
            if let Some(problem) = spec.problem() {
                self.diagnostics
                    .push(Diagnostic::new("schema", problem, span));
                continue;
            }
            let base = span
                .file
                .parent()
                .unwrap_or_else(|| Path::new(""))
                .to_path_buf();
            sites.push(DefinitionSpecSite { spec, base });
        }
        sites
    }

    /// Load each policy file listed in `policies:`. `spans` locate the entries in
    /// order, so a path resolves from the file that listed it.
    fn load_policies(
        &mut self,
        specs: Vec<PolicySpec>,
        spans: &[Span],
    ) -> (Vec<PolicyEntry>, Vec<PathBuf>) {
        let root_dir = self
            .root_path
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf();
        specs
            .into_iter()
            .zip(spans)
            .filter_map(|(spec, span)| {
                let path = policy_path(&spec.path, span);
                self.load_policy(spec, span, &root_dir)
                    .map(|entry| (entry, path))
            })
            .unzip()
    }

    fn policy_source_key(
        &mut self,
        key: String,
        entry_span: &Span,
        raw_path: &str,
    ) -> Option<PolicySource> {
        match PolicySource::try_from(key) {
            Ok(source) => Some(source),
            Err(error) => {
                self.diagnostics.push(Diagnostic::new(
                    "policy-invalid-source",
                    format!("{raw_path}: {error}"),
                    entry_span.clone(),
                ));
                None
            }
        }
    }

    fn load_policy(
        &mut self,
        spec: PolicySpec,
        entry_span: &Span,
        root_dir: &Path,
    ) -> Option<PolicyEntry> {
        let PolicySpec {
            path: raw_path,
            kind: explicit_kind,
            raw: send_raw,
            conditions,
            validate,
        } = spec;
        // Like `extends` and `!File`, policy paths resolve from the file that lists them, which
        // may be an extended file in another directory.
        let joined = policy_path(&raw_path, entry_span);
        let source = policy_source(&joined, root_dir, &raw_path);

        let classified = match (DocumentKind::from_path(&joined), explicit_kind) {
            (Some(DocumentKind::WindowsPolicy), _) => PolicyKind::Windows,
            (_, Some(kind)) => PolicyKind::Apple(kind),
            (Some(DocumentKind::AppleProfile), None) => {
                PolicyKind::Apple(apple_dm_policy::ApplePolicyKind::Profile)
            }
            (Some(DocumentKind::AppleYaml), None) => {
                PolicyKind::Apple(apple_dm_policy::ApplePolicyKind::YamlProfile)
            }
            (Some(DocumentKind::AppleDeclaration), None) => {
                PolicyKind::Apple(apple_dm_policy::ApplePolicyKind::Declaration)
            }
            (Some(DocumentKind::AndroidPolicy), None) => PolicyKind::Android,
            (None, None) => {
                self.diagnostics.push(
                    Diagnostic::new(
                        "policy-unclassified",
                        format!("cannot classify policy `{raw_path}` from its file extension"),
                        entry_span.clone(),
                    )
                    .with_help(
                        "add `kind: declaration` or `kind: certificate` to the policy entry",
                    ),
                );
                return None;
            }
        };

        let bytes = match self.files.read(&joined) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.diagnostics.push(
                    Diagnostic::new(
                        "io",
                        format!("could not read policy `{raw_path}`: {error}"),
                        entry_span.clone(),
                    )
                    .with_help(format!("resolved path: {}", joined.display())),
                );
                return None;
            }
        };

        let kind = match classified {
            PolicyKind::Android => {
                let contents = match String::from_utf8(bytes) {
                    Ok(contents) => contents,
                    Err(_) => {
                        self.diagnostics.push(Diagnostic::new(
                            "non-utf8",
                            format!("policy `{raw_path}` is not valid UTF-8"),
                            entry_span.clone(),
                        ));
                        return None;
                    }
                };
                if !self.sources.iter().any(|existing| existing.path == joined) {
                    self.sources
                        .push(SourceFile::new(joined.clone(), contents.clone()));
                }
                let json = joined
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
                let document = match android_dm_policy::PolicyDocument::parse(&contents, json) {
                    Ok(document) => {
                        if let Err(issues) = document.validate() {
                            for issue in issues {
                                self.diagnostics.push(prefixed_diagnostic(
                                    &raw_path,
                                    issue,
                                    entry_span.clone(),
                                ));
                            }
                            return None;
                        }
                        document
                    }
                    Err(issue) => {
                        self.diagnostics.push(prefixed_diagnostic(
                            &raw_path,
                            issue,
                            entry_span.clone(),
                        ));
                        return None;
                    }
                };
                let source = self.policy_source_key(
                    document.id.clone().unwrap_or(source),
                    entry_span,
                    &raw_path,
                )?;
                return Some(PolicyEntry::Android(AndroidPolicy {
                    source,
                    document,
                    validate,
                }));
            }
            PolicyKind::Windows => {
                if explicit_kind.is_some() {
                    self.diagnostics.push(Diagnostic::new(
                        "policy-invalid-kind",
                        format!("{raw_path}: `kind` only applies to Apple policies"),
                        entry_span.clone(),
                    ));
                    return None;
                }
                if send_raw {
                    self.diagnostics.push(Diagnostic::new(
                        "policy-invalid-kind",
                        format!("{raw_path}: `raw` only applies to Apple profiles"),
                        entry_span.clone(),
                    ));
                    return None;
                }
                if conditions.is_some() {
                    self.diagnostics.push(
                        Diagnostic::new(
                            "policy-invalid-condition",
                            format!("{raw_path}: conditions are only supported for Apple policies for now"),
                            entry_span.clone(),
                        )
                        .with_help("remove `conditions`; the policy applies to every Windows device it is deployed to"),
                    );
                    return None;
                }
                if validate
                    && !self.check_document(
                        DocumentKind::WindowsPolicy,
                        &joined,
                        &raw_path,
                        &bytes,
                        entry_span,
                        |document| {
                            compile_windows(document, &Catalog::default(), "check").map(drop)
                        },
                    )
                {
                    return None;
                }
                let source = self.policy_source_key(source, entry_span, &raw_path)?;
                return Some(PolicyEntry::Windows(WindowsPolicy {
                    source,
                    windows: WindowsPolicyContent { bytes },
                    validate,
                }));
            }
            PolicyKind::Apple(kind) => kind,
        };

        match kind {
            apple_dm_policy::ApplePolicyKind::Profile => {
                if validate {
                    match apple_dm_policy::validate_profile(&bytes) {
                        Ok(info) => {
                            if !send_raw && !info.is_signed {
                                self.warnings.push(Diagnostic::warning(
                                    "unverified-profile",
                                    format!(
                                        "profile `{raw_path}` is unsigned and will be signed by the tenant CA; devices will show it as unverified unless `raw: true` is set"
                                    ),
                                    entry_span.clone(),
                                ));
                            }
                        }
                        Err(issues) => {
                            for issue in issues {
                                self.diagnostics.push(prefixed_diagnostic(
                                    &raw_path,
                                    issue,
                                    entry_span.clone(),
                                ));
                            }
                            return None;
                        }
                    }
                }
            }
            apple_dm_policy::ApplePolicyKind::YamlProfile => {
                if send_raw {
                    self.diagnostics.push(Diagnostic::new(
                        "policy-invalid-kind",
                        format!("{raw_path}: `raw` doesn't apply to YAML profiles, which are compiled into a profile"),
                        entry_span.clone(),
                    ));
                    return None;
                }
                if validate
                    && !self.check_document(
                        DocumentKind::AppleYaml,
                        &joined,
                        &raw_path,
                        &bytes,
                        entry_span,
                        |document| {
                            compile_apple_yaml(document, &Catalog::default(), "check").map(drop)
                        },
                    )
                {
                    return None;
                }
            }
            apple_dm_policy::ApplePolicyKind::Declaration => {
                if let Err(issue) = apple_dm_policy::validate_declaration(&bytes) {
                    self.diagnostics.push(prefixed_diagnostic(
                        &raw_path,
                        issue,
                        entry_span.clone(),
                    ));
                    return None;
                }
            }
            apple_dm_policy::ApplePolicyKind::Certificate => {
                if validate && let Err(issue) = apple_dm_policy::validate_certificate(&bytes) {
                    self.diagnostics.push(prefixed_diagnostic(
                        &raw_path,
                        issue,
                        entry_span.clone(),
                    ));
                    return None;
                }
            }
        }

        let source = self.policy_source_key(source, entry_span, &raw_path)?;
        Some(PolicyEntry::Apple(ApplePolicy {
            source,
            kind,
            raw: send_raw,
            conditions,
            content: ApplePolicyContent::from_bytes(bytes),
            validate,
        }))
    }

    /// Parses a YAML or Windows policy and compiles it without definitions, reporting every
    /// structural problem at its place in the file. Whether the policy matches the definitions
    /// is checked by the server when it is deployed. Returns whether the policy is valid.
    fn check_document(
        &mut self,
        kind: DocumentKind,
        path: &Path,
        raw_path: &str,
        bytes: &[u8],
        entry_span: &Span,
        compile: impl FnOnce(&Node) -> Result<(), Vec<Invalid>>,
    ) -> bool {
        if !self.sources.iter().any(|existing| existing.path == path) {
            self.sources.push(SourceFile::new(
                path.to_path_buf(),
                String::from_utf8_lossy(bytes).into_owned(),
            ));
        }
        let document = match parse_policy(kind, path, bytes, 0) {
            Ok(parsed) => parsed.document,
            Err(diagnostics) => {
                self.diagnostics.extend(diagnostics);
                return false;
            }
        };
        let Err(problems) = compile(&document) else {
            return true;
        };
        for problem in problems {
            let span =
                pointer_span(&document, &problem.pointer).unwrap_or_else(|| entry_span.clone());
            let issue = Issue::error("policy-schema", problem.pointer, problem.message);
            self.diagnostics
                .push(prefixed_diagnostic(raw_path, issue, span));
        }
        false
    }

    fn resolve_file(&mut self, path: &Path, include_span: Option<Span>) -> Option<Node> {
        let canonical = match self.files.canonicalize(path) {
            Ok(canonical) => canonical,
            Err(error) => {
                let span = include_span.unwrap_or_else(|| Span::at_file_start(path.to_path_buf()));
                self.diagnostics.push(Diagnostic::new(
                    "io",
                    format!("could not read `{}`: {error}", path.display()),
                    span,
                ));
                return None;
            }
        };

        if let Some(position) = self
            .loading
            .iter()
            .position(|(loaded, _)| loaded == &canonical)
        {
            let mut chain: Vec<String> = self.loading[position..]
                .iter()
                .map(|(_, display)| display.display().to_string())
                .collect();
            chain.push(path.display().to_string());
            let span = include_span.unwrap_or_else(|| Span::at_file_start(path.to_path_buf()));
            self.diagnostics.push(
                Diagnostic::new(
                    "extends-cycle",
                    format!("extends cycle detected: {}", chain.join(" -> ")),
                    span,
                )
                .with_help("remove the circular `extends` reference"),
            );
            return None;
        }

        if let Some(cached) = self.cache.get(&canonical) {
            return cached.clone();
        }

        let bytes = match self.files.read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                let span = include_span.unwrap_or_else(|| Span::at_file_start(path.to_path_buf()));
                self.diagnostics.push(Diagnostic::new(
                    "io",
                    format!("could not read `{}`: {error}", path.display()),
                    span,
                ));
                self.cache.insert(canonical, None);
                return None;
            }
        };

        let source = match String::from_utf8(bytes) {
            Ok(source) => source,
            Err(error) => {
                let span = include_span.unwrap_or_else(|| Span::at_file_start(path.to_path_buf()));
                self.diagnostics.push(
                    Diagnostic::new(
                        "non-utf8",
                        format!(
                            "`{}` is not valid UTF-8: {}",
                            path.display(),
                            error.utf8_error()
                        ),
                        span,
                    )
                    .with_help("configuration files must be UTF-8 text"),
                );
                self.cache.insert(canonical, None);
                return None;
            }
        };

        let display = path.to_path_buf();
        if !self.sources.iter().any(|existing| existing.path == display) {
            self.sources
                .push(SourceFile::new(display.clone(), source.clone()));
        }

        self.loading.push((canonical.clone(), display.clone()));

        let parsed = parse_document(&display, &source, &mut self.diagnostics);
        let Some(mut root) = parsed else {
            self.loading.pop();
            self.cache.insert(canonical, None);
            return None;
        };

        let extends = extract_extends(&mut root, &mut self.diagnostics);
        let mut merged = root;
        for (relative_path, span) in extends {
            let parent = display.parent().unwrap_or_else(|| Path::new(""));
            let joined = if Path::new(&relative_path).is_absolute() || parent.as_os_str().is_empty()
            {
                PathBuf::from(&relative_path)
            } else {
                parent.join(&relative_path)
            };
            if let Some(extended) = self.resolve_file(&joined, Some(span)) {
                merged = self.merge_nodes(merged, extended, &mut Vec::new());
            }
        }

        self.loading.pop();
        self.cache.insert(canonical, Some(merged.clone()));
        Some(merged)
    }

    fn merge_nodes(&mut self, previous: Node, current: Node, path: &mut Vec<String>) -> Node {
        if previous.same_origin(&current) {
            return previous;
        }

        let Node {
            kind: previous_kind,
            span: previous_span,
        } = previous;
        let Node {
            kind: current_kind,
            span: current_span,
        } = current;

        match (previous_kind, current_kind) {
            (NodeKind::Map(mut previous_entries), NodeKind::Map(current_entries)) => {
                for current_entry in current_entries {
                    let key = current_entry.key.clone();
                    if let Some(existing) =
                        previous_entries.iter_mut().find(|entry| entry.key == key)
                    {
                        if existing.value.same_origin(&current_entry.value) {
                            continue;
                        }
                        path.push(key);
                        let merged =
                            self.merge_nodes(existing.value.clone(), current_entry.value, path);
                        path.pop();
                        existing.value = merged;
                    } else {
                        previous_entries.push(current_entry);
                    }
                }
                Node::new(NodeKind::Map(previous_entries), previous_span)
            }
            (previous_kind, current_kind) => {
                let path_text = if path.is_empty() {
                    "root".to_owned()
                } else {
                    path.join(".")
                };
                let message = if matches!(previous_kind, NodeKind::Seq(_))
                    && matches!(current_kind, NodeKind::Seq(_))
                {
                    format!("`{path_text}` is defined as an array in more than one file")
                } else {
                    format!("`{path_text}` is defined in more than one file")
                };
                self.diagnostics.push(
                    Diagnostic::new("extends-conflict", message, current_span.clone())
                        .with_secondary(previous_span.clone(), "previously defined here")
                        .with_help("remove the duplicate definition from one of the files"),
                );
                Node::new(previous_kind, previous_span)
            }
        }
    }

    fn resolve_tags(&mut self, node: Node, path: &mut Vec<String>) -> Node {
        let span = node.span.clone();
        match node.kind {
            NodeKind::Tagged { tag, value } => self.resolve_tag(tag, *value, span, path),
            NodeKind::Seq(items) => {
                let resolved = items
                    .into_iter()
                    .map(|item| self.resolve_tags(item, path))
                    .collect();
                Node::new(NodeKind::Seq(resolved), span)
            }
            NodeKind::Map(mut entries) => {
                if entries.iter().any(|entry| entry.key == "$secret") {
                    return self.resolve_secret(Node::new(NodeKind::Map(entries), span));
                }
                if entries.len() == 1 && entries[0].key.starts_with('$') {
                    let entry = entries.remove(0);
                    return self.resolve_dollar(entry, span, path);
                }
                let mut resolved = Vec::with_capacity(entries.len());
                for entry in entries {
                    path.push(entry.key.clone());
                    let value = self.resolve_tags(entry.value, path);
                    path.pop();
                    resolved.push(MapEntry {
                        key: entry.key,
                        key_span: entry.key_span,
                        value,
                    });
                }
                Node::new(NodeKind::Map(resolved), span)
            }
            other => Node::new(other, span),
        }
    }

    fn resolve_secret(&mut self, node: Node) -> Node {
        let span = node.span.clone();
        match secret_reference(&node) {
            Ok(reference) => {
                self.secret_refs.push(SecretRefSite {
                    reference: reference.clone(),
                    span: span.clone(),
                });
                secret_node(&reference, span)
            }
            Err(diagnostic) => {
                self.diagnostics.push(*diagnostic);
                Node::new(NodeKind::Null, span)
            }
        }
    }

    fn resolve_dollar(&mut self, entry: MapEntry, node_span: Span, path: &mut Vec<String>) -> Node {
        match entry.key.as_str() {
            "$file" => match entry.value.as_string() {
                Some(raw) => {
                    let raw = raw.to_owned();
                    self.resolve_file_tag(&raw, node_span, path)
                }
                None => {
                    self.diagnostics.push(
                        Diagnostic::new(
                            "invalid-tag",
                            "`$file` expects a file path string",
                            node_span.clone(),
                        )
                        .with_help("write {\"$file\": \"./path\"} or use !File ./path"),
                    );
                    Node::new(NodeKind::Null, node_span)
                }
            },
            key => {
                self.diagnostics.push(
                    Diagnostic::new(
                        "reserved-key",
                        format!("unknown reserved key `{key}`"),
                        node_span.clone(),
                    )
                    .with_help(
                        "objects whose only key starts with `$` are reserved for `$secret` and `$file`",
                    ),
                );
                let value = self.resolve_tags(entry.value, path);
                Node::new(
                    NodeKind::Map(vec![MapEntry {
                        key: entry.key,
                        key_span: entry.key_span,
                        value,
                    }]),
                    node_span,
                )
            }
        }
    }

    fn resolve_tag(
        &mut self,
        tag: String,
        value: Node,
        span: Span,
        path: &mut Vec<String>,
    ) -> Node {
        match tag.as_str() {
            "!Secret" => self.resolve_secret(value),
            "!File" => match value.as_string() {
                Some(raw) => {
                    let raw = raw.to_owned();
                    self.resolve_file_tag(&raw, span, path)
                }
                None => {
                    self.diagnostics.push(
                        Diagnostic::new("invalid-tag", "`!File` expects a file path", span.clone())
                            .with_help("write !File ./path, for example !File ./logo.png"),
                    );
                    Node::new(NodeKind::Null, span)
                }
            },
            _ => {
                self.diagnostics.push(
                    Diagnostic::new("unknown-tag", format!("unknown tag `{tag}`"), span)
                        .with_help("supported tags are `!Secret` and `!File`"),
                );
                self.resolve_tags(value, path)
            }
        }
    }

    fn resolve_file_tag(&mut self, raw: &str, span: Span, path: &[String]) -> Node {
        let parent = span.file.parent().unwrap_or_else(|| Path::new(""));
        let joined = if Path::new(raw).is_absolute() || parent.as_os_str().is_empty() {
            PathBuf::from(raw)
        } else {
            parent.join(raw)
        };

        let is_asset = ASSET_POINTERS
            .iter()
            .any(|pointer| pointer.iter().copied().eq(path.iter().map(String::as_str)));
        let is_file = match self.files.is_file(&joined) {
            Ok(is_file) => is_file,
            Err(error) => {
                let (code, message) = if error.kind() == std::io::ErrorKind::NotFound {
                    ("missing-file", format!("file `{raw}` does not exist"))
                } else {
                    ("io", format!("could not read `{raw}`: {error}"))
                };
                let help = if parent.as_os_str().is_empty() {
                    "relative paths resolve from the directory containing the configuration file"
                        .to_owned()
                } else {
                    format!("relative paths resolve from `{}`", parent.display())
                };
                self.diagnostics
                    .push(Diagnostic::new(code, message, span.clone()).with_help(help));
                return Node::new(NodeKind::Null, span);
            }
        };

        if !is_file {
            self.diagnostics.push(
                Diagnostic::new(
                    "not-a-file",
                    format!("`{raw}` is not a regular file"),
                    span.clone(),
                )
                .with_help("point `!File` and `$file` at a file, not a directory"),
            );
            return Node::new(NodeKind::Null, span);
        }

        let bytes = match self.files.read(&joined) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.diagnostics.push(Diagnostic::new(
                    "io",
                    format!("could not read `{raw}`: {error}"),
                    span.clone(),
                ));
                return Node::new(NodeKind::Null, span);
            }
        };

        if is_asset && !is_image(&bytes) {
            self.diagnostics.push(
                Diagnostic::new(
                    "asset-not-image",
                    format!("`{raw}` is not a PNG, JPEG, GIF or WebP image"),
                    span.clone(),
                )
                .with_help("`tenant.icon` must be an image"),
            );
            return Node::new(NodeKind::Null, span);
        }

        if is_asset {
            let sha256 = Sha256::from_bytes(&bytes);
            let size = bytes.len() as u64;
            let name = Path::new(raw)
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
                .or_else(|| {
                    joined
                        .file_name()
                        .and_then(|name| name.to_str())
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| raw.to_owned());

            let file = AssetFile {
                sha256: sha256.clone(),
                size,
                name: name.clone(),
            };
            if !self
                .asset_paths
                .iter()
                .any(|asset| asset.file.sha256 == sha256)
            {
                let canonical = self
                    .files
                    .canonicalize(&joined)
                    .unwrap_or_else(|_| joined.clone());
                self.asset_paths.push(AssetPath {
                    path: canonical,
                    file,
                });
            }

            let object = Node::new(
                NodeKind::Map(vec![
                    MapEntry {
                        key: "sha256".to_owned(),
                        key_span: span.clone(),
                        value: Node::new(
                            NodeKind::String(sha256.as_hex().to_owned()),
                            span.clone(),
                        ),
                    },
                    MapEntry {
                        key: "size".to_owned(),
                        key_span: span.clone(),
                        value: Node::new(NodeKind::Int(size as i64), span.clone()),
                    },
                    MapEntry {
                        key: "name".to_owned(),
                        key_span: span.clone(),
                        value: Node::new(NodeKind::String(name), span.clone()),
                    },
                ]),
                span.clone(),
            );
            Node::new(
                NodeKind::Map(vec![MapEntry {
                    key: "$file".to_owned(),
                    key_span: span.clone(),
                    value: object,
                }]),
                span,
            )
        } else {
            match String::from_utf8(bytes) {
                Ok(contents) => Node::new(NodeKind::String(contents), span),
                Err(error) => {
                    self.diagnostics.push(
                        Diagnostic::new(
                            "non-utf8",
                            format!("`{raw}` is not valid UTF-8: {}", error.utf8_error()),
                            span.clone(),
                        )
                        .with_help(
                            "binary files can only be used in asset fields such as `tenant.icon`",
                        ),
                    );
                    Node::new(NodeKind::Null, span)
                }
            }
        }
    }
}

fn extract_extends(root: &mut Node, diagnostics: &mut Vec<Diagnostic>) -> Vec<(String, Span)> {
    let NodeKind::Map(entries) = &mut root.kind else {
        return Vec::new();
    };
    let Some(index) = entries.iter().position(|entry| entry.key == "extends") else {
        return Vec::new();
    };
    let entry = entries.remove(index);
    let value = entry.value;
    match value.kind {
        NodeKind::String(path) => vec![(path, value.span)],
        NodeKind::Seq(items) => {
            let mut paths = Vec::new();
            for item in items {
                match &item.kind {
                    NodeKind::String(path) => paths.push((path.clone(), item.span.clone())),
                    _ => diagnostics.push(Diagnostic::new(
                        "schema",
                        "`extends` entries must be file paths",
                        item.span,
                    )),
                }
            }
            paths
        }
        _ => {
            diagnostics.push(Diagnostic::new(
                "schema",
                "`extends` must be a file path or a list of file paths",
                value.span,
            ));
            Vec::new()
        }
    }
}

/// The policy's path relative to the configuration root, used as its stable identity.
/// The local path of a policy file: a relative path resolves from the file that lists it.
fn policy_path(raw_path: &str, entry_span: &Span) -> PathBuf {
    let base = entry_span
        .file
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .to_path_buf();
    if Path::new(raw_path).is_absolute() || base.as_os_str().is_empty() {
        PathBuf::from(raw_path)
    } else {
        base.join(raw_path)
    }
}

fn policy_source(joined: &Path, root_dir: &Path, raw: &str) -> String {
    let normalized = normalize_lexically(joined);
    let relative = if root_dir.as_os_str().is_empty() {
        Some(normalized.as_path())
    } else {
        normalized.strip_prefix(normalize_lexically(root_dir)).ok()
    };
    match relative {
        Some(relative) => relative
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
        None => raw.trim_start_matches("./").replace('\\', "/"),
    }
}

/// Remove `.` components and fold `..` into the preceding component.
fn normalize_lexically(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.push("..");
                } else {
                    out.pop();
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// A policy file's issue, named after the policy file it is about.
fn prefixed_diagnostic(raw_path: &str, mut issue: Issue, span: Span) -> Diagnostic {
    issue.message = format!("{raw_path}: {}", issue.message);
    Diagnostic::from_issue(issue, span)
}
