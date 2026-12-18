//! Android policy compilation during deployment creation.

use std::collections::BTreeMap;

use android_dm_declarations::{PolicyId, compile_policy_set};
use android_dm_policy::ManagementMode;
use android_dm_protocol::DiscoveryDocument;
use mttx_api::Issue;
use mttx_config_schema::{AndroidPolicy, PolicyEntry, ResolvedConfig};
use mttx_domain::{Sha256, TenantId};

use crate::http_util::issue;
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
                issues.extend(
                    validation
                        .drain(..)
                        .map(|item| issue(item.code, item.pointer, item.message)),
                );
                continue;
            }
        };
        let source_key = policy.source.clone();
        if mappings.contains_key(&source_key) {
            issues.push(issue(
                "duplicate-policy-source",
                format!("/policies/{index}/source"),
                format!("two policies use the same source key '{source_key}'"),
            ));
            continue;
        }
        let existing = state
            .depot
            .policy_mapping_get(tenant, &source_key)
            .await
            .map_err(|error| vec![issue("internal-error", "", error.to_string())])?;
        let policy_id = existing
            .map(|(id, _)| id)
            .unwrap_or_else(PolicyId::generate);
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
            .map(|conflict| issue("policy-conflict", "/policies", conflict.to_string()))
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
        return vec![issue(
            "invalid-policy",
            format!("/policies/{index}/source"),
            "policy source key must not be empty",
        )];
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

/// Failure while resolving a tenant discovery document.
pub enum DiscoveryError {
    InvalidDomain,
    TenantNotFound,
    Internal(String),
}

/// Build the Android discovery document for the tenant matching a domain.
pub async fn build_discovery_document(
    state: &ApiState,
    domain: &str,
) -> Result<DiscoveryDocument, DiscoveryError> {
    let Some(domain) = valid_discovery_domain(domain) else {
        return Err(DiscoveryError::InvalidDomain);
    };
    let tenant = state
        .depot
        .tenant_find_by_domain(&domain)
        .await
        .map_err(|error| DiscoveryError::Internal(error.to_string()))?
        .ok_or(DiscoveryError::TenantNotFound)?;
    let root = state
        .pki
        .ensure_root()
        .await
        .map_err(|error| DiscoveryError::Internal(error.to_string()))?;
    Ok(DiscoveryDocument {
        tenant_id: tenant.id,
        tenant_name: tenant.name,
        domain,
        server_url: state.mdm.server_url.clone(),
        renewal_url: state.mdm.renewal_url.clone(),
        root_ca_pem: root.cert_pem,
        root_ca_spki_sha256: root.spki_pin,
        supported_modes: vec![ManagementMode::DeviceOwner, ManagementMode::WorkProfile],
        enrollment_session_url: format!("{}/mdm/v1/enroll/sessions", state.mdm.server_url),
    })
}
