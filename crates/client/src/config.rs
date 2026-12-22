//! Finding and reading top-level metadata from a Mattrax configuration file.

use std::path::{Path, PathBuf};

use mttx_domain::TenantId;

use crate::client::CLOUD_URL;
use crate::files::Files;

/// The entry file names searched for in a directory.
pub const CONFIG_NAMES: &[&str] = &["mattrax.yaml", "mattrax.yml", "mattrax.json"];

/// Key facts read from a config file's `tenant:` block.
#[derive(Clone, Debug, Default)]
pub struct Metadata {
    pub path: PathBuf,
    pub server: Option<String>,
    pub tenant_id: Option<TenantId>,
    pub tenant_name: Option<String>,
}

impl Metadata {
    /// The server URL, defaulting to Mattrax Cloud when omitted.
    pub fn server_url(&self) -> String {
        self.server.clone().unwrap_or_else(|| CLOUD_URL.to_owned())
    }

    pub fn tenant_id(&self) -> Result<TenantId, String> {
        self.tenant_id.clone().ok_or_else(|| {
            format!(
                "{} does not set `tenant.id`; run `mttx init` or add it to the configuration",
                self.path.display()
            )
        })
    }
}

/// Find `mattrax.yaml`, `mattrax.yml` or `mattrax.json` in `start` or its ancestors.
pub fn find(files: &dyn Files, start: &Path) -> Option<PathBuf> {
    let mut directory = start.to_path_buf();
    loop {
        for name in CONFIG_NAMES {
            let candidate = directory.join(name);
            if files.is_file(&candidate) {
                return Some(candidate);
            }
        }
        if !directory.pop() {
            return None;
        }
    }
}

/// Read the entry file in `start` or an ancestor.
pub fn load_metadata(files: &dyn Files, start: &Path) -> Result<Metadata, String> {
    let path = find(files, start).ok_or(
        "no mattrax configuration found (expected mattrax.yaml or mattrax.json in this directory or a parent)",
    )?;
    read_metadata(files, &path)
}

/// Read metadata from one config file, following `extends` for missing
/// `tenant` fields.
pub fn read_metadata(files: &dyn Files, path: &Path) -> Result<Metadata, String> {
    let mut metadata = Metadata {
        path: path.to_path_buf(),
        ..Metadata::default()
    };
    read_into(files, path, &mut metadata, 0)?;
    Ok(metadata)
}

fn read_into(
    files: &dyn Files,
    path: &Path,
    metadata: &mut Metadata,
    depth: usize,
) -> Result<(), String> {
    if depth > 32 {
        return Err("configuration extends chain is too deep".to_owned());
    }
    let bytes = files
        .read(path)
        .map_err(|error| format!("could not read '{}': {error}", path.display()))?;
    let text = String::from_utf8(bytes)
        .map_err(|error| format!("could not read '{}': {error}", path.display()))?;
    let value: serde_json::Value = parse_config_value(path, &text)?;

    if let Some(tenant) = value.get("tenant") {
        if metadata.server.is_none()
            && let Some(server) = tenant.get("server").and_then(serde_json::Value::as_str)
        {
            metadata.server = Some(server.trim_end_matches('/').to_owned());
        }
        if metadata.tenant_id.is_none()
            && let Some(id) = tenant.get("id").and_then(serde_json::Value::as_str)
        {
            metadata.tenant_id =
                Some(TenantId::parse(id).map_err(|error| {
                    format!("invalid tenant.id in '{}': {error}", path.display())
                })?);
        }
        if metadata.tenant_name.is_none()
            && let Some(name) = tenant.get("name").and_then(serde_json::Value::as_str)
        {
            metadata.tenant_name = Some(name.to_owned());
        }
    }

    if let Some(extends) = value.get("extends") {
        let base = path.parent().unwrap_or_else(|| Path::new("."));
        let paths: Vec<&str> = match extends {
            serde_json::Value::String(path) => vec![path.as_str()],
            serde_json::Value::Array(items) => {
                items.iter().filter_map(serde_json::Value::as_str).collect()
            }
            _ => Vec::new(),
        };
        for relative in paths {
            read_into(files, &base.join(relative), metadata, depth + 1)?;
        }
    }
    Ok(())
}

fn parse_config_value(path: &Path, text: &str) -> Result<serde_json::Value, String> {
    if path.extension().and_then(|ext| ext.to_str()) == Some("json") {
        return serde_json::from_str(text)
            .map_err(|error| format!("could not parse '{}': {error}", path.display()));
    }
    let value: serde_norway::Value = serde_norway::from_str(text)
        .map_err(|error| format!("could not parse '{}': {error}", path.display()))?;
    Ok(yaml_to_json(value))
}

fn yaml_to_json(value: serde_norway::Value) -> serde_json::Value {
    match value {
        serde_norway::Value::Null => serde_json::Value::Null,
        serde_norway::Value::Bool(value) => serde_json::Value::Bool(value),
        serde_norway::Value::Number(value) => {
            serde_json::to_value(value).unwrap_or(serde_json::Value::Null)
        }
        serde_norway::Value::String(value) => serde_json::Value::String(value),
        serde_norway::Value::Sequence(items) => {
            serde_json::Value::Array(items.into_iter().map(yaml_to_json).collect())
        }
        serde_norway::Value::Mapping(map) => {
            let mut object = serde_json::Map::new();
            for (key, value) in map {
                let key = match key {
                    serde_norway::Value::String(key) => key,
                    other => serde_json::to_string(&yaml_to_json(other)).unwrap_or_default(),
                };
                object.insert(key, yaml_to_json(value));
            }
            serde_json::Value::Object(object)
        }
        serde_norway::Value::Tagged(tagged) => yaml_to_json(tagged.value),
    }
}

/// Path used when the user didn't pass a config path to `mttx validate`.
pub fn load_path(files: &dyn Files, start: &Path) -> Result<PathBuf, String> {
    find(files, start).ok_or_else(|| {
        "no mattrax configuration found (expected mattrax.yaml or mattrax.json in this directory or a parent)"
            .to_owned()
    })
}
