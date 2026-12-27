//! Preparing a deployment's configuration, and persisting what it compiles to. Genesis and
//! ordinary deployments share these checks; `Stage` names the rules that differ.

use std::collections::BTreeMap;

use mttx_api::{Issue, Problem};
use mttx_config_schema::{PolicyEntry, ResolvedConfig};
use mttx_depot::SecretRejection;
use mttx_domain::{FileInfo, SecretRef, Sha256, TenantId};
use ruse::{Errors, StatusCode};

use crate::android_deploy::{
    PreparedCompilation, prepare_android_compilation, store_android_compilation,
};
use crate::apple_deploy::{PreparedApple, prepare_apple_compilation, store_apple_compilation};
use crate::auth::{internal, invalid_config, problem_with};
use crate::handlers_deployments::{management_host_of, split_validation};
use crate::http_util::OrInternal as _;
use crate::state::{ApiState, config_key};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    /// The first deployment of a tenant that is created with it.
    Genesis,
    /// A deployment into a tenant that exists.
    Existing,
}

/// A configuration that passed validation, with what it compiles to.
pub(crate) struct Prepared {
    pub config: ResolvedConfig,
    bytes: Vec<u8>,
    pub sha: Sha256,
    pub warnings: Vec<Issue>,
    /// Each secret reference the configuration uses, with the pointer that names it.
    pub secrets: BTreeMap<SecretRef, String>,
    pub files: Vec<FileInfo>,
    /// `None` when the configuration has no Android policies.
    pub android: Option<PreparedCompilation>,
    /// `None` for genesis, which may not use Apple policies.
    pub apple: Option<PreparedApple>,
}

/// Validates a configuration and compiles it for the given stage. Refusals are
/// returned as problems; nothing is stored.
pub(crate) async fn prepare(
    state: &ApiState,
    tenant: &TenantId,
    mut config: ResolvedConfig,
    stage: Stage,
) -> Result<Prepared, Errors<()>> {
    if config.tenant.id.is_none() && stage == Stage::Genesis {
        config.tenant.id = Some(tenant.clone());
    }
    let mut issues = Vec::new();
    if let Some(configured) = config.tenant.id.as_ref().filter(|id| *id != tenant) {
        issues.push(Issue {
            code: "tenant-mismatch".to_owned(),
            pointer: "/tenant/id".to_owned(),
            message: format!("configuration is for tenant {configured}, not {tenant}"),
        });
    }
    let (errors, warnings) = split_validation(&config, &state.server_context());
    issues.extend(errors);
    let references = config.references();
    if stage == Stage::Genesis {
        issues.extend(references.secrets.iter().map(|(reference, pointer)| Issue {
            code: "genesis-secret".to_owned(),
            pointer: pointer.clone(),
            message: format!(
                "the genesis configuration can't reference secret '{}'; deploy it after creating the tenant",
                reference.name
            ),
        }));
        issues.extend(references.files.iter().map(|(file, _)| Issue {
            code: "genesis-file".to_owned(),
            pointer: String::new(),
            message: format!(
                "the genesis configuration can't reference file {}; deploy it after creating the tenant",
                file.sha256
            ),
        }));
        if needs_apns(&config) {
            issues.push(Issue {
                code: "missing-apns".to_owned(),
                pointer: "/tenant/apple".to_owned(),
                message: "Apple policies and enrollment need an APNs certificate, which a new tenant doesn't have; deploy them after `mttx apple apns setup`".to_owned(),
            });
        }
    }
    if !issues.is_empty() {
        return Err(invalid_config(issues));
    }

    if stage == Stage::Existing && needs_apns(&config) {
        let message = match crate::apple_push::active_credentials(state, tenant).await {
            Ok(Some(_)) => None,
            Ok(None) => Some("Apple policies and enrollment need an APNs certificate; run `mttx apple apns setup`".to_owned()),
            Err(error) => Some(format!("the APNs certificate is unusable: {error}; run `mttx apple apns setup` to renew it")),
        };
        if let Some(message) = message {
            return Err(problem_with(
                Problem::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "missing-apns",
                    message.clone(),
                )
                .with_issues(vec![Issue {
                    code: "missing-apns".to_owned(),
                    pointer: "/tenant/apple".to_owned(),
                    message,
                }]),
                &[],
            ));
        }
    }

    let android = if config
        .policies
        .iter()
        .any(|entry| matches!(entry, PolicyEntry::Android(_)))
    {
        Some(
            prepare_android_compilation(state, tenant, &config)
                .await
                .map_err(invalid_config)?,
        )
    } else {
        None
    };
    let apple = match stage {
        Stage::Existing => {
            let origin = state
                .hosts()
                .management_origin_for(tenant, management_host_of(&config).as_deref());
            Some(
                prepare_apple_compilation(state, tenant, &config, &origin)
                    .await
                    .map_err(invalid_config)?,
            )
        }
        Stage::Genesis => None,
    };

    let bytes = serde_json::to_vec(&config)
        .map_err(|error| internal(format!("encode configuration: {error}")))?;
    let sha = Sha256::from_bytes(&bytes);
    Ok(Prepared {
        config,
        bytes,
        sha,
        warnings,
        secrets: references.secrets.into_iter().collect(),
        files: references
            .files
            .into_iter()
            .map(|(file, _)| FileInfo {
                sha256: file.sha256,
                size: file.size,
            })
            .collect(),
        android,
        apple,
    })
}

/// Stores the configuration and its compilations. Every write is content-addressed,
/// so a refused or abandoned deployment leaves nothing that a later one can't reuse.
/// Returns the Android manifest and Apple bundle hashes the deployment records.
pub(crate) async fn persist(
    state: &ApiState,
    tenant: &TenantId,
    prepared: &Prepared,
) -> Result<(Option<Sha256>, Option<Sha256>), Errors<()>> {
    state
        .storage
        .put(&config_key(tenant, &prepared.sha), &prepared.bytes)
        .await
        .map_err(|error| internal(format!("store configuration: {error}")))?;
    let android_manifest = match &prepared.android {
        Some(android) => {
            store_android_compilation(state, tenant, android)
                .await
                .or_internal()?;
            Some(android.manifest_token().clone())
        }
        None => None,
    };
    let apple_bundle = match &prepared.apple {
        Some(apple) => store_apple_compilation(state, tenant, apple)
            .await
            .or_internal()?,
        None => None,
    };
    Ok((android_manifest, apple_bundle))
}

/// Apple policies and enrollment need an APNs certificate.
fn needs_apns(config: &ResolvedConfig) -> bool {
    crate::apple_deploy::has_apple_policies(config)
        || config
            .tenant
            .apple
            .as_ref()
            .and_then(|apple| apple.enrollment.as_ref())
            .is_some()
}

/// The response for secret references that are not the latest live version of an existing secret.
pub(crate) fn invalid_secrets<L: ruse::ResponseSet>(
    secrets: &BTreeMap<SecretRef, String>,
    rejections: Vec<SecretRejection>,
) -> Errors<L> {
    let issues = rejections
        .into_iter()
        .map(|rejection| {
            let (reference, code, message) = match rejection {
                SecretRejection::Missing(reference) => {
                    let message = format!("secret '{}' does not exist", reference.name);
                    (reference, "missing-secret", message)
                }
                SecretRejection::Stale { reference, latest } => {
                    let message = format!(
                        "secret '{}' is referenced at version {}, but the latest live version is {latest}",
                        reference.name, reference.version
                    );
                    (reference, "stale-secret", message)
                }
            };
            Issue {
                code: code.to_owned(),
                pointer: secrets.get(&reference).cloned().unwrap_or_default(),
                message,
            }
        })
        .collect();
    problem_with(
        Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid-secrets",
            "every secret reference must name the latest live version of an existing secret",
        )
        .with_issues(issues),
        &[],
    )
}
