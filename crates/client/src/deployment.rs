//! High-level deployment operations shared by Mattrax clients.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mttx_api::{DeploymentList, ListState};
use mttx_config::Diagnostics;
use mttx_config::{AssetFile, Resolved};
use mttx_domain::{Deployment, DeploymentVersion, Issue, Sha256, TenantId};

use crate::client::Client;
use crate::error::Error;
use crate::files::Mode;
use crate::transfer;

/// Check every secret referenced by the configuration against the server.
pub async fn check_secrets(
    client: &mut Client,
    tenant: &TenantId,
    resolved: &Resolved,
) -> Result<Diagnostics, Error> {
    let known = client.list_secrets(tenant, ListState::Active).await?.items;
    Ok(resolved.check_secrets(&known))
}

/// Validate secrets, upload missing assets and stage a new deployment.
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

/// List every deployment for a tenant, following pagination.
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
        .filter(|deployment| deployment.state == mttx_domain::DeploymentState::Pending)
        .map(|deployment| deployment.version)
        .max())
}

/// Download a deployment's configuration and assets to a directory.
///
/// Asset references are rewritten to point at the downloaded files and the
/// configuration is written to `mattrax.json`. Returns the config path.
pub async fn export(
    client: &mut Client,
    tenant: &TenantId,
    version: DeploymentVersion,
    directory: &Path,
) -> Result<PathBuf, Error> {
    let config = client.get_deployment_config(tenant, version).await?;
    let value = serde_json::to_value(&config)
        .map_err(|error| Error::Other(format!("could not encode config: {error}")))?;
    let mut assets: BTreeMap<Sha256, AssetFile> = BTreeMap::new();
    collect_assets(&value, &mut assets);

    let hashes: Vec<Sha256> = assets.keys().cloned().collect();
    let downloads = if hashes.is_empty() {
        BTreeMap::new()
    } else {
        let response = client.create_file_downloads(tenant, hashes).await?;
        response
            .downloads
            .into_iter()
            .map(|download| (download.sha256, download.url))
            .collect::<BTreeMap<_, _>>()
    };

    let context = client.context().clone();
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
        let destination = directory.join(&relative);
        let url = downloads.get(sha).ok_or_else(|| {
            Error::Other(format!("server did not return a download URL for {sha}"))
        })?;
        transfer::download_file(&context, url, &destination, sha).await?;
        relative_paths.insert(sha.clone(), relative);
    }

    let rewritten = rewrite_asset_refs(value, &relative_paths);
    let config_path = directory.join("mattrax.json");
    let text = serde_json::to_string_pretty(&rewritten)
        .map_err(|error| Error::Other(format!("could not encode config: {error}")))?;
    context
        .files
        .write(&config_path, format!("{text}\n").as_bytes(), Mode::Shared)
        .map_err(|error| {
            Error::Other(format!(
                "could not write '{}': {error}",
                config_path.display()
            ))
        })?;
    Ok(config_path)
}

fn collect_assets(value: &serde_json::Value, assets: &mut BTreeMap<Sha256, AssetFile>) {
    match value {
        serde_json::Value::Object(map) => {
            if let Some(serde_json::Value::Object(file)) = map.get("$file")
                && let Ok(asset) =
                    serde_json::from_value::<AssetFile>(serde_json::Value::Object(file.clone()))
                && !assets.contains_key(&asset.sha256)
            {
                assets.insert(asset.sha256.clone(), asset);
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
                let mut rewritten = serde_json::Map::new();
                rewritten.insert(
                    "$file".to_owned(),
                    serde_json::Value::String(relative.clone()),
                );
                return serde_json::Value::Object(rewritten);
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
                .map(|item| rewrite_asset_refs(item, paths))
                .collect(),
        ),
        other => other,
    }
}

/// Why approving a deployment was refused. The failures a caller can act on
/// have their own variants. Anything else is `Failed`, including codes that a
/// newer server may send.
#[derive(Debug)]
pub enum ApproveDeploymentError {
    /// The deployment has warnings. Approving it needs `force`, which acknowledges them.
    UnacknowledgedWarnings(Vec<Issue>),
    /// The new configuration would lock the approver out. `force` can't override this.
    ApproverLockedOut(String),
    /// The tenant's domain has no `_mattrax.<domain>` TXT record naming the tenant.
    DomainUnverified(String),
    /// Another tenant already claims the domain.
    DomainTaken(String),
    /// Any other failure.
    Failed(Error),
}

impl ApproveDeploymentError {
    pub fn from_api(error: mttx_api::ApproveDeploymentError, fallback: Error) -> Self {
        match error {
            mttx_api::ApproveDeploymentError::UnacknowledgedWarnings { issues, .. } => {
                Self::UnacknowledgedWarnings(issues)
            }
            mttx_api::ApproveDeploymentError::ApproverLockedOut { detail } => {
                Self::ApproverLockedOut(detail)
            }
            mttx_api::ApproveDeploymentError::DomainUnverified { detail } => {
                Self::DomainUnverified(detail)
            }
            mttx_api::ApproveDeploymentError::DomainTaken { detail } => Self::DomainTaken(detail),
            _ => Self::Failed(fallback),
        }
    }

    pub fn from_error(error: Error) -> Self {
        let Error::Api(api) = &error else {
            return Self::Failed(error);
        };
        let problem = api.problem.clone();
        match problem.code.as_str() {
            "unacknowledged-warnings" => {
                Self::UnacknowledgedWarnings(problem.issues.unwrap_or_default())
            }
            "approver-locked-out" => Self::ApproverLockedOut(problem.detail),
            "domain-unverified" => Self::DomainUnverified(problem.detail),
            "domain-taken" => Self::DomainTaken(problem.detail),
            _ => Self::Failed(error),
        }
    }
}

impl std::fmt::Display for ApproveDeploymentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnacknowledgedWarnings(_) => f.write_str(
                "the deployment has warnings; approve it with --force to acknowledge them",
            ),
            Self::ApproverLockedOut(detail)
            | Self::DomainUnverified(detail)
            | Self::DomainTaken(detail) => f.write_str(detail),
            Self::Failed(error) => write!(f, "{error}"),
        }
    }
}
