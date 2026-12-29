//! Decrypting the secret versions a deployment references.

use std::collections::BTreeMap;

use mttx_domain::{DeploymentId, SecretRef, TenantId};

use mttx_depot::Depot;

use crate::util::crypto::SecretCrypto;

/// Decrypt every secret version referenced by a deployment, keyed by its
/// exact `name@version` reference.
pub async fn load_secret_map(
    depot: &Depot,
    crypto: &SecretCrypto,
    tenant: &TenantId,
    deployment: &DeploymentId,
) -> Result<BTreeMap<SecretRef, String>, String> {
    let envelopes = depot
        .deployment_secrets(tenant, deployment)
        .await
        .map_err(|error| error.to_string())?;
    let mut map = BTreeMap::new();
    for (reference, envelope) in envelopes {
        let value = crypto
            .decrypt(tenant, &reference.name, &envelope)
            .map_err(|error| error.to_string())?;
        map.insert(reference, value);
    }
    Ok(map)
}
