//! Android policy compilation during deployment creation.

use android_dm_declarations::{PolicyId, compile_policy_set};
use mttx_api::Issue;
use mttx_config_schema::{PolicyEntry, ResolvedConfig};
use mttx_domain::{Sha256, TenantId};

use crate::state::ApiState;

/// A validated, compiled deployment ready to persist.
pub struct PreparedCompilation {
    pub policies: Vec<(String, PolicyId)>,
    compilation: android_dm_declarations::CompiledPolicySet,
}

impl PreparedCompilation {
    pub fn manifest_token(&self) -> &Sha256 {
        &self.compilation.manifest.token
    }

    /// The content hash of every declaration the manifest references, each stored by `store_android_compilation`.
    pub fn declaration_hashes(&self) -> Vec<Sha256> {
        self.compilation
            .declarations
            .iter()
            .map(|declaration| declaration.token().clone())
            .collect()
    }
}

/// Validate and compile all Android policies in a configuration without
/// mutating server state. Conflicting settings refuse publication.
pub async fn prepare_android_compilation(
    state: &ApiState,
    tenant: &TenantId,
    config: &ResolvedConfig,
) -> Result<PreparedCompilation, Vec<Issue>> {
    let mut issues = Vec::new();
    let mut validated = Vec::new();

    for (index, entry) in config.policies.iter().enumerate() {
        let PolicyEntry::Android(policy) = entry else {
            continue;
        };
        let document = match policy.document.validate() {
            Ok(document) => document,
            Err(validation) => {
                issues.extend(validation.into_iter().map(|mut issue| {
                    issue.pointer = format!("/policies/{index}/document{}", issue.pointer);
                    issue
                }));
                continue;
            }
        };
        let source_key = policy.source.as_str().to_owned();
        let existing = state
            .depot
            .policy_mapping_get(tenant, &source_key)
            .await
            .map_err(|error| {
                vec![Issue::error(
                    "internal-error",
                    String::new(),
                    error.to_string(),
                )]
            })?;
        let policy_id = existing.unwrap_or_else(|| state.new_id::<PolicyId>());
        validated.push((policy_id, source_key, document));
    }

    if !issues.is_empty() {
        return Err(issues);
    }

    let compilation = compile_policy_set(&validated).map_err(|error| {
        error
            .conflicts
            .into_iter()
            .map(|conflict| {
                Issue::error(
                    "policy-conflict",
                    "/policies".to_owned(),
                    conflict.to_string(),
                )
            })
            .collect::<Vec<_>>()
    })?;

    let policies = compilation
        .policies
        .iter()
        .map(|policy| (policy.source_key.clone(), policy.policy_id.clone()))
        .collect();
    Ok(PreparedCompilation {
        policies,
        compilation,
    })
}

/// Storage key for a compiled Android declaration.
pub fn declaration_key(tenant: &TenantId, sha: &Sha256) -> String {
    format!(
        "tenants/{tenant}/android/declarations/{}.json",
        sha.as_hex()
    )
}

/// Storage key for a compiled Android manifest.
pub fn manifest_key(tenant: &TenantId, token: &Sha256) -> String {
    format!("tenants/{tenant}/android/manifests/{}.json", token.as_hex())
}

/// Write the compiled declarations and manifest to storage before the deployment
/// that references them is created. They are content-addressed, so a deployment
/// that fails afterwards leaves only unreferenced objects.
pub async fn store_android_compilation(
    state: &ApiState,
    tenant: &TenantId,
    prepared: &PreparedCompilation,
) -> Result<(), String> {
    for declaration in &prepared.compilation.declarations {
        let key = declaration_key(tenant, declaration.token());
        let bytes = serde_json::to_vec(declaration).map_err(|error| error.to_string())?;
        state
            .storage
            .put(&key, &bytes)
            .await
            .map_err(|error| error.to_string())?;
    }
    let manifest = &prepared.compilation.manifest;
    let manifest_bytes = serde_json::to_vec(manifest).map_err(|error| error.to_string())?;
    state
        .storage
        .put(&manifest_key(tenant, &manifest.token), &manifest_bytes)
        .await
        .map_err(|error| error.to_string())
}

/// The Android manifest a deployment compiled to. A deployment always has one,
/// so a missing deployment is an error.
pub async fn deployment_manifest_token(
    state: &ApiState,
    tenant: &TenantId,
    deployment: &mttx_domain::DeploymentId,
) -> Result<Option<Sha256>, String> {
    let artefacts = state
        .depot
        .deployment_artefacts(tenant, deployment)
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("deployment {deployment} is missing"))?;
    Ok(artefacts.android_manifest)
}
