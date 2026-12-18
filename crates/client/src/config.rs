use crate::client::CLOUD_URL;
use mttx_domain::TenantId;
use std::fs;
use std::path::{Path, PathBuf};
pub const CONFIG_NAMES: &[&str] = &["mattrax.yaml", "mattrax.yml", "mattrax.json"];
#[derive(Clone, Debug, Default)]
pub struct Metadata {
    pub path: PathBuf,
    pub server: Option<String>,
    pub tenant_id: Option<TenantId>,
    pub tenant_name: Option<String>,
}
impl Metadata {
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
pub fn find() -> Option<PathBuf> {
    let mut directory = std::env::current_dir().ok()?;
    loop {
        for name in CONFIG_NAMES {
            let candidate = directory.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        if !directory.pop() {
            return None;
        }
    }
}
pub fn load_metadata() -> Result<Metadata, String> {
    let path = find().ok_or(
        "no mattrax configuration found (expected mattrax.yaml or mattrax.json in this directory or a parent)",
    )?;
    read_metadata(&path)
}
pub fn read_metadata(path: &Path) -> Result<Metadata, String> {
    let mut metadata = Metadata {
        path: path.to_path_buf(),
        ..Metadata::default()
    };
    read_into(path, &mut metadata, 0)?;
    Ok(metadata)
}
fn read_into(path: &Path, metadata: &mut Metadata, depth: usize) -> Result<(), String> {
    if depth > 32 {
        return Err("configuration extends chain is too deep".to_owned());
    }
    let text = fs::read_to_string(path)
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
            read_into(&base.join(relative), metadata, depth + 1)?;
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
    serde_json::to_value(value).unwrap_or(serde_json::Value::Null)
}
pub fn load_path() -> Result<PathBuf, String> {
    find().ok_or_else(|| {
        "no mattrax configuration found (expected mattrax.yaml or mattrax.json in this directory or a parent)"
            .to_owned()
    })
}
