//! High-level secret operations shared by Mattrax clients.

use mttx_config::ResolvedConfig;
use mttx_domain::{Deployment, DeploymentVersion, SecretName, TenantId};

use crate::client::Client;
use crate::deployment;
use crate::error::Error;

/// Whether a resolved configuration references a secret.
pub fn references_secret(config: &ResolvedConfig, name: &SecretName) -> bool {
    fn walk(value: &serde_json::Value, name: &SecretName) -> bool {
        match value {
            serde_json::Value::Object(map) => {
                if let Some(serde_json::Value::String(found)) = map.get("$secret") {
                    return found == name.as_str();
                }
                map.values().any(|child| walk(child, name))
            }
            serde_json::Value::Array(items) => items.iter().any(|item| walk(item, name)),
            _ => false,
        }
    }
    serde_json::to_value(config)
        .map(|value| walk(&value, name))
        .unwrap_or(false)
}

/// How the active deployment uses a secret.
#[derive(Clone, Copy, Debug)]
pub struct ActiveSecretUsage {
    pub version: DeploymentVersion,
    pub referenced: bool,
}

/// Describe the active deployment and whether it references a secret.
pub async fn active_usage(
    client: &mut Client,
    tenant: &TenantId,
    name: &SecretName,
) -> Result<Option<ActiveSecretUsage>, Error> {
    let Some(version) = deployment::active_deployment(client, tenant).await? else {
        return Ok(None);
    };
    let referenced = match client.get_deployment_config(tenant, version).await {
        Ok(config) => references_secret(&config, name),
        Err(_) => false,
    };
    Ok(Some(ActiveSecretUsage {
        version,
        referenced,
    }))
}

/// Stage a new deployment carrying an updated secret.
pub async fn redeploy_for_secret(
    client: &mut Client,
    tenant: &TenantId,
    version: DeploymentVersion,
    name: &SecretName,
) -> Result<Deployment, Error> {
    client
        .redeploy_deployment(tenant, version, Some(format!("Update secret {name}")))
        .await
}
