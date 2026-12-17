//! Following `extends`, resolving tags and validating the schema.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use mttx_domain::{SecretInfo, SecretName, SecretRef, Sha256};
use serde::de::IntoDeserializer;
use serde_json::Value;

use crate::diagnostic::{Diagnostic, Diagnostics, SourceFile, Span};
use crate::node::{MapEntry, Node, NodeKind, parse_document};
use crate::schema::{AssetFile, ResolvedConfig};

/// A secret reference found while resolving, with the location it appeared at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretRefSite {
    /// The referenced secret version.
    pub reference: SecretRef,
    /// Where the reference was written.
    pub span: Span,
}

impl SecretRefSite {
    /// The referenced secret's name.
    pub fn name(&self) -> &SecretName {
        &self.reference.name
    }

    /// The referenced secret's version.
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
pub fn resolve(path: impl AsRef<Path>) -> Result<Resolved, Diagnostics> {
    let path = path.as_ref();
    let mut resolver = Resolver {
        diagnostics: Vec::new(),
        sources: Vec::new(),
        cache: HashMap::new(),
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
        let resolved_node = resolver.resolve_tags(root, &mut path_stack);

        let mut conversion_diagnostics = Vec::new();
        if let Some(mut value) = resolved_node.to_json(&mut conversion_diagnostics) {
            resolver.diagnostics.extend(conversion_diagnostics);
            resolver.expand_policies(&mut value);
            match deserialize_config(value) {
                Ok(parsed) => config = Some(parsed),
                Err(error) => {
                    let path = error.path().clone();
                    let inner_message = error.inner().to_string();
                    let message = error.to_string();
                    let span = find_error_span(&resolved_node, &path, &inner_message)
                        .unwrap_or_else(|| resolved_node.span.clone());
                    resolver
                        .diagnostics
                        .push(Diagnostic::new("schema", message, span));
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

struct Resolver {
    diagnostics: Vec<Diagnostic>,
    sources: Vec<SourceFile>,
    cache: HashMap<PathBuf, Option<Node>>,
    loading: Vec<(PathBuf, PathBuf)>,
    secret_refs: Vec<SecretRefSite>,
    assets: Vec<AssetFile>,
    asset_paths: Vec<AssetPath>,
    root_path: PathBuf,
}

impl Resolver {
    /// Load every file listed in the root `policies:` array and replace the
    /// string entries with `{ source, document }` objects for the schema.
    fn expand_policies(&mut self, value: &mut Value) {
        let Some(policies) = value
            .as_object_mut()
            .and_then(|root| root.get_mut("policies"))
            .and_then(Value::as_array_mut)
        else {
            return;
        };
        let base = self
            .root_path
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf();
        for entry in policies.iter_mut() {
            let Some(raw) = entry.as_str().map(str::to_owned) else {
                self.diagnostics.push(Diagnostic::new(
                    "schema",
                    "policy entries must be file paths",
                    Span::at_file_start(self.root_path.clone()),
                ));
                continue;
            };
            let joined = if Path::new(&raw).is_absolute() || base.as_os_str().is_empty() {
                PathBuf::from(&raw)
            } else {
                base.join(&raw)
            };
            let span = Span::at_file_start(joined.clone());
            let source = match String::from_utf8(fs::read(&joined).unwrap_or_default()) {
                Ok(contents) => {
                    if !self.sources.iter().any(|existing| existing.path == joined) {
                        self.sources
                            .push(SourceFile::new(joined.clone(), contents.clone()));
                    }
                    let json = joined
                        .extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
                    match android_dm_policy::PolicyDocument::parse(&contents, json) {
                        Ok(document) => {
                            let mut failed = false;
                            if let Err(issues) = document.validate() {
                                for issue in issues {
                                    self.diagnostics.push(Diagnostic::new(
                                        policy_code(&issue.code),
                                        format!("{}: {}", raw, issue.message),
                                        span.clone(),
                                    ));
                                }
                                failed = true;
                            }
                            if failed {
                                continue;
                            }
                            document
                                .id
                                .clone()
                                .unwrap_or_else(|| raw.trim_start_matches("./").replace('\\', "/"))
                        }
                        Err(issue) => {
                            self.diagnostics.push(Diagnostic::new(
                                policy_code(&issue.code),
                                format!("{}: {}", raw, issue.message),
                                span,
                            ));
                            continue;
                        }
                    }
                }
                Err(error) => {
                    self.diagnostics.push(Diagnostic::new(
                        "io",
                        format!("could not read policy `{raw}`: {error}"),
                        span,
                    ));
                    continue;
                }
            };
            // Re-read the parsed document; this is a tiny file and keeps the
            // resolver's error paths simple.
            let contents = fs::read_to_string(&joined).unwrap_or_default();
            let json = joined
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
            if let Ok(document) = android_dm_policy::PolicyDocument::parse(&contents, json) {
                if let Ok(document_value) = serde_json::to_value(&document) {
                    *entry = serde_json::json!({
                        "source": source,
                        "document": document_value,
                    });
                }
            }
        }
    }

    fn resolve_file(&mut self, path: &Path, include_span: Option<Span>) -> Option<Node> {
        let canonical = match fs::canonicalize(path) {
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

        let bytes = match fs::read(path) {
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
                .with_help(
                    "write {\"$secret\": \"name\", \"version\": 1} or use !Secret name@1",
                ),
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
            NodeKind::Int(value) if *value >= 1 && *value <= i64::from(u32::MAX) => {
                *value as u32
            }
            NodeKind::Uint(value) if *value >= 1 && *value <= u64::from(u32::MAX) => {
                *value as u32
            }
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
                    value: Node::new(NodeKind::Uint(u64::from(reference.version)), node_span.clone()),
                },
            ]),
            node_span,
        )
    }

    fn resolve_dollar(&mut self, entry: MapEntry, node_span: Span, path: &mut Vec<String>) -> Node {
        match entry.key.as_str() {
            "$secret" => match entry.value.as_string() {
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
            },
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
                    value: Node::new(
                        NodeKind::String(reference.name.to_string()),
                        span.clone(),
                    ),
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
        let metadata = match fs::metadata(&joined) {
            Ok(metadata) => metadata,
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

        if !metadata.is_file() {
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

        let bytes = match fs::read(&joined) {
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
                let canonical = fs::canonicalize(&joined).unwrap_or_else(|_| joined.clone());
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
