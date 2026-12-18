use crate::client::Client;
use crate::error::Error;
use crate::transfer;
use mttx_api::DeploymentList;
use mttx_config::{AssetFile, Diagnostics, Resolved};
use mttx_domain::{Deployment, DeploymentVersion, Sha256, TenantId};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
fn other(message: impl Into<String>) -> Error {
    Error::Other(message.into())
}
pub async fn check_secrets(
    client: &mut Client,
    tenant: &TenantId,
    resolved: &Resolved,
) -> Result<Diagnostics, Error> {
    let known = client.list_secrets(tenant, false).await?.items;
    Ok(resolved.check_secrets(&known))
}
pub async fn create(
    client: &mut Client,
    tenant: &TenantId,
    resolved: &Resolved,
    message: Option<String>,
    jobs: usize,
) -> Result<Deployment, Error> {
    let diagnostics = check_secrets(client, tenant, resolved).await?;
    if !diagnostics.is_empty() {
        return Err(Error::Config(diagnostics));
    }
    transfer::upload_assets(client, tenant, &resolved.asset_paths, jobs).await?;
    client
        .create_deployment(tenant, resolved.config.clone(), message)
        .await
}
pub async fn list(client: &mut Client, tenant: &TenantId) -> Result<DeploymentList, Error> {
    let first = client.list_deployments(tenant, Some(100), None).await?;
    let active = first.active;
    let mut items = first.items;
    let mut cursor = first.next_cursor;
    while let Some(next) = cursor {
        let page = client
            .list_deployments(tenant, Some(100), Some(next))
            .await?;
        items.extend(page.items);
        cursor = page.next_cursor;
    }
    Ok(DeploymentList {
        items,
        active,
        next_cursor: None,
    })
}
pub async fn active_deployment(
    client: &mut Client,
    tenant: &TenantId,
) -> Result<Option<DeploymentVersion>, Error> {
    Ok(client.list_deployments(tenant, Some(1), None).await?.active)
}
pub async fn latest_pending(
    client: &mut Client,
    tenant: &TenantId,
) -> Result<Option<DeploymentVersion>, Error> {
    Ok(list(client, tenant)
        .await?
        .items
        .into_iter()
        .filter(|d| d.status == mttx_domain::DeploymentStatus::Pending)
        .map(|d| d.version)
        .max())
}
pub async fn export(
    client: &mut Client,
    tenant: &TenantId,
    version: DeploymentVersion,
    directory: &Path,
) -> Result<PathBuf, Error> {
    let config = client.get_deployment_config(tenant, version).await?;
    let value = serde_json::to_value(&config)
        .map_err(|e| other(format!("could not encode config: {e}")))?;
    let mut assets: BTreeMap<Sha256, AssetFile> = BTreeMap::new();
    collect_assets(&value, &mut assets);
    fs::create_dir_all(directory)
        .map_err(|e| other(format!("could not create '{}': {e}", directory.display())))?;
    let hashes: Vec<Sha256> = assets.keys().cloned().collect();
    let downloads = if hashes.is_empty() {
        BTreeMap::new()
    } else {
        client
            .create_file_downloads(tenant, hashes)
            .await?
            .downloads
            .into_iter()
            .map(|d| (d.sha256, d.url))
            .collect::<BTreeMap<_, _>>()
    };
    let http = client.http().clone();
    let mut relative_paths: BTreeMap<Sha256, String> = BTreeMap::new();
    for (sha, file) in &assets {
        let extension = Path::new(&file.name)
            .extension()
            .and_then(|ext| ext.to_str())
            .filter(|ext| !ext.is_empty());
        let filename = match extension {
            Some(ext) => format!("{sha}.{ext}"),
            None => sha.to_string(),
        };
        let relative = format!("files/{filename}");
        let url = downloads
            .get(sha)
            .ok_or_else(|| other(format!("server did not return a download URL for {sha}")))?;
        transfer::download_file(&http, url, &directory.join(&relative), sha).await?;
        relative_paths.insert(sha.clone(), relative);
    }
    let rewritten = rewrite_asset_refs(value, &relative_paths);
    let config_path = directory.join("mattrax.json");
    let text = serde_json::to_string_pretty(&rewritten)
        .map_err(|e| other(format!("could not encode config: {e}")))?;
    fs::write(&config_path, format!("{text}\n"))
        .map_err(|e| other(format!("could not write '{}': {e}", config_path.display())))?;
    Ok(config_path)
}
fn collect_assets(value: &serde_json::Value, assets: &mut BTreeMap<Sha256, AssetFile>) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(serde_json::Value::Object(file)) = map.get("$file")
                && let Ok(asset) =
                    serde_json::from_value::<AssetFile>(serde_json::Value::Object(file.clone()))
            {
                assets.entry(asset.sha256.clone()).or_insert(asset);
            }
            for child in map.values() {
                collect_assets(child, assets);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_assets(item, assets);
            }
        }
        _ => {}
    }
}
fn rewrite_asset_refs(
    value: serde_json::Value,
    paths: &BTreeMap<Sha256, String>,
) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            if map.len() == 1
                && let Some(serde_json::Value::Object(file)) = map.get("$file")
                && let Some(sha) = file.get("sha256").and_then(serde_json::Value::as_str)
                && let Ok(sha) = Sha256::from_hex(sha)
                && let Some(relative) = paths.get(&sha)
            {
                return serde_json::json!({"$file": relative});
            }
            serde_json::Value::Object(
                map.into_iter()
                    .map(|(key, value)| (key, rewrite_asset_refs(value, paths)))
                    .collect(),
            )
        }
        serde_json::Value::Array(items) => serde_json::Value::Array(
            items
                .into_iter()
                .map(|i| rewrite_asset_refs(i, paths))
                .collect(),
        ),
        other => other,
    }
}
