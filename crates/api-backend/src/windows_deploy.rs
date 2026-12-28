//! Windows policy compilation and deployment bundles.

use std::path::Path;

use mttx_api::Issue;
use mttx_config_schema::{PolicyEntry, ResolvedConfig};
use mttx_domain::{Sha256, TenantId};
use mttx_policy::{
    Catalog, DocumentKind, Target, WindowsPolicy, compile_windows, lint, parse_policy,
};
use serde::{Deserialize, Serialize};

use crate::deployment_prepare::{invalid_issues, lint_issues, parse_issues};
use crate::state::ApiState;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StoredWindowsPolicy {
    pub source: String,
    pub policy: WindowsPolicy,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct WindowsDeploymentBundle {
    pub policies: Vec<StoredWindowsPolicy>,
}

pub struct PreparedWindows {
    pub bundle: WindowsDeploymentBundle,
    pub warnings: Vec<Issue>,
}

pub fn bundle_key(tenant: &TenantId, sha: &Sha256) -> String {
    format!("tenants/{tenant}/windows/bundles/{}.json", sha.as_hex())
}

/// Compile every Windows policy in a config and lint the validated ones.
pub fn prepare_windows_compilation(
    config: &ResolvedConfig,
    catalog: &Catalog,
    now: i64,
) -> Result<PreparedWindows, Vec<Issue>> {
    let mut issues = Vec::new();
    let mut warnings = Vec::new();
    let mut bundle = WindowsDeploymentBundle::default();

    for (index, entry) in config.policies.iter().enumerate() {
        let PolicyEntry::Windows(policy) = entry else {
            continue;
        };
        let source = policy.source.as_str();
        let at = format!("/policies/{index}/windows");
        let parsed = match parse_policy(
            DocumentKind::WindowsPolicy,
            Path::new(source),
            &policy.windows.bytes,
            now,
        ) {
            Ok(parsed) => parsed,
            Err(diagnostics) => {
                issues.extend(parse_issues(&at, source, diagnostics));
                continue;
            }
        };
        let compiled = match compile_windows(&parsed.document, catalog, source) {
            Ok(compiled) => compiled,
            Err(invalid) => {
                issues.extend(invalid_issues(&at, source, invalid));
                continue;
            }
        };
        if policy.validate {
            let target = Target::for_windows(compiled.scope);
            let lints = lint(
                DocumentKind::WindowsPolicy,
                &parsed.document,
                catalog,
                &target,
            );
            warnings.extend(lint_issues(index, source, lints));
        }
        bundle.policies.push(StoredWindowsPolicy {
            source: source.to_owned(),
            policy: compiled,
        });
    }

    if !issues.is_empty() {
        return Err(issues);
    }
    Ok(PreparedWindows { bundle, warnings })
}

/// Write the Windows bundle before the deployment that references it is created.
/// Returns the bundle's content hash, or none when the configuration has no
/// Windows policies.
pub async fn store_windows_compilation(
    state: &ApiState,
    tenant: &TenantId,
    prepared: &PreparedWindows,
) -> Result<Option<Sha256>, String> {
    if prepared.bundle.policies.is_empty() {
        return Ok(None);
    }
    let bytes = serde_json::to_vec(&prepared.bundle)
        .map_err(|error| format!("encode Windows bundle: {error}"))?;
    let sha = Sha256::from_bytes(&bytes);
    state
        .storage
        .put(&bundle_key(tenant, &sha), &bytes)
        .await
        .map_err(|error| format!("store Windows bundle: {error}"))?;
    Ok(Some(sha))
}

/// The bundle a deployment names. A deployment without Windows policies has no
/// bundle and gets an empty one; a bundle the deployment names must exist in storage.
pub async fn load_bundle(
    state: &ApiState,
    tenant: &TenantId,
    sha: Option<&Sha256>,
) -> Result<WindowsDeploymentBundle, String> {
    let Some(sha) = sha else {
        return Ok(WindowsDeploymentBundle::default());
    };
    let bytes = state
        .storage
        .get(&bundle_key(tenant, sha))
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("Windows bundle {} is missing from storage", sha.as_hex()))?;
    serde_json::from_slice(&bytes).map_err(|error| format!("invalid Windows bundle: {error}"))
}
