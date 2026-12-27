//! High-level secret operations shared by Mattrax clients.

use mttx_api::DeploymentPath;
use mttx_domain::{DeploymentVersion, SecretName, TenantId};

use crate::client::Client;
use crate::deployment;
use crate::error::Error;

/// How the active deployment uses a secret.
#[derive(Clone, Copy, Debug)]
pub struct ActiveSecretUsage {
    pub version: DeploymentVersion,
    pub referenced: bool,
}

pub async fn active_usage(
    client: &mut Client,
    tenant: &TenantId,
    name: &SecretName,
) -> Result<Option<ActiveSecretUsage>, Error> {
    let Some(version) = deployment::active_deployment(client, tenant).await? else {
        return Ok(None);
    };
    let detail = client
        .get_deployment(DeploymentPath {
            tenant: tenant.clone(),
            version,
        })
        .await?;
    Ok(Some(ActiveSecretUsage {
        version,
        referenced: detail
            .secrets
            .iter()
            .any(|reference| &reference.name == name),
    }))
}
