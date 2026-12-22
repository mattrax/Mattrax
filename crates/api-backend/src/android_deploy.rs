//! Android policy compilation during deployment creation.

use std::collections::BTreeMap;

use android_dm_declarations::{PolicyId, compile_policy_set};
use mttx_api::Issue;
use mttx_config_schema::{AndroidPolicy, PolicyEntry, ResolvedConfig};
use mttx_domain::{Sha256, TenantId};

use crate::state::ApiState;

/// A validated, compiled deployment ready to persist.
pub struct PreparedCompilation {
    policies: Vec<(String, PolicyId, String)>,
    compilation: android_dm_declarations::CompiledPolicySet,
}

impl PreparedCompilation {
    pub fn manifest_token(&self) -> &Sha256 {
        &self.compilation.manifest.token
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
    let mut mappings: BTreeMap<String, PolicyId> = BTreeMap::new();

    for (index, entry) in config.policies.iter().enumerate() {
        let PolicyEntry::Android(policy) = entry else {
            continue;
        };
        let policy_issues = validate_policy_entry(policy, index);
        if !policy_issues.is_empty() {
            issues.extend(policy_issues);
            continue;
        }
        let document = policy.document.validate().map_err(|mut validation| {
            for issue in &mut validation {
                issue.pointer = format!("/policies/{index}/document{}", issue.pointer);
            }
            validation
        });
        let document = match document {
            Ok(document) => document,
            Err(mut validation) => {
                issues.extend(validation.drain(..).map(|issue| Issue {
                    code: issue.code,
                    pointer: issue.pointer,
                    message: issue.message,
                }));
                continue;
            }
        };
        let source_key = policy.source.clone();
        if mappings.contains_key(&source_key) {
            issues.push(Issue {
                code: "duplicate-policy-source".to_owned(),
                pointer: format!("/policies/{index}/source"),
                message: format!("two policies use the same source key '{source_key}'"),
            });
            continue;
        }
        let existing = state
            .depot
            .policy_mapping_get(tenant, &source_key)
            .await
            .map_err(|error| {
                vec![Issue {
                    code: "internal-error".to_owned(),
                    pointer: String::new(),
                    message: error.to_string(),
                }]
            })?;
        let policy_id = existing
            .map(|(id, _)| id)
            .unwrap_or_else(|| state.new_id::<PolicyId>());
        mappings.insert(source_key.clone(), policy_id.clone());
        validated.push((policy_id, source_key, document));
    }

    if !issues.is_empty() {
        return Err(issues);
    }

    let compilation = compile_policy_set(&validated).map_err(|error| {
        error
            .conflicts
            .into_iter()
            .map(|conflict| Issue {
                code: "policy-conflict".to_owned(),
                pointer: "/policies".to_owned(),
                message: conflict.to_string(),
            })
            .collect::<Vec<_>>()
    })?;

    let policies = compilation
        .policies
        .iter()
        .map(|policy| {
            (
                policy.source_key.clone(),
                policy.policy_id.clone(),
                policy.revision.key(),
            )
        })
        .collect();
    Ok(PreparedCompilation {
        policies,
        compilation,
    })
}

fn validate_policy_entry(policy: &AndroidPolicy, index: usize) -> Vec<Issue> {
    if policy.source.trim().is_empty() {
        return vec![Issue {
            code: "invalid-policy".to_owned(),
            pointer: format!("/policies/{index}/source"),
            message: "policy source key must not be empty".to_owned(),
        }];
    }
    Vec::new()
}

/// Persist compiled declarations, the manifest and policy identities after the
/// deployment row exists.
pub async fn store_android_compilation(
    state: &ApiState,
    tenant: &TenantId,
    version: mttx_domain::DeploymentVersion,
    prepared: &PreparedCompilation,
) -> Result<(), String> {
    for (source_key, policy_id, revision) in &prepared.policies {
        state
            .depot
            .policy_mapping_put(tenant, source_key, policy_id, revision)
            .await
            .map_err(|error| error.to_string())?;
    }
    for declaration in &prepared.compilation.declarations {
        let token = declaration.token();
        let key = format!(
            "tenants/{tenant}/android/declarations/{}.json",
            token.as_hex()
        );
        let bytes = serde_json::to_vec(declaration).map_err(|error| error.to_string())?;
        state
            .storage
            .put(&key, &bytes)
            .await
            .map_err(|error| error.to_string())?;
        state
            .depot
            .declaration_put(tenant, declaration)
            .await
            .map_err(|error| error.to_string())?;
    }
    let manifest = &prepared.compilation.manifest;
    let manifest_key = format!(
        "tenants/{tenant}/android/manifests/{}.json",
        manifest.token.as_hex()
    );
    let manifest_bytes = serde_json::to_vec(manifest).map_err(|error| error.to_string())?;
    state
        .storage
        .put(&manifest_key, &manifest_bytes)
        .await
        .map_err(|error| error.to_string())?;
    state
        .depot
        .manifest_put(tenant, manifest)
        .await
        .map_err(|error| error.to_string())?;
    state
        .depot
        .deployment_manifest_set(tenant, version, &manifest.token)
        .await
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// Update the tenant's discovery domain from a deployment's resolved config.
pub async fn sync_tenant_domain(
    state: &ApiState,
    tenant: &TenantId,
    config: &ResolvedConfig,
) -> Result<(), String> {
    let domain = config
        .tenant
        .domain
        .as_ref()
        .and_then(|text| text.as_plain())
        .and_then(normalize_domain);
    state
        .depot
        .tenant_domain_set(tenant, domain.as_deref())
        .await
        .map_err(|error| error.to_string())
}

/// Normalise a configured domain or URL to a lowercase host name.
pub fn normalize_domain(input: &str) -> Option<String> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    let host = if let Some(rest) = input.strip_prefix("https://") {
        rest.split('/').next().unwrap_or(rest)
    } else if let Some(rest) = input.strip_prefix("http://") {
        rest.split('/').next().unwrap_or(rest)
    } else {
        input.split('/').next().unwrap_or(input)
    };
    let host = host.split(':').next().unwrap_or(host).trim_end_matches('.');
    let host = host.to_ascii_lowercase();
    if host.is_empty()
        || host.len() > 253
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return None;
    }
    Some(host)
}

/// Validate and normalise a discovery domain request parameter.
pub fn valid_discovery_domain(input: &str) -> Option<String> {
    normalize_domain(input)
}
