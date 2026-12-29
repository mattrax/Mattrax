//! High-level deployment operations shared by Mattrax clients.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mttx_api::{
    CommitDeploymentError, CreateDeploymentDownloadsRequest, CreateDeploymentRequest,
    DeploymentList, DeploymentPath, ListDeploymentsQuery, ListSecretsQuery, ListState, TenantPath,
};
use mttx_config::Diagnostics;
use mttx_config::{AssetFile, Resolved};
use mttx_domain::{Deployment, DeploymentId, Sha256, TenantId};

use crate::error::{CallError, Error};
use crate::host::files::Mode;
use crate::remote::client::Client;
use crate::remote::transfer;

/// Check every secret referenced by the configuration against the server.
pub async fn check_secrets(
    client: &mut Client,
    tenant: &TenantId,
    resolved: &Resolved,
) -> Result<Diagnostics, Error> {
    let known = client
        .list_secrets(
            TenantPath {
                tenant: tenant.clone(),
            },
            ListSecretsQuery {
                state: Some(ListState::Active),
            },
        )
        .await?
        .items;
    Ok(resolved.check_secrets(&known))
}

/// How many commits `create` makes at most. A commit that reports missing files refreshes the
/// draft's uploads and uploads again, because a purge can delete a file just after it's uploaded.
const COMMIT_ROUNDS: usize = 3;

/// Validate secrets, create a draft, upload the files the server lacks and commit it as a
/// pending deployment. A commit that reports missing files refreshes the draft's uploads and
/// commits again, up to `COMMIT_ROUNDS` commits in all.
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

    let context = client.context().clone();
    let paths = transfer::asset_paths(&resolved.asset_paths);
    let draft = client
        .create_deployment(
            TenantPath {
                tenant: tenant.clone(),
            },
            CreateDeploymentRequest {
                config: resolved.config.clone(),
                message,
            },
        )
        .await?;
    let path = DeploymentPath {
        tenant: tenant.clone(),
        deployment: draft.id.clone(),
    };
    transfer::upload_targets(&context, &paths, draft.uploads, jobs).await?;

    let mut round = 1;
    loop {
        match client.commit_deployment(path.clone()).await {
            Err(CallError::Api(failure))
                if matches!(failure.error, CommitDeploymentError::MissingFiles { .. })
                    && round < COMMIT_ROUNDS =>
            {
                let refreshed = client.refresh_deployment_uploads(path.clone()).await?;
                transfer::upload_targets(&context, &paths, refreshed.uploads, jobs).await?;
                round += 1;
            }
            other => return other.map_err(Error::from),
        }
    }
}

/// List every deployment for a tenant, following pagination.
pub async fn list(client: &mut Client, tenant: &TenantId) -> Result<DeploymentList, Error> {
    let path = TenantPath {
        tenant: tenant.clone(),
    };
    let first = client
        .list_deployments(
            path.clone(),
            ListDeploymentsQuery {
                limit: Some(100),
                cursor: None,
            },
        )
        .await?;
    let mut items = first.items;
    let mut cursor = first.next_cursor;
    while let Some(next) = cursor {
        let page = client
            .list_deployments(
                path.clone(),
                ListDeploymentsQuery {
                    limit: Some(100),
                    cursor: Some(next),
                },
            )
            .await?;
        items.extend(page.items);
        cursor = page.next_cursor;
    }
    Ok(DeploymentList {
        items,
        next_cursor: None,
    })
}

pub async fn active_deployment(
    client: &mut Client,
    tenant: &TenantId,
) -> Result<Option<DeploymentId>, Error> {
    let path = TenantPath {
        tenant: tenant.clone(),
    };
    Ok(client.get_tenant(path).await?.tenant.active_deployment)
}

pub async fn latest_pending(
    client: &mut Client,
    tenant: &TenantId,
) -> Result<Option<DeploymentId>, Error> {
    Ok(list(client, tenant)
        .await?
        .items
        .into_iter()
        .filter(|deployment| deployment.state == mttx_domain::DeploymentState::Pending)
        .map(|deployment| deployment.id)
        .max())
}

/// Download a deployment's configuration and assets to a directory, `jobs`
/// assets at a time.
///
/// Asset references are rewritten to point at the downloaded files and the
/// configuration is written to `mattrax.json`. Returns the config path.
pub async fn export(
    client: &mut Client,
    tenant: &TenantId,
    deployment: DeploymentId,
    directory: &Path,
    jobs: usize,
) -> Result<PathBuf, Error> {
    let config = client
        .get_deployment_config(DeploymentPath {
            tenant: tenant.clone(),
            deployment: deployment.clone(),
        })
        .await?;
    let value = config
        .to_source_value()
        .map_err(|error| Error::Other(format!("could not encode config: {error}")))?;
    let assets: BTreeMap<Sha256, AssetFile> = config
        .references()
        .files
        .into_iter()
        .filter(|(_, pointer)| !pointer.starts_with("/definitions/"))
        .map(|(file, _)| (file.sha256.clone(), file))
        .collect();

    let hashes: Vec<Sha256> = assets.keys().cloned().collect();
    let downloads = if hashes.is_empty() {
        BTreeMap::new()
    } else {
        let response = client
            .create_deployment_downloads(
                DeploymentPath {
                    tenant: tenant.clone(),
                    deployment: deployment.clone(),
                },
                CreateDeploymentDownloadsRequest { sha256: hashes },
            )
            .await?;
        response
            .downloads
            .into_iter()
            .map(|download| (download.sha256, download.url))
            .collect::<BTreeMap<_, _>>()
    };

    let context = client.context().clone();
    let mut relative_paths: BTreeMap<Sha256, String> = BTreeMap::new();
    let mut transfers = Vec::with_capacity(assets.len());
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
        let url = downloads.get(sha).ok_or_else(|| {
            Error::Other(format!("server did not return a download URL for {sha}"))
        })?;
        transfers.push(transfer::FileDownload {
            url: url.clone(),
            destination: directory.join(&relative),
            sha256: sha.clone(),
        });
        relative_paths.insert(sha.clone(), relative);
    }
    transfer::download_files(&context, jobs, transfers).await?;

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
