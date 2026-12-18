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
macro_rules! diag {
    ($this:ident; $code:expr; $message:expr; $span:expr) => {
        $this.d($code, $message, $span)
    };
    ($this:ident; $code:expr; $message:expr; $span:expr; $help:expr) => {
        $this.dh($code, $message, $span, $help)
    };
    ($this:ident; $code:expr; $message:expr; $span:expr; secondary $secondary:expr; label $label:expr; help $help:expr) => {
        $this.diagnostics.push(
            Diagnostic::new($code, $message, $span)
                .with_secondary($secondary, $label)
                .with_help($help),
        )
    };
}
macro_rules! fail_node {
    ($this:ident; $code:expr; $message:expr; $span:expr) => {{
        $this.d($code, $message, $span);
        return None;
    }};
    ($this:ident; $code:expr; $message:expr; $span:expr; $help:expr) => {{
        $this.dh($code, $message, $span, $help);
        return None;
    }};
}
macro_rules! error_node {
    ($this:ident; $code:expr; $message:expr; $span:expr) => {{
        $this.d($code, $message, $span.clone());
        Node::null($span)
    }};
    ($this:ident; $code:expr; $message:expr; $span:expr; $help:expr) => {{
        $this.dh($code, $message, $span.clone(), $help);
        Node::null($span)
    }};
}
macro_rules! diag_vec {
    ($vec:expr; $code:expr; $message:expr; $span:expr) => {
        $vec.push(Diagnostic::new($code, $message, $span))
    };
    ($vec:expr; $code:expr; $message:expr; $span:expr; $help:expr) => {
        $vec.push(Diagnostic::new($code, $message, $span).with_help($help))
    };
}
macro_rules! warn_diag {
    ($this:ident; $code:expr; $message:expr; $span:expr) => {
        $this
            .warnings
            .push(Diagnostic::warning($code, $message, $span))
    };
}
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
                diag_vec!(diagnostics; "missing-secret"; format!("secret `{name}` does not exist"); site.span.clone(); format!("create it with `mttx secret create {name}`"));
                continue;
            };
            if site.reference.version != info.latest_version {
                let message = format!(
                    "secret `{name}` is referenced at version {}, but the latest live version is {}",
                    site.reference.version, info.latest_version
                );
                let help = format!(
                    "update the reference to `!Secret {name}@{}`",
                    info.latest_version
                );
                diag_vec!(diagnostics; "stale-secret"; message; site.span.clone(); help);
            }
        }
        Diagnostics::from_parts(diagnostics, self.sources.clone())
    }
}
pub fn resolve(path: impl AsRef<Path>) -> Result<Resolved, Diagnostics> {
    let path = path.as_ref();
    let mut resolver = Resolver {
        root_path: path.to_path_buf(),
        ..Default::default()
    };
    if let Some(root) = resolver.resolve_file(path, None) {
        let mut path_stack = Vec::new();
        let mut node = resolver.resolve_tags(root, &mut path_stack);
        resolver.expand_policies(&mut node);
        let mut conversion = Vec::new();
        let value = node.to_json(&mut conversion);
        resolver.diagnostics.extend(conversion);
        if let Some(value) = value
            && let Some(config) = resolver.deserialize(value, &node)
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
                let Some(item) = items.get(*index) else { break };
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
    if let Some(entry) = backticked_field(inner)
        .and_then(|field| map_entry(current, field).or_else(|| map_entry(root, field)))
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
fn parent_dir(path: &Path) -> &Path {
    path.parent().unwrap_or_else(|| Path::new(""))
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
#[derive(Default)]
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
    fn add_source(&mut self, path: PathBuf, contents: String) {
        if !self.sources.iter().any(|source| source.path == path) {
            self.sources.push(SourceFile::new(path, contents));
        }
    }
    fn version_required(&mut self, name: &SecretName, span: &Span) -> Node {
        diag!(self; "secret-version-required"; format!("secret `{name}` must name a version"); span.clone(); format!("write !Secret {name}@1"));
        Node::null(span)
    }
    fn deserialize(&mut self, value: Value, node: &Node) -> Option<ResolvedConfig> {
        match deserialize_config(value) {
            Ok(config) => Some(config),
            Err(error) => {
                let span = find_error_span(node, error.path(), &error.inner().to_string())
                    .unwrap_or_else(|| node.span.clone());
                diag_vec!(self.diagnostics; "schema"; error.to_string(); span);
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
        let root_dir = parent_dir(&self.root_path).to_path_buf();
        let expanded = items
            .into_iter()
            .filter_map(|item| self.expand_policy_item(item, &root_dir))
            .collect();
        entries[index].value = Node::new(NodeKind::Seq(expanded), span);
    }
    fn parse_policy_input(
        &mut self,
        item: Node,
    ) -> Option<(
        Span,
        Option<String>,
        Option<apple_dm_policy::ApplePolicyKind>,
        bool,
        Option<Node>,
    )> {
        let span = item.span.clone();
        let (mut raw, mut kind, mut send_raw, mut conditions_node) = (None, None, false, None);
        match item.kind {
            NodeKind::String(path) => raw = Some(path),
            NodeKind::Map(entries) => {
                for entry in entries {
                    match entry.key.as_str() {
                        "path" => match entry.value.as_string() {
                            Some(path) => raw = Some(path.to_owned()),
                            None => {
                                diag!(self; "schema"; "`path` must be a file path string"; entry.value.span)
                            }
                        },
                        "kind" => match entry.value.as_string() {
                            Some(value) => {
                                match value.parse::<apple_dm_policy::ApplePolicyKind>() {
                                    Ok(parsed) => kind = Some(parsed),
                                    Err(error) => {
                                        diag!(self; "policy-invalid-kind"; error; entry.value.span)
                                    }
                                }
                            }
                            None => {
                                diag!(self; "schema"; "`kind` must be profile, declaration or certificate"; entry.value.span)
                            }
                        },
                        "raw" => match entry.value.kind {
                            NodeKind::Bool(value) => send_raw = value,
                            _ => {
                                diag!(self; "schema"; "`raw` must be true or false"; entry.value.span)
                            }
                        },
                        "conditions" => conditions_node = Some(entry.value),
                        key => {
                            diag!(self; "schema"; format!("unknown policy field `{key}`"); entry.key_span)
                        }
                    }
                }
            }
            _ => {
                diag!(self; "schema"; "policy entries must be file paths or objects with a `path`"; span);
                return None;
            }
        }
        Some((span, raw, kind, send_raw, conditions_node))
    }
    fn expand_policy_item(&mut self, item: Node, root_dir: &Path) -> Option<Node> {
        let Some((span, raw, requested_kind, send_raw, conditions_node)) =
            self.parse_policy_input(item)
        else {
            return None;
        };
        let base = parent_dir(&span.file).to_path_buf();
        let conditions = conditions_node.and_then(|node| self.parse_policy_conditions(node));
        let Some(raw) = raw else {
            fail_node!(self; "schema"; "policy entry is missing `path`"; span)
        };
        let joined = join_relative(&base, &raw);
        let source = policy_source(&joined, root_dir, &raw);
        let extension = joined
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase());
        let is_android = requested_kind.is_none()
            && matches!(extension.as_deref(), Some("yaml" | "yml" | "json"));
        let kind = match requested_kind {
            Some(kind) => kind,
            None if is_android => apple_dm_policy::ApplePolicyKind::Profile,
            None => match extension.as_deref() {
                Some("mobileconfig" | "plist") => apple_dm_policy::ApplePolicyKind::Profile,
                _ => {
                    fail_node!(self; "policy-unclassified"; format!("cannot classify policy `{raw}` from its file extension"); span.clone(); "add `kind: declaration` or `kind: certificate` to the policy entry")
                }
            },
        };
        let bytes = match fs::read(&joined) {
            Ok(bytes) => bytes,
            Err(error) => {
                fail_node!(self; "io"; format!("could not read policy `{raw}`: {error}"); span; format!("resolved path: {}", joined.display()))
            }
        };
        if is_android {
            let Ok(contents) = String::from_utf8(bytes) else {
                fail_node!(self; "non-utf8"; format!("policy `{raw}` is not valid UTF-8"); span)
            };
            self.add_source(joined.clone(), contents.clone());
            let json = extension.as_deref() == Some("json");
            let parsed = match android_dm_policy::PolicyDocument::parse(&contents, json) {
                Ok(document) => document.validate().map(|_| document),
                Err(issue) => Err(vec![issue]),
            };
            let document = match parsed {
                Ok(document) => document,
                Err(issues) => {
                    for issue in issues {
                        let code = policy_code(&issue.code);
                        diag!(self; code; format!("{raw}: {}", issue.message); span.clone());
                    }
                    return None;
                }
            };
            let source = document.id.clone().unwrap_or_else(|| source.clone());
            let document = serde_json::to_value(&document).ok()?;
            let value = serde_json::json!({ "source": source, "document": document });
            return Some(json_to_node(&value, &span));
        }
        match kind {
            apple_dm_policy::ApplePolicyKind::Profile => {
                match apple_dm_policy::validate_profile(&bytes) {
                    Ok(info) => {
                        if !send_raw && !info.is_signed {
                            warn_diag!(self; "unverified-profile"; format!("profile `{raw}` is unsigned and will be signed by the tenant CA; devices will show it as unverified unless `raw: true` is set"); span.clone());
                        }
                    }
                    Err(issues) => {
                        for issue in issues {
                            let code = match issue.code {
                                "profile-too-large" => "profile-too-large",
                                "mdm-payload" => "profile-mdm-payload",
                                _ => "profile-invalid",
                            };
                            diag!(self; code; format!("{raw}: {}", issue.message); span.clone());
                        }
                        return None;
                    }
                }
            }
            apple_dm_policy::ApplePolicyKind::Declaration => {
                if let Err(error) = apple_dm_policy::validate_declaration(&bytes) {
                    fail_node!(self; "policy-invalid-declaration"; format!("{raw}: {error}"); span)
                }
            }
            apple_dm_policy::ApplePolicyKind::Certificate => {
                if let Err(error) = apple_dm_policy::validate_certificate(&bytes) {
                    fail_node!(self; "policy-invalid-certificate"; format!("{raw}: {error}"); span)
                }
            }
        }
        let sha256 = Sha256::from_bytes(&bytes);
        let content = serde_json::json!({
            "bytes": base64::engine::general_purpose::STANDARD.encode(&bytes),
            "sha256": sha256.as_hex(),
        });
        let mut value = serde_json::Map::from_iter([
            ("source".to_owned(), Value::String(source)),
            ("kind".to_owned(), Value::String(kind.as_str().to_owned())),
            ("raw".to_owned(), Value::Bool(send_raw)),
            ("content".to_owned(), content),
        ]);
        if let Some(conditions) = conditions {
            value.insert(
                "conditions".to_owned(),
                serde_json::to_value(conditions).ok()?,
            );
        }
        Some(json_to_node(&Value::Object(value), &span))
    }
    fn parse_policy_conditions(&mut self, node: Node) -> Option<apple_dm_policy::PolicyConditions> {
        let span = node.span.clone();
        let NodeKind::Map(entries) = node.kind else {
            fail_node!(self; "policy-invalid-condition"; "`conditions` must be an object with `os` and/or `os_version`"; span)
        };
        let (mut os, mut os_version, mut ok) = (None, None, true);
        for entry in entries {
            let is_os = entry.key == "os";
            let value = match entry.key.as_str() {
                "os" | "os_version" => match entry.value.as_string() {
                    Some(value) => value,
                    None => {
                        let message = if is_os {
                            "`os` must be one of macos, ios, ipados, tvos, visionos"
                        } else {
                            "`os_version` must be a version constraint string such as \">= 14, < 18\""
                        };
                        diag!(self; "policy-invalid-condition"; message; entry.value.span);
                        ok = false;
                        continue;
                    }
                },
                key => {
                    diag!(self; "policy-invalid-condition"; format!("unknown condition key `{key}`"); entry.key_span; "supported condition keys are `os` and `os_version`");
                    ok = false;
                    continue;
                }
            };
            if is_os {
                os = Some(value.to_owned());
            } else {
                os_version = Some(value.to_owned());
            }
        }
        match apple_dm_policy::PolicyConditions::parse(os.as_deref(), os_version.as_deref()) {
            Ok(conditions) if ok => Some(conditions),
            Ok(_) => None,
            Err(error) => {
                diag!(self; "policy-invalid-condition"; error; span);
                None
            }
        }
    }
    fn resolve_file(&mut self, path: &Path, include: Option<Span>) -> Option<Node> {
        let canonical = match fs::canonicalize(path) {
            Ok(canonical) => canonical,
            Err(error) => {
                fail_node!(self; "io"; format!("could not read `{}`: {error}", path.display()); file_span(include, path))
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
            fail_node!(self; "extends-cycle"; format!("extends cycle detected: {}", chain.join(" -> ")); file_span(include, path); "remove the circular `extends` reference")
        }
        if let Some(cached) = self.cache.get(&canonical) {
            return cached.clone();
        }
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                diag!(self; "io"; format!("could not read `{}`: {error}", path.display()); file_span(include, path));
                self.cache.insert(canonical, None);
                return None;
            }
        };
        let source = match String::from_utf8(bytes) {
            Ok(source) => source,
            Err(error) => {
                diag!(self; "non-utf8"; format!(
                        "`{}` is not valid UTF-8: {}",
                        path.display(),
                        error.utf8_error()
                    ); file_span(include, path); "configuration files must be UTF-8 text");
                self.cache.insert(canonical, None);
                return None;
            }
        };
        let display = path.to_path_buf();
        self.add_source(display.clone(), source.clone());
        self.loading.push((canonical.clone(), display.clone()));
        let Some(mut merged) = parse_document(&display, &source, &mut self.diagnostics) else {
            self.loading.pop();
            self.cache.insert(canonical, None);
            return None;
        };
        let extends = extract_extends(&mut merged, &mut self.diagnostics);
        for (relative_path, span) in extends {
            let parent = parent_dir(&display);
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
                let array = matches!(previous_kind, NodeKind::Seq(_))
                    && matches!(current_kind, NodeKind::Seq(_));
                let suffix = if array { "as an array " } else { "" };
                let message = format!("`{path}` is defined {suffix}in more than one file");
                diag!(self; "extends-conflict"; message; current_span; secondary previous_span.clone(); label "previously defined here"; help "remove the duplicate definition from one of the files");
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
                    .map(|mut entry| {
                        path.push(entry.key.clone());
                        entry.value = self.resolve_tags(entry.value, path);
                        path.pop();
                        entry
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
                key => {
                    diag!(self; "invalid-tag"; format!("unknown key `{key}` in secret reference"); entry.key_span; "a secret reference has only `$secret` and `version`")
                }
            }
        }
        let Some(name_entry) = name_entry else {
            return Node::null(&span);
        };
        let Some(raw) = name_entry.value.as_string() else {
            return error_node!(self; "invalid-tag"; "`$secret` expects a secret name string"; &span; "write {\"$secret\": \"name\", \"version\": 1} or use !Secret name@1");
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
                return error_node!(self; "invalid-tag"; "secret version must be a positive integer"; &version_entry.value.span; "for example \"version\": 1");
            }
        };
        self.secret_node(SecretRef { name, version }, span)
    }
    fn secret_name(&mut self, raw: &str, span: &Span) -> Option<SecretName> {
        match SecretName::parse(raw) {
            Ok(name) => Some(name),
            Err(error) => {
                diag!(self; "invalid-tag"; format!("invalid secret name `{raw}`: {error}"); span.clone(); "secret names must match ^[a-z0-9][a-z0-9_-]{0,62}$");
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
                None => {
                    error_node!(self; "invalid-tag"; "`$secret` expects a secret name string"; &span; "write {\"$secret\": \"name\", \"version\": 1} or use !Secret name@1")
                }
            },
            "$file" => match entry.value.as_string() {
                Some(raw) => self.resolve_file_tag(&raw.to_owned(), span, path),
                None => {
                    error_node!(self; "invalid-tag"; "`$file` expects a file path string"; &span; "write {\"$file\": \"./path\"} or use !File ./path")
                }
            },
            key => {
                diag!(self; "reserved-key"; format!("unknown reserved key `{key}`"); span.clone(); "objects whose only key starts with `$` are reserved for `$secret` and `$file`");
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
                None => {
                    error_node!(self; "invalid-tag"; "`!Secret` expects a secret reference"; &span; "write !Secret name@version, for example !Secret support-email@1")
                }
            },
            "!File" => match value.as_string() {
                Some(raw) => self.resolve_file_tag(&raw.to_owned(), span, path),
                None => {
                    error_node!(self; "invalid-tag"; "`!File` expects a file path"; &span; "write !File ./path, for example !File ./logo.png")
                }
            },
            _ => {
                diag!(self; "unknown-tag"; format!("unknown tag `{tag}`"); span; "supported tags are `!Secret` and `!File`");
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
                diag!(self; "invalid-tag"; format!("invalid secret version `{version_raw}`"); span.clone(); format!("write !Secret {name}@1"));
                Node::null(&span)
            }
        }
    }
    fn resolve_file_tag(&mut self, raw: &str, span: Span, path: &[String]) -> Node {
        let parent = parent_dir(&span.file);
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
                diag!(self; code; message; span.clone(); help);
                return Node::null(&span);
            }
        };
        if !metadata.is_file() {
            return error_node!(self; "not-a-file"; format!("`{raw}` is not a regular file"); &span; "point `!File` and `$file` at a file, not a directory");
        }
        let bytes = match fs::read(&joined) {
            Ok(bytes) => bytes,
            Err(error) => {
                return error_node!(self; "io"; format!("could not read `{raw}`: {error}"); &span);
            }
        };
        if !(path.len() == 2 && path[0] == "tenant" && path[1] == "icon") {
            return match String::from_utf8(bytes) {
                Ok(contents) => Node::new(NodeKind::String(contents), span),
                Err(error) => {
                    error_node!(self; "non-utf8"; format!("`{raw}` is not valid UTF-8: {}", error.utf8_error()); &span; "binary files can only be used in asset fields such as `tenant.icon`")
                }
            };
        }
        let sha256 = Sha256::from_bytes(&bytes);
        let size = bytes.len() as u64;
        let filename = Path::new(raw).file_name().or_else(|| joined.file_name());
        let name = filename.and_then(|n| n.to_str()).unwrap_or(raw).to_owned();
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
                    diag_vec!(diagnostics; "schema"; "`extends` entries must be file paths"; item.span);
                    None
                }
            })
            .collect(),
        _ => {
            diag_vec!(diagnostics; "schema"; "`extends` must be a file path or a list of file paths"; value.span);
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
