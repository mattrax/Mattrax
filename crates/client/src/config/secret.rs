//! High-level secret operations shared by Mattrax clients.

use mttx_api::DeploymentPath;
use mttx_domain::{DeploymentId, SecretName, TenantId};

use crate::config::deployment;
use crate::error::Error;
use crate::remote::client::Client;

/// How the active deployment uses a secret.
#[derive(Clone, Debug)]
pub struct ActiveSecretUsage {
    pub deployment: DeploymentId,
    pub referenced: bool,
}

pub async fn active_usage(
    client: &mut Client,
    tenant: &TenantId,
    name: &SecretName,
) -> Result<Option<ActiveSecretUsage>, Error> {
    let Some(deployment) = deployment::active_deployment(client, tenant).await? else {
        return Ok(None);
    };
    let detail = client
        .get_deployment(DeploymentPath {
            tenant: tenant.clone(),
            deployment: deployment.clone(),
        })
        .await?;
    Ok(Some(ActiveSecretUsage {
        deployment,
        referenced: detail
            .secrets
            .iter()
            .any(|reference| &reference.name == name),
    }))
}
