//! Decrypting the secret versions a deployment references.

use std::collections::BTreeMap;

use mttx_domain::{DeploymentVersion, SecretRef, TenantId};

use crate::state::ApiState;

/// Decrypt every secret version referenced by a deployment, keyed by its
/// exact `name@version` reference.
pub async fn load_secret_map(
    state: &ApiState,
    tenant: &TenantId,
    version: DeploymentVersion,
) -> Result<BTreeMap<SecretRef, String>, String> {
    let envelopes = state
        .depot
        .deployment_secrets(tenant, version)
        .await
        .map_err(|error| error.to_string())?;
    let mut map = BTreeMap::new();
    for (reference, envelope) in envelopes {
        let value = state
            .crypto
            .decrypt(tenant, &reference.name, &envelope)
            .map_err(|error| error.to_string())?;
        map.insert(reference, value);
    }
    Ok(map)
}
