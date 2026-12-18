//! Decrypting the secret versions a deployment references.

use crate::http_util::MapToString as _;
use std::collections::HashMap;

use mttx_config_schema::Text;
use mttx_domain::{DeploymentVersion, SecretRef, TenantId};

use crate::state::ApiState;

/// Decrypt every secret version referenced by a deployment, keyed by its
/// exact `name@version` reference.
pub async fn load_secret_map(
    state: &ApiState,
    tenant: &TenantId,
    version: DeploymentVersion,
) -> Result<HashMap<SecretRef, String>, String> {
    let envelopes = state
        .depot
        .deployment_secrets(tenant, version)
        .await
        .string()?;
    let mut map = HashMap::new();
    for (reference, envelope) in envelopes {
        let value = state
            .crypto
            .decrypt(tenant, &reference.name, &envelope)
            .string()?;
        map.insert(reference, value);
    }
    Ok(map)
}

/// Resolve a configuration text value against decrypted secrets.
pub fn resolve_text(
    text: &Text,
    secrets: &HashMap<SecretRef, String>,
    label: &str,
) -> Result<String, String> {
    match text {
        Text::Plain(value) => Ok(value.clone()),
        Text::Secret { name, version } => {
            let reference = SecretRef {
                name: name.clone(),
                version: *version,
            };
            secrets
                .get(&reference)
                .cloned()
                .ok_or_else(|| format!("{label} '{reference}' is missing"))
        }
    }
}

/// Resolve an optional configuration text value.
pub fn resolve_opt(
    text: &Option<Text>,
    secrets: &HashMap<SecretRef, String>,
    label: &str,
) -> Result<Option<String>, String> {
    text.as_ref()
        .map(|text| resolve_text(text, secrets, label))
        .transpose()
}
