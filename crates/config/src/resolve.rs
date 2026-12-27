//! Following `extends`, resolving tags and validating the schema.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use base64::Engine as _;

use mttx_domain::{SecretInfo, SecretName, SecretRef, Sha256};
use serde::de::IntoDeserializer;
use serde_json::Value;

use crate::diagnostic::{Diagnostic, Diagnostics, SourceFile, Span};
use crate::files::ConfigFiles;
use mttx_config_schema::{AssetFile, ResolvedConfig, ServerContext};

use crate::node::{MapEntry, Node, NodeKind, parse_document};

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

    pub fn version(&self) -> u32 {
        self.reference.version
    }
}

/// Where an asset came from on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetPath {
    pub path: PathBuf,
    pub file: AssetFile,
}

/// A successfully resolved configuration and the facts discovered on the way.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    /// The validated configuration document.
    pub config: ResolvedConfig,
    /// Every secret reference in the document, in source order.
    pub secret_refs: Vec<SecretRefSite>,
    /// Unique binary assets referenced by the document.
    pub assets: Vec<AssetFile>,
    /// Local source paths for the assets, keyed by content hash.
    pub asset_paths: Vec<AssetPath>,
    /// All files consulted during resolution, for rendering diagnostics later.
    pub sources: Vec<SourceFile>,
    /// Non-blocking warnings discovered while resolving.
    pub warnings: Vec<Diagnostic>,
}

impl Resolved {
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
        assets: Vec::new(),
        asset_paths: Vec::new(),
        root_path: path.to_path_buf(),
    };

    let merged = resolver.resolve_file(path, None);
    let mut config = None;

    if let Some(root) = merged {
        let mut path_stack = Vec::new();
        let mut resolved_node = resolver.resolve_tags(root, &mut path_stack);
        resolver.expand_policies(&mut resolved_node);

        let mut conversion_diagnostics = Vec::new();
        if let Some(value) = resolved_node.to_json(&mut conversion_diagnostics) {
            resolver.diagnostics.extend(conversion_diagnostics);
            match deserialize_config(value) {
                Ok(parsed) => {
                    let issues = parsed.validate(&ServerContext::Unknown).map_or_else(
                        |issues| issues,
                        mttx_config_schema::Validated::into_warnings,
                    );
                    for issue in issues {
                        let span = pointer_span(&resolved_node, &issue.pointer)
                            .unwrap_or_else(|| resolved_node.span.clone());
                        resolver
                            .diagnostics
                            .push(Diagnostic::new(issue.code, issue.message, span));
                    }
                    config = Some(parsed);
                }
                Err(error) => {
                    let path = error.path().clone();
                    let inner_message = error.inner().to_string();
                    let message = error.to_string();
                    let span = find_error_span(&resolved_node, &path, &inner_message)
                        .unwrap_or_else(|| resolved_node.span.clone());
                    let mut diagnostic = Diagnostic::new("schema", message, span);
                    if let Some(help) = plain_only_help(&path, &inner_message) {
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
                secret_refs: resolver.secret_refs,
                assets: resolver.assets,
                asset_paths: resolver.asset_paths,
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

fn deserialize_config(
    value: Value,
) -> Result<ResolvedConfig, serde_path_to_error::Error<serde_json::Error>> {
    let deserializer = value.into_deserializer();
    serde_path_to_error::deserialize(deserializer)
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

fn find_error_span(
    root: &Node,
    path: &serde_path_to_error::Path,
    inner_message: &str,
) -> Option<Span> {
    let mut current = root;
    let mut last_span = root.span.clone();

    for segment in path {
        match segment {
            serde_path_to_error::Segment::Seq { index } => {
                if let NodeKind::Seq(items) = &current.kind {
                    if let Some(item) = items.get(*index) {
                        current = item;
                        last_span = item.span.clone();
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }
            serde_path_to_error::Segment::Map { key } => {
                if let NodeKind::Map(entries) = &current.kind {
                    let Some(entry) = entries.iter().find(|entry| &entry.key == key) else {
                        break;
                    };
                    // Remember the key as a fallback so "unknown field" errors
                    // can point at the key itself.
                    let key_span = entry.key_span.clone();
                    current = &entry.value;
                    last_span = entry.value.span.clone();
                    if inner_message.contains("unknown field") && inner_message.contains(key) {
                        return Some(key_span);
                    }
                } else {
                    break;
                }
            }
            serde_path_to_error::Segment::Enum { .. } | serde_path_to_error::Segment::Unknown => {}
        }
    }

    if let Some(field) = backticked_field(inner_message) {
        if let Some(entry) = map_entry(current, field) {
            return Some(entry.key_span.clone());
        }
        if let Some(entry) = map_entry(root, field) {
            return Some(entry.key_span.clone());
        }
    }

    Some(last_span)
}

/// The span of the node a JSON pointer refers to, or of its closest ancestor.
fn pointer_span(root: &Node, pointer: &str) -> Option<Span> {
    let mut current = root;
    for segment in pointer.split('/').skip(1) {
        let segment = segment.replace("~1", "/").replace("~0", "~");
        let next = match &current.kind {
            NodeKind::Map(entries) => entries
                .iter()
                .find(|entry| entry.key == segment)
                .map(|entry| &entry.value),
            NodeKind::Seq(items) => segment
                .parse::<usize>()
                .ok()
                .and_then(|index| items.get(index)),
            _ => None,
        };
        match next {
            Some(node) => current = node,
            None => break,
        }
    }
    Some(current.span.clone())
}

fn backticked_field(message: &str) -> Option<&str> {
    if !message.contains("unknown field") && !message.contains("missing field") {
        return None;
    }
    let start = message.find('`')? + 1;
    let rest = &message[start..];
    let end = rest.find('`')?;
    Some(&rest[..end])
}

fn map_entry<'a>(node: &'a Node, key: &str) -> Option<&'a MapEntry> {
    match &node.kind {
        NodeKind::Map(entries) => entries.iter().find(|entry| entry.key == key),
        NodeKind::Tagged { value, .. } => map_entry(value, key),
        _ => None,
    }
}

struct Resolver<'a> {
    files: &'a dyn ConfigFiles,
    diagnostics: Vec<Diagnostic>,
    warnings: Vec<Diagnostic>,
    sources: Vec<SourceFile>,
    cache: BTreeMap<PathBuf, Option<Node>>,
    loading: Vec<(PathBuf, PathBuf)>,
    secret_refs: Vec<SecretRefSite>,
    assets: Vec<AssetFile>,
    asset_paths: Vec<AssetPath>,
    root_path: PathBuf,
}

impl Resolver<'_> {
    /// Load every file listed in the root `policies:` array and replace each
    /// entry with the schema shape for Android or Apple policies.
    fn expand_policies(&mut self, root: &mut Node) {
        let NodeKind::Map(entries) = &mut root.kind else {
            return;
        };
        let Some(index) = entries.iter().position(|entry| entry.key == "policies") else {
            return;
        };
        let policies_span = entries[index].value.span.clone();
        let policies_node = std::mem::replace(
            &mut entries[index].value,
            Node::new(NodeKind::Null, policies_span.clone()),
        );
        let NodeKind::Seq(items) = policies_node.kind else {
            // Let schema deserialization report a type error if it is not a list.
            entries[index].value = Node::new(NodeKind::Null, policies_span);
            return;
        };
        let root_dir = self
            .root_path
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf();
        let mut expanded = Vec::new();
        for item in items {
            if let Some(node) = self.expand_policy_item(item, &root_dir) {
                expanded.push(node);
            }
        }
        entries[index].value = Node::new(NodeKind::Seq(expanded), policies_span);
    }

    fn expand_policy_item(&mut self, item: Node, root_dir: &Path) -> Option<Node> {
        let entry_span = item.span.clone();
        // Like `extends` and `!File`, policy paths resolve from the file that
        // lists them, which may be an extended file in another directory.
        let base = entry_span
            .file
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf();
        let mut raw_path: Option<(String, Span)> = None;
        let mut explicit_kind: Option<apple_dm_policy::ApplePolicyKind> = None;
        let mut send_raw = false;
        let mut conditions: Option<apple_dm_policy::PolicyConditions> = None;
        let mut is_android = false;

        match item.kind {
            NodeKind::String(path) => {
                raw_path = Some((path, entry_span.clone()));
            }
            NodeKind::Map(entries) => {
                let mut conditions_node: Option<Node> = None;
                for entry in entries {
                    match entry.key.as_str() {
                        "path" => match entry.value.as_string() {
                            Some(path) => {
                                raw_path = Some((path.to_owned(), entry.value.span.clone()))
                            }
                            None => {
                                self.diagnostics.push(Diagnostic::new(
                                    "schema",
                                    "`path` must be a file path string",
                                    entry.value.span.clone(),
                                ));
                            }
                        },
                        "kind" => match entry.value.as_string() {
                            Some(value) => {
                                match value.parse::<apple_dm_policy::ApplePolicyKind>() {
                                    Ok(kind) => explicit_kind = Some(kind),
                                    Err(error) => {
                                        self.diagnostics.push(Diagnostic::new(
                                            "policy-invalid-kind",
                                            error,
                                            entry.value.span.clone(),
                                        ));
                                    }
                                }
                            }
                            None => {
                                self.diagnostics.push(Diagnostic::new(
                                    "schema",
                                    "`kind` must be profile, declaration or certificate",
                                    entry.value.span.clone(),
                                ));
                            }
                        },
                        "raw" => match entry.value.kind {
                            NodeKind::Bool(value) => send_raw = value,
                            _ => {
                                self.diagnostics.push(Diagnostic::new(
                                    "schema",
                                    "`raw` must be true or false",
                                    entry.value.span.clone(),
                                ));
                            }
                        },
                        "validate" => match entry.value.kind {
                            NodeKind::Bool(true) => {}
                            NodeKind::Bool(false) => {
                                self.warnings.push(
                                    Diagnostic::warning(
                                        "policy-validate-unsupported",
                                        "`validate: false` is not supported yet; the policy is still validated",
                                        entry.value.span.clone(),
                                    )
                                    .with_help("remove `validate: false` or fix the reported issues"),
                                );
                            }
                            _ => {
                                self.diagnostics.push(Diagnostic::new(
                                    "schema",
                                    "`validate` must be true or false",
                                    entry.value.span.clone(),
                                ));
                            }
                        },
                        "conditions" => conditions_node = Some(entry.value),
                        key => {
                            self.diagnostics.push(Diagnostic::new(
                                "schema",
                                format!("unknown policy field `{key}`"),
                                entry.key_span,
                            ));
                        }
                    }
                }
                if let Some(node) = conditions_node {
                    conditions = self.parse_policy_conditions(node);
                }
            }
            _ => {
                self.diagnostics.push(Diagnostic::new(
                    "schema",
                    "policy entries must be file paths or objects with a `path`",
                    entry_span,
                ));
                return None;
            }
        }

        let Some((raw, _path_span)) = raw_path else {
            self.diagnostics.push(Diagnostic::new(
                "schema",
                "policy entry is missing `path`",
                entry_span,
            ));
            return None;
        };
        let joined = if Path::new(&raw).is_absolute() || base.as_os_str().is_empty() {
            PathBuf::from(&raw)
        } else {
            base.join(&raw)
        };
        let source = policy_source(&joined, root_dir, &raw);

        let kind = match explicit_kind {
            Some(kind) => Some(kind),
            None => match joined
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.to_ascii_lowercase())
                .as_deref()
            {
                Some("yaml" | "yml" | "json") => {
                    is_android = true;
                    None
                }
                Some("mobileconfig" | "plist") => Some(apple_dm_policy::ApplePolicyKind::Profile),
                _ => {
                    self.diagnostics.push(
                        Diagnostic::new(
                            "policy-unclassified",
                            format!("cannot classify policy `{raw}` from its file extension"),
                            entry_span.clone(),
                        )
                        .with_help(
                            "add `kind: declaration` or `kind: certificate` to the policy entry",
                        ),
                    );
                    return None;
                }
            },
        };

        let bytes = match self.files.read(&joined) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.diagnostics.push(
                    Diagnostic::new(
                        "io",
                        format!("could not read policy `{raw}`: {error}"),
                        entry_span,
                    )
                    .with_help(format!("resolved path: {}", joined.display())),
                );
                return None;
            }
        };

        if is_android {
            let contents = match String::from_utf8(bytes) {
                Ok(contents) => contents,
                Err(_) => {
                    self.diagnostics.push(Diagnostic::new(
                        "non-utf8",
                        format!("policy `{raw}` is not valid UTF-8"),
                        entry_span,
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
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
            let document = match android_dm_policy::PolicyDocument::parse(&contents, json) {
                Ok(document) => {
                    if let Err(issues) = document.validate() {
                        for issue in issues {
                            self.diagnostics.push(Diagnostic::new(
                                policy_code(&issue.code),
                                format!("{}: {}", raw, issue.message),
                                entry_span.clone(),
                            ));
                        }
                        return None;
                    }
                    document
                }
                Err(issue) => {
                    self.diagnostics.push(Diagnostic::new(
                        policy_code(&issue.code),
                        format!("{}: {}", raw, issue.message),
                        entry_span,
                    ));
                    return None;
                }
            };
            let source_key = document.id.clone().unwrap_or_else(|| source.clone());
            let value = serde_json::json!({
                "source": source_key,
                "document": serde_json::to_value(&document).ok()?,
            });
            return Some(json_to_node(&value, &entry_span));
        }

        let kind = kind?;
        match kind {
            apple_dm_policy::ApplePolicyKind::Profile => {
                match apple_dm_policy::validate_profile(&bytes) {
                    Ok(info) => {
                        if !send_raw && !info.is_signed {
                            self.warnings.push(Diagnostic::warning(
                                "unverified-profile",
                                format!(
                                    "profile `{raw}` is unsigned and will be signed by the tenant CA; devices will show it as unverified unless `raw: true` is set"
                                ),
                                entry_span.clone(),
                            ));
                        }
                    }
                    Err(issues) => {
                        for issue in issues {
                            let code = match issue.code {
                                "profile-too-large" => "profile-too-large",
                                "mdm-payload" => "profile-mdm-payload",
                                _ => "profile-invalid",
                            };
                            self.diagnostics.push(Diagnostic::new(
                                code,
                                format!("{}: {}", raw, issue.message),
                                entry_span.clone(),
                            ));
                        }
                        return None;
                    }
                }
            }
            apple_dm_policy::ApplePolicyKind::Declaration => {
                if let Err(error) = apple_dm_policy::validate_declaration(&bytes) {
                    self.diagnostics.push(Diagnostic::new(
                        "policy-invalid-declaration",
                        format!("{}: {}", raw, error),
                        entry_span,
                    ));
                    return None;
                }
            }
            apple_dm_policy::ApplePolicyKind::Certificate => {
                if let Err(error) = apple_dm_policy::validate_certificate(&bytes) {
                    self.diagnostics.push(Diagnostic::new(
                        "policy-invalid-certificate",
                        format!("{}: {}", raw, error),
                        entry_span,
                    ));
                    return None;
                }
            }
        }

        let sha256 = Sha256::from_bytes(&bytes);
        let content = serde_json::json!({
            "bytes": base64::engine::general_purpose::STANDARD.encode(&bytes),
            "sha256": sha256.as_hex(),
        });
        let mut value = serde_json::Map::new();
        value.insert("source".to_owned(), Value::String(source));
        value.insert("kind".to_owned(), Value::String(kind.as_str().to_owned()));
        value.insert("raw".to_owned(), Value::Bool(send_raw));
        if let Some(conditions) = conditions {
            value.insert(
                "conditions".to_owned(),
                serde_json::to_value(conditions).ok()?,
            );
        }
        value.insert("content".to_owned(), content);
        Some(json_to_node(&Value::Object(value), &entry_span))
    }

    fn parse_policy_conditions(&mut self, node: Node) -> Option<apple_dm_policy::PolicyConditions> {
        let span = node.span.clone();
        let NodeKind::Map(entries) = node.kind else {
            self.diagnostics.push(Diagnostic::new(
                "policy-invalid-condition",
                "`conditions` must be an object with `os` and/or `os_version`",
                span,
            ));
            return None;
        };
        let mut os = None;
        let mut os_version = None;
        let mut ok = true;
        for entry in entries {
            match entry.key.as_str() {
                "os" => match entry.value.as_string() {
                    Some(value) => os = Some(value.to_owned()),
                    None => {
                        self.diagnostics.push(Diagnostic::new(
                            "policy-invalid-condition",
                            "`os` must be one of macos, ios, ipados, tvos, visionos",
                            entry.value.span.clone(),
                        ));
                        ok = false;
                    }
                },
                "os_version" => match entry.value.as_string() {
                    Some(value) => os_version = Some(value.to_owned()),
                    None => {
                        self.diagnostics.push(Diagnostic::new(
                            "policy-invalid-condition",
                            "`os_version` must be a version constraint string such as \">= 14, < 18\"",
                            entry.value.span.clone(),
                        ));
                        ok = false;
                    }
                },
                key => {
                    self.diagnostics.push(
                        Diagnostic::new(
                            "policy-invalid-condition",
                            format!("unknown condition key `{key}`"),
                            entry.key_span,
                        )
                        .with_help("supported condition keys are `os` and `os_version`"),
                    );
                    ok = false;
                }
            }
        }
        match apple_dm_policy::PolicyConditions::parse(os.as_deref(), os_version.as_deref()) {
            Ok(conditions) if ok => Some(conditions),
            Ok(_) => None,
            Err(error) => {
                self.diagnostics
                    .push(Diagnostic::new("policy-invalid-condition", error, span));
                None
            }
        }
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
                    return self.resolve_secret_map(entries, span);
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

    fn resolve_secret_map(&mut self, entries: Vec<MapEntry>, node_span: Span) -> Node {
        let mut name_entry = None;
        let mut version_entry = None;
        for entry in entries {
            match entry.key.as_str() {
                "$secret" => name_entry = Some(entry),
                "version" => version_entry = Some(entry),
                key => {
                    self.diagnostics.push(
                        Diagnostic::new(
                            "invalid-tag",
                            format!("unknown key `{key}` in secret reference"),
                            entry.key_span,
                        )
                        .with_help("a secret reference has only `$secret` and `version`"),
                    );
                }
            }
        }
        let Some(name_entry) = name_entry else {
            return Node::new(NodeKind::Null, node_span);
        };
        let Some(raw) = name_entry.value.as_string() else {
            self.diagnostics.push(
                Diagnostic::new(
                    "invalid-tag",
                    "`$secret` expects a secret name string",
                    node_span.clone(),
                )
                .with_help("write {\"$secret\": \"name\", \"version\": 1} or use !Secret name@1"),
            );
            return Node::new(NodeKind::Null, node_span);
        };
        let name = match SecretName::parse(raw) {
            Ok(name) => name,
            Err(error) => {
                self.diagnostics.push(
                    Diagnostic::new(
                        "invalid-tag",
                        format!("invalid secret name `{raw}`: {error}"),
                        name_entry.value.span.clone(),
                    )
                    .with_help("secret names must match ^[a-z0-9][a-z0-9_-]{0,62}$"),
                );
                return Node::new(NodeKind::Null, node_span);
            }
        };
        let Some(version_entry) = version_entry else {
            self.diagnostics.push(
                Diagnostic::new(
                    "secret-version-required",
                    format!("secret `{name}` must name a version"),
                    node_span.clone(),
                )
                .with_help(format!(
                    "write {{\"$secret\": \"{name}\", \"version\": 1}} or use !Secret {name}@1"
                )),
            );
            return Node::new(NodeKind::Null, node_span);
        };
        let version = match &version_entry.value.kind {
            NodeKind::Int(value) if *value >= 1 && *value <= i64::from(u32::MAX) => *value as u32,
            NodeKind::Uint(value) if *value >= 1 && *value <= u64::from(u32::MAX) => *value as u32,
            _ => {
                self.diagnostics.push(
                    Diagnostic::new(
                        "invalid-tag",
                        "secret version must be a positive integer",
                        version_entry.value.span.clone(),
                    )
                    .with_help("for example \"version\": 1"),
                );
                return Node::new(NodeKind::Null, node_span);
            }
        };
        let reference = SecretRef { name, version };
        self.secret_refs.push(SecretRefSite {
            reference: reference.clone(),
            span: node_span.clone(),
        });
        Node::new(
            NodeKind::Map(vec![
                MapEntry {
                    key: "$secret".to_owned(),
                    key_span: node_span.clone(),
                    value: Node::new(
                        NodeKind::String(reference.name.to_string()),
                        node_span.clone(),
                    ),
                },
                MapEntry {
                    key: "version".to_owned(),
                    key_span: node_span.clone(),
                    value: Node::new(
                        NodeKind::Uint(u64::from(reference.version)),
                        node_span.clone(),
                    ),
                },
            ]),
            node_span,
        )
    }

    fn resolve_dollar(&mut self, entry: MapEntry, node_span: Span, path: &mut Vec<String>) -> Node {
        match entry.key.as_str() {
            "$secret" => {
                match entry.value.as_string() {
                    Some(raw) => {
                        let raw = raw.to_owned();
                        self.resolve_secret_text(&raw, node_span)
                    }
                    None => {
                        self.diagnostics.push(
                        Diagnostic::new(
                            "invalid-tag",
                            "`$secret` expects a secret name string",
                            node_span.clone(),
                        )
                        .with_help("write {\"$secret\": \"name\", \"version\": 1} or use !Secret name@1"),
                    );
                        Node::new(NodeKind::Null, node_span)
                    }
                }
            }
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
            "!Secret" => match value.as_string() {
                Some(raw) => {
                    let raw = raw.to_owned();
                    self.resolve_secret_text(&raw, span)
                }
                None => {
                    self.diagnostics.push(
                        Diagnostic::new(
                            "invalid-tag",
                            "`!Secret` expects a secret reference",
                            span.clone(),
                        )
                        .with_help(
                            "write !Secret name@version, for example !Secret support-email@1",
                        ),
                    );
                    Node::new(NodeKind::Null, span)
                }
            },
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

    fn resolve_secret_text(&mut self, raw: &str, span: Span) -> Node {
        let Some((name_raw, version_raw)) = raw.rsplit_once('@') else {
            let name = match SecretName::parse(raw) {
                Ok(name) => name.to_string(),
                Err(error) => {
                    self.diagnostics.push(
                        Diagnostic::new(
                            "invalid-tag",
                            format!("invalid secret name `{raw}`: {error}"),
                            span.clone(),
                        )
                        .with_help("secret names must match ^[a-z0-9][a-z0-9_-]{0,62}$"),
                    );
                    return Node::new(NodeKind::Null, span);
                }
            };
            self.diagnostics.push(
                Diagnostic::new(
                    "secret-version-required",
                    format!("secret `{name}` must name a version"),
                    span.clone(),
                )
                .with_help(format!("write !Secret {name}@1")),
            );
            return Node::new(NodeKind::Null, span);
        };
        let name = match SecretName::parse(name_raw) {
            Ok(name) => name,
            Err(error) => {
                self.diagnostics.push(
                    Diagnostic::new(
                        "invalid-tag",
                        format!("invalid secret name `{name_raw}`: {error}"),
                        span.clone(),
                    )
                    .with_help("secret names must match ^[a-z0-9][a-z0-9_-]{0,62}$"),
                );
                return Node::new(NodeKind::Null, span);
            }
        };
        let version = match version_raw.parse::<u32>() {
            Ok(version) if version >= 1 => version,
            _ => {
                self.diagnostics.push(
                    Diagnostic::new(
                        "invalid-tag",
                        format!("invalid secret version `{version_raw}`"),
                        span.clone(),
                    )
                    .with_help(format!("write !Secret {name}@1")),
                );
                return Node::new(NodeKind::Null, span);
            }
        };
        let reference = SecretRef { name, version };
        self.secret_refs.push(SecretRefSite {
            reference: reference.clone(),
            span: span.clone(),
        });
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
                    value: Node::new(NodeKind::Uint(u64::from(reference.version)), span.clone()),
                },
            ]),
            span,
        )
    }

    fn resolve_file_tag(&mut self, raw: &str, span: Span, path: &[String]) -> Node {
        let parent = span.file.parent().unwrap_or_else(|| Path::new(""));
        let joined = if Path::new(raw).is_absolute() || parent.as_os_str().is_empty() {
            PathBuf::from(raw)
        } else {
            parent.join(raw)
        };

        let is_asset = path.len() == 2 && path[0] == "tenant" && path[1] == "icon";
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
            if !self.assets.iter().any(|asset| asset.sha256 == sha256) {
                self.assets.push(file.clone());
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
                        value: Node::new(NodeKind::Uint(size), span.clone()),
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

fn json_to_node(value: &Value, span: &Span) -> Node {
    let kind = match value {
        Value::Null => NodeKind::Null,
        Value::Bool(value) => NodeKind::Bool(*value),
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                NodeKind::Int(value)
            } else if let Some(value) = number.as_u64() {
                NodeKind::Uint(value)
            } else {
                NodeKind::Float(number.as_f64().unwrap_or_default())
            }
        }
        Value::String(value) => NodeKind::String(value.clone()),
        Value::Array(items) => {
            NodeKind::Seq(items.iter().map(|item| json_to_node(item, span)).collect())
        }
        Value::Object(map) => NodeKind::Map(
            map.iter()
                .map(|(key, value)| MapEntry {
                    key: key.clone(),
                    key_span: span.clone(),
                    value: json_to_node(value, span),
                })
                .collect(),
        ),
    };
    Node::new(kind, span.clone())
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

fn policy_code(code: &str) -> &'static str {
    match code {
        "parse" => "policy-parse",
        "schema" => "policy-schema",
        "unsupported-platform" => "policy-unsupported-platform",
        "invalid-id" => "policy-invalid-id",
        "invalid-condition" => "policy-invalid-condition",
        "unknown-setting" => "policy-unknown-setting",
        "invalid-setting" => "policy-invalid-setting",
        "conflicting-setting" => "policy-conflicting-setting",
        _ => "policy",
    }
}
