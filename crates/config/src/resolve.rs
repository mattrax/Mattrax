use crate::diagnostic::{Diagnostic, Diagnostics, SourceFile, Span};
use crate::node::{MapEntry, Node, NodeKind, parse_document};
use base64::Engine as _;
use mttx_config_schema::{AssetFile, ResolvedConfig};
use mttx_domain::{SecretInfo, SecretName, SecretRef, Sha256};
use serde::de::IntoDeserializer;
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretRefSite {
    pub reference: SecretRef,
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetPath {
    pub path: PathBuf,
    pub file: AssetFile,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved {
    pub config: ResolvedConfig,
    pub secret_refs: Vec<SecretRefSite>,
    pub assets: Vec<AssetFile>,
    pub asset_paths: Vec<AssetPath>,
    pub sources: Vec<SourceFile>,
    pub warnings: Vec<Diagnostic>,
}
impl Resolved {
    pub fn check_secrets(&self, known: &[SecretInfo]) -> Diagnostics {
        let mut diagnostics = Vec::new();
        for site in &self.secret_refs {
            let name = &site.reference.name;
            let Some(info) = known
                .iter()
                .find(|info| &info.name == name && info.deleted_at.is_none())
            else {
                diagnostics.push(
                    Diagnostic::new(
                        "missing-secret",
                        format!("secret `{name}` does not exist"),
                        site.span.clone(),
                    )
                    .with_help(format!("create it with `mttx secret create {name}`")),
                );
                continue;
            };
            if site.reference.version != info.latest_version {
                diagnostics.push(
                    Diagnostic::new(
                        "stale-secret",
                        format!(
                            "secret `{name}` is referenced at version {}, but the latest live version is {}",
                            site.reference.version, info.latest_version
                        ),
                        site.span.clone(),
                    )
                    .with_help(format!(
                        "update the reference to `!Secret {name}@{}`",
                        info.latest_version
                    )),
                );
            }
        }
        Diagnostics::from_parts(diagnostics, self.sources.clone())
    }
}
pub fn resolve(path: impl AsRef<Path>) -> Result<Resolved, Diagnostics> {
    let path = path.as_ref();
    let mut resolver = Resolver {
        diagnostics: Vec::new(),
        warnings: Vec::new(),
        sources: Vec::new(),
        cache: HashMap::new(),
        loading: Vec::new(),
        secret_refs: Vec::new(),
        assets: Vec::new(),
        asset_paths: Vec::new(),
        root_path: path.to_path_buf(),
    };
    if let Some(root) = resolver.resolve_file(path, None) {
        let mut path_stack = Vec::new();
        let mut node = resolver.resolve_tags(root, &mut path_stack);
        resolver.expand_policies(&mut node);
        let mut conversion = Vec::new();
        if let Some(value) = node.to_json(&mut conversion) {
            resolver.diagnostics.extend(conversion);
            if let Some(config) = resolver.deserialize(value, &node)
                && resolver.diagnostics.is_empty()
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
        } else {
            resolver.diagnostics.extend(conversion);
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
    serde_path_to_error::deserialize(value.into_deserializer())
}
fn find_error_span(root: &Node, path: &serde_path_to_error::Path, inner: &str) -> Option<Span> {
    let mut current = root;
    let mut last = root.span.clone();
    for segment in path {
        match segment {
            serde_path_to_error::Segment::Seq { index } => {
                let NodeKind::Seq(items) = &current.kind else {
                    break;
                };
                let Some(item) = items.get(*index) else {
                    break;
                };
                current = item;
                last = item.span.clone();
            }
            serde_path_to_error::Segment::Map { key } => {
                let NodeKind::Map(entries) = &current.kind else {
                    break;
                };
                let Some(entry) = entries.iter().find(|entry| &entry.key == key) else {
                    break;
                };
                current = &entry.value;
                if inner.contains("unknown field") && inner.contains(key) {
                    return Some(entry.key_span.clone());
                }
                last = entry.value.span.clone();
            }
            _ => {}
        }
    }
    if let Some(field) = backticked_field(inner)
        && let Some(entry) = map_entry(current, field).or_else(|| map_entry(root, field))
    {
        return Some(entry.key_span.clone());
    }
    Some(last)
}
fn backticked_field(message: &str) -> Option<&str> {
    if !message.contains("unknown field") && !message.contains("missing field") {
        return None;
    }
    let start = message.find('`')? + 1;
    let rest = &message[start..];
    Some(&rest[..rest.find('`')?])
}
fn map_entry<'a>(node: &'a Node, key: &str) -> Option<&'a MapEntry> {
    match &node.kind {
        NodeKind::Map(entries) => entries.iter().find(|entry| entry.key == key),
        NodeKind::Tagged { value, .. } => map_entry(value, key),
        _ => None,
    }
}
fn map_entry_node(key: &str, value: Node, span: &Span) -> MapEntry {
    MapEntry {
        key: key.to_owned(),
        key_span: span.clone(),
        value,
    }
}
fn map_node(entries: Vec<MapEntry>, span: &Span) -> Node {
    Node::new(NodeKind::Map(entries), span.clone())
}
fn string_node(value: impl Into<String>, span: &Span) -> Node {
    Node::new(NodeKind::String(value.into()), span.clone())
}
fn join_relative(base: &Path, raw: &str) -> PathBuf {
    if Path::new(raw).is_absolute() || base.as_os_str().is_empty() {
        PathBuf::from(raw)
    } else {
        base.join(raw)
    }
}
fn file_span(include: Option<Span>, path: &Path) -> Span {
    include.unwrap_or_else(|| Span::at_file_start(path.to_path_buf()))
}
struct Resolver {
    diagnostics: Vec<Diagnostic>,
    warnings: Vec<Diagnostic>,
    sources: Vec<SourceFile>,
    cache: HashMap<PathBuf, Option<Node>>,
    loading: Vec<(PathBuf, PathBuf)>,
    secret_refs: Vec<SecretRefSite>,
    assets: Vec<AssetFile>,
    asset_paths: Vec<AssetPath>,
    root_path: PathBuf,
}
impl Resolver {
    fn d(&mut self, code: &'static str, message: impl Into<String>, span: Span) {
        self.diagnostics.push(Diagnostic::new(code, message, span));
    }
    fn dh(
        &mut self,
        code: &'static str,
        message: impl Into<String>,
        span: Span,
        help: impl Into<String>,
    ) {
        self.diagnostics
            .push(Diagnostic::new(code, message, span).with_help(help));
    }
    fn ds(
        &mut self,
        code: &'static str,
        message: impl Into<String>,
        span: Span,
        secondary: Span,
        label: impl Into<String>,
        help: impl Into<String>,
    ) {
        self.diagnostics.push(
            Diagnostic::new(code, message, span)
                .with_secondary(secondary, label)
                .with_help(help),
        );
    }
    fn schema(&mut self, message: impl Into<String>, span: Span) {
        self.d("schema", message, span);
    }
    fn condition_error(&mut self, message: impl Into<String>, span: Span) {
        self.d("policy-invalid-condition", message, span);
    }
    fn tag_error(
        &mut self,
        message: impl Into<String>,
        span: &Span,
        help: impl Into<String>,
    ) -> Node {
        self.dh("invalid-tag", message, span.clone(), help);
        Node::null(span)
    }
    fn version_required(&mut self, name: &SecretName, span: &Span) -> Node {
        self.dh(
            "secret-version-required",
            format!("secret `{name}` must name a version"),
            span.clone(),
            format!("write !Secret {name}@1"),
        );
        Node::null(span)
    }
    fn deserialize(&mut self, value: Value, node: &Node) -> Option<ResolvedConfig> {
        match deserialize_config(value) {
            Ok(config) => Some(config),
            Err(error) => {
                let span = find_error_span(node, error.path(), &error.inner().to_string())
                    .unwrap_or_else(|| node.span.clone());
                self.diagnostics
                    .push(Diagnostic::new("schema", error.to_string(), span));
                None
            }
        }
    }
    fn expand_policies(&mut self, root: &mut Node) {
        let NodeKind::Map(entries) = &mut root.kind else {
            return;
        };
        let Some(index) = entries.iter().position(|entry| entry.key == "policies") else {
            return;
        };
        let span = entries[index].value.span.clone();
        let NodeKind::Seq(items) =
            std::mem::replace(&mut entries[index].value, Node::null(&span)).kind
        else {
            return;
        };
        let root_dir = self
            .root_path
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf();
        let expanded = items
            .into_iter()
            .filter_map(|item| self.expand_policy_item(item, &root_dir))
            .collect();
        entries[index].value = Node::new(NodeKind::Seq(expanded), span);
    }
    fn expand_policy_item(&mut self, item: Node, root_dir: &Path) -> Option<Node> {
        let span = item.span.clone();
        let base = span
            .file
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_path_buf();
        let (mut raw, mut kind, mut send_raw, mut conditions_node) = (None, None, false, None);
        match item.kind {
            NodeKind::String(path) => raw = Some(path),
            NodeKind::Map(entries) => {
                for entry in entries {
                    match entry.key.as_str() {
                        "path" => match entry.value.as_string() {
                            Some(path) => raw = Some(path.to_owned()),
                            None => {
                                self.schema("`path` must be a file path string", entry.value.span)
                            }
                        },
                        "kind" => match entry.value.as_string() {
                            Some(value) => {
                                match value.parse::<apple_dm_policy::ApplePolicyKind>() {
                                    Ok(parsed) => kind = Some(parsed),
                                    Err(error) => {
                                        self.d("policy-invalid-kind", error, entry.value.span)
                                    }
                                }
                            }
                            None => self.schema(
                                "`kind` must be profile, declaration or certificate",
                                entry.value.span,
                            ),
                        },
                        "raw" => match entry.value.kind {
                            NodeKind::Bool(value) => send_raw = value,
                            _ => self.schema("`raw` must be true or false", entry.value.span),
                        },
                        "conditions" => conditions_node = Some(entry.value),
                        key => self.schema(format!("unknown policy field `{key}`"), entry.key_span),
                    }
                }
            }
            _ => {
                self.schema(
                    "policy entries must be file paths or objects with a `path`",
                    span,
                );
                return None;
            }
        }
        let conditions = conditions_node.and_then(|node| self.parse_policy_conditions(node));
        let Some(raw) = raw else {
            self.schema("policy entry is missing `path`", span);
            return None;
        };
        let joined = join_relative(&base, &raw);
        let source = policy_source(&joined, root_dir, &raw);
        let extension = joined
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase());
        let is_android =
            kind.is_none() && matches!(extension.as_deref(), Some("yaml" | "yml" | "json"));
        let kind = match kind {
            Some(kind) => kind,
            None if is_android => apple_dm_policy::ApplePolicyKind::Profile,
            None => match extension.as_deref() {
                Some("mobileconfig" | "plist") => apple_dm_policy::ApplePolicyKind::Profile,
                _ => {
                    self.dh(
                        "policy-unclassified",
                        format!("cannot classify policy `{raw}` from its file extension"),
                        span.clone(),
                        "add `kind: declaration` or `kind: certificate` to the policy entry",
                    );
                    return None;
                }
            },
        };
        let bytes = match fs::read(&joined) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.dh(
                    "io",
                    format!("could not read policy `{raw}`: {error}"),
                    span,
                    format!("resolved path: {}", joined.display()),
                );
                return None;
            }
        };
        if is_android {
            let Ok(contents) = String::from_utf8(bytes) else {
                self.d(
                    "non-utf8",
                    format!("policy `{raw}` is not valid UTF-8"),
                    span,
                );
                return None;
            };
            if !self.sources.iter().any(|existing| existing.path == joined) {
                self.sources
                    .push(SourceFile::new(joined.clone(), contents.clone()));
            }
            let json = extension.as_deref() == Some("json");
            let document = match android_dm_policy::PolicyDocument::parse(&contents, json) {
                Ok(document) => {
                    if let Err(issues) = document.validate() {
                        for issue in issues {
                            self.d(
                                policy_code(&issue.code),
                                format!("{}: {}", raw, issue.message),
                                span.clone(),
                            );
                        }
                        return None;
                    }
                    document
                }
                Err(issue) => {
                    self.d(
                        policy_code(&issue.code),
                        format!("{}: {}", raw, issue.message),
                        span,
                    );
                    return None;
                }
            };
            let value = serde_json::json!({
                "source": document.id.clone().unwrap_or_else(|| source.clone()),
                "document": serde_json::to_value(&document).ok()?,
            });
            return Some(json_to_node(&value, &span));
        }
        match kind {
            apple_dm_policy::ApplePolicyKind::Profile => {
                match apple_dm_policy::validate_profile(&bytes) {
                    Ok(info) => {
                        if !send_raw && !info.is_signed {
                            self.warnings.push(Diagnostic::warning(
                            "unverified-profile",
                            format!("profile `{raw}` is unsigned and will be signed by the tenant CA; devices will show it as unverified unless `raw: true` is set"),
                            span.clone(),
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
                            self.d(code, format!("{}: {}", raw, issue.message), span.clone());
                        }
                        return None;
                    }
                }
            }
            apple_dm_policy::ApplePolicyKind::Declaration => {
                if let Err(error) = apple_dm_policy::validate_declaration(&bytes) {
                    self.d(
                        "policy-invalid-declaration",
                        format!("{}: {}", raw, error),
                        span,
                    );
                    return None;
                }
            }
            apple_dm_policy::ApplePolicyKind::Certificate => {
                if let Err(error) = apple_dm_policy::validate_certificate(&bytes) {
                    self.d(
                        "policy-invalid-certificate",
                        format!("{}: {}", raw, error),
                        span,
                    );
                    return None;
                }
            }
        }
        let sha256 = Sha256::from_bytes(&bytes);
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
        value.insert(
            "content".to_owned(),
            serde_json::json!({
                "bytes": base64::engine::general_purpose::STANDARD.encode(&bytes),
                "sha256": sha256.as_hex(),
            }),
        );
        Some(json_to_node(&Value::Object(value), &span))
    }
    fn parse_policy_conditions(&mut self, node: Node) -> Option<apple_dm_policy::PolicyConditions> {
        let span = node.span.clone();
        let NodeKind::Map(entries) = node.kind else {
            self.condition_error(
                "`conditions` must be an object with `os` and/or `os_version`",
                span,
            );
            return None;
        };
        let (mut os, mut os_version, mut ok) = (None, None, true);
        for entry in entries {
            let missing = match entry.key.as_str() {
                "os" => "`os` must be one of macos, ios, ipados, tvos, visionos",
                "os_version" => {
                    "`os_version` must be a version constraint string such as \">= 14, < 18\""
                }
                key => {
                    self.dh(
                        "policy-invalid-condition",
                        format!("unknown condition key `{key}`"),
                        entry.key_span,
                        "supported condition keys are `os` and `os_version`",
                    );
                    ok = false;
                    continue;
                }
            };
            match entry.value.as_string() {
                Some(value) if entry.key == "os" => os = Some(value.to_owned()),
                Some(value) => os_version = Some(value.to_owned()),
                None => {
                    self.condition_error(missing, entry.value.span);
                    ok = false;
                }
            }
        }
        match apple_dm_policy::PolicyConditions::parse(os.as_deref(), os_version.as_deref()) {
            Ok(conditions) if ok => Some(conditions),
            Ok(_) => None,
            Err(error) => {
                self.condition_error(error, span);
                None
            }
        }
    }
    fn resolve_file(&mut self, path: &Path, include: Option<Span>) -> Option<Node> {
        let canonical = match fs::canonicalize(path) {
            Ok(canonical) => canonical,
            Err(error) => {
                self.d(
                    "io",
                    format!("could not read `{}`: {error}", path.display()),
                    file_span(include, path),
                );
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
            self.dh(
                "extends-cycle",
                format!("extends cycle detected: {}", chain.join(" -> ")),
                file_span(include, path),
                "remove the circular `extends` reference",
            );
            return None;
        }
        if let Some(cached) = self.cache.get(&canonical) {
            return cached.clone();
        }
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.d(
                    "io",
                    format!("could not read `{}`: {error}", path.display()),
                    file_span(include, path),
                );
                self.cache.insert(canonical, None);
                return None;
            }
        };
        let source = match String::from_utf8(bytes) {
            Ok(source) => source,
            Err(error) => {
                self.dh(
                    "non-utf8",
                    format!(
                        "`{}` is not valid UTF-8: {}",
                        path.display(),
                        error.utf8_error()
                    ),
                    file_span(include, path),
                    "configuration files must be UTF-8 text",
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
        let Some(mut merged) = parse_document(&display, &source, &mut self.diagnostics) else {
            self.loading.pop();
            self.cache.insert(canonical, None);
            return None;
        };
        let extends = extract_extends(&mut merged, &mut self.diagnostics);
        for (relative_path, span) in extends {
            let parent = display.parent().unwrap_or_else(|| Path::new(""));
            if let Some(extended) =
                self.resolve_file(&join_relative(parent, &relative_path), Some(span))
            {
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
                        existing.value =
                            self.merge_nodes(existing.value.clone(), current_entry.value, path);
                        path.pop();
                    } else {
                        previous_entries.push(current_entry);
                    }
                }
                Node::new(NodeKind::Map(previous_entries), previous_span)
            }
            (previous_kind, current_kind) => {
                let path = if path.is_empty() {
                    "root".to_owned()
                } else {
                    path.join(".")
                };
                let message = if matches!(previous_kind, NodeKind::Seq(_))
                    && matches!(current_kind, NodeKind::Seq(_))
                {
                    format!("`{path}` is defined as an array in more than one file")
                } else {
                    format!("`{path}` is defined in more than one file")
                };
                self.ds(
                    "extends-conflict",
                    message,
                    current_span,
                    previous_span.clone(),
                    "previously defined here",
                    "remove the duplicate definition from one of the files",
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
                let resolved = entries
                    .into_iter()
                    .map(|entry| {
                        path.push(entry.key.clone());
                        let value = self.resolve_tags(entry.value, path);
                        path.pop();
                        MapEntry {
                            key: entry.key,
                            key_span: entry.key_span,
                            value,
                        }
                    })
                    .collect();
                Node::new(NodeKind::Map(resolved), span)
            }
            other => Node::new(other, span),
        }
    }
    fn resolve_secret_map(&mut self, entries: Vec<MapEntry>, span: Span) -> Node {
        let (mut name_entry, mut version_entry) = (None, None);
        for entry in entries {
            match entry.key.as_str() {
                "$secret" => name_entry = Some(entry),
                "version" => version_entry = Some(entry),
                key => self.dh(
                    "invalid-tag",
                    format!("unknown key `{key}` in secret reference"),
                    entry.key_span,
                    "a secret reference has only `$secret` and `version`",
                ),
            }
        }
        let Some(name_entry) = name_entry else {
            return Node::null(&span);
        };
        let Some(raw) = name_entry.value.as_string() else {
            return self.tag_error(
                "`$secret` expects a secret name string",
                &span,
                "write {\"$secret\": \"name\", \"version\": 1} or use !Secret name@1",
            );
        };
        let Some(name) = self.secret_name(raw, &name_entry.value.span) else {
            return Node::null(&span);
        };
        let Some(version_entry) = version_entry else {
            return self.version_required(&name, &span);
        };
        let version = match &version_entry.value.kind {
            NodeKind::Int(value) if *value >= 1 && *value <= i64::from(u32::MAX) => *value as u32,
            NodeKind::Uint(value) if *value >= 1 && *value <= u64::from(u32::MAX) => *value as u32,
            _ => {
                return self.tag_error(
                    "secret version must be a positive integer",
                    &version_entry.value.span,
                    "for example \"version\": 1",
                );
            }
        };
        self.secret_node(SecretRef { name, version }, span)
    }
    fn secret_name(&mut self, raw: &str, span: &Span) -> Option<SecretName> {
        match SecretName::parse(raw) {
            Ok(name) => Some(name),
            Err(error) => {
                self.dh(
                    "invalid-tag",
                    format!("invalid secret name `{raw}`: {error}"),
                    span.clone(),
                    "secret names must match ^[a-z0-9][a-z0-9_-]{0,62}$",
                );
                None
            }
        }
    }
    fn secret_node(&mut self, reference: SecretRef, span: Span) -> Node {
        self.secret_refs.push(SecretRefSite {
            reference: reference.clone(),
            span: span.clone(),
        });
        map_node(
            vec![
                map_entry_node(
                    "$secret",
                    string_node(reference.name.to_string(), &span),
                    &span,
                ),
                map_entry_node(
                    "version",
                    Node::new(NodeKind::Uint(u64::from(reference.version)), span.clone()),
                    &span,
                ),
            ],
            &span,
        )
    }
    fn resolve_dollar(&mut self, entry: MapEntry, span: Span, path: &mut Vec<String>) -> Node {
        match entry.key.as_str() {
            "$secret" => match entry.value.as_string() {
                Some(raw) => self.resolve_secret_text(&raw.to_owned(), span),
                None => self.tag_error(
                    "`$secret` expects a secret name string",
                    &span,
                    "write {\"$secret\": \"name\", \"version\": 1} or use !Secret name@1",
                ),
            },
            "$file" => match entry.value.as_string() {
                Some(raw) => self.resolve_file_tag(&raw.to_owned(), span, path),
                None => self.tag_error(
                    "`$file` expects a file path string",
                    &span,
                    "write {\"$file\": \"./path\"} or use !File ./path",
                ),
            },
            key => {
                self.dh(
                    "reserved-key",
                    format!("unknown reserved key `{key}`"),
                    span.clone(),
                    "objects whose only key starts with `$` are reserved for `$secret` and `$file`",
                );
                let value = self.resolve_tags(entry.value, path);
                Node::new(
                    NodeKind::Map(vec![MapEntry {
                        key: entry.key,
                        key_span: entry.key_span,
                        value,
                    }]),
                    span,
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
                Some(raw) => self.resolve_secret_text(&raw.to_owned(), span),
                None => self.tag_error(
                    "`!Secret` expects a secret reference",
                    &span,
                    "write !Secret name@version, for example !Secret support-email@1",
                ),
            },
            "!File" => match value.as_string() {
                Some(raw) => self.resolve_file_tag(&raw.to_owned(), span, path),
                None => self.tag_error(
                    "`!File` expects a file path",
                    &span,
                    "write !File ./path, for example !File ./logo.png",
                ),
            },
            _ => {
                self.dh(
                    "unknown-tag",
                    format!("unknown tag `{tag}`"),
                    span,
                    "supported tags are `!Secret` and `!File`",
                );
                self.resolve_tags(value, path)
            }
        }
    }
    fn resolve_secret_text(&mut self, raw: &str, span: Span) -> Node {
        let Some((name_raw, version_raw)) = raw.rsplit_once('@') else {
            let Some(name) = self.secret_name(raw, &span) else {
                return Node::null(&span);
            };
            return self.version_required(&name, &span);
        };
        let Some(name) = self.secret_name(name_raw, &span) else {
            return Node::null(&span);
        };
        match version_raw.parse::<u32>() {
            Ok(version) if version >= 1 => self.secret_node(SecretRef { name, version }, span),
            _ => {
                self.dh(
                    "invalid-tag",
                    format!("invalid secret version `{version_raw}`"),
                    span.clone(),
                    format!("write !Secret {name}@1"),
                );
                Node::null(&span)
            }
        }
    }
    fn resolve_file_tag(&mut self, raw: &str, span: Span, path: &[String]) -> Node {
        let parent = span.file.parent().unwrap_or_else(|| Path::new(""));
        let joined = join_relative(parent, raw);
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
                self.dh(code, message, span.clone(), help);
                return Node::null(&span);
            }
        };
        if !metadata.is_file() {
            self.dh(
                "not-a-file",
                format!("`{raw}` is not a regular file"),
                span.clone(),
                "point `!File` and `$file` at a file, not a directory",
            );
            return Node::null(&span);
        }
        let bytes = match fs::read(&joined) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.d(
                    "io",
                    format!("could not read `{raw}`: {error}"),
                    span.clone(),
                );
                return Node::null(&span);
            }
        };
        if !(path.len() == 2 && path[0] == "tenant" && path[1] == "icon") {
            return match String::from_utf8(bytes) {
                Ok(contents) => Node::new(NodeKind::String(contents), span),
                Err(error) => {
                    self.dh(
                        "non-utf8",
                        format!("`{raw}` is not valid UTF-8: {}", error.utf8_error()),
                        span.clone(),
                        "binary files can only be used in asset fields such as `tenant.icon`",
                    );
                    Node::null(&span)
                }
            };
        }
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
        let object = map_node(
            vec![
                map_entry_node("sha256", string_node(sha256.as_hex(), &span), &span),
                map_entry_node("size", Node::new(NodeKind::Uint(size), span.clone()), &span),
                map_entry_node("name", string_node(name, &span), &span),
            ],
            &span,
        );
        map_node(vec![map_entry_node("$file", object, &span)], &span)
    }
}
fn json_to_node(value: &Value, span: &Span) -> Node {
    let kind = match value {
        Value::Null => NodeKind::Null,
        Value::Bool(value) => NodeKind::Bool(*value),
        Value::Number(number) => match (number.as_i64(), number.as_u64()) {
            (Some(value), _) => NodeKind::Int(value),
            (None, Some(value)) => NodeKind::Uint(value),
            _ => NodeKind::Float(number.as_f64().unwrap_or_default()),
        },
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
    let value = entries.remove(index).value;
    match value.kind {
        NodeKind::String(path) => vec![(path, value.span)],
        NodeKind::Seq(items) => items
            .into_iter()
            .filter_map(|item| match item.kind {
                NodeKind::String(path) => Some((path, item.span)),
                _ => {
                    diagnostics.push(Diagnostic::new(
                        "schema",
                        "`extends` entries must be file paths",
                        item.span,
                    ));
                    None
                }
            })
            .collect(),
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
fn normalize_lexically(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else {
                    out.push("..");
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
