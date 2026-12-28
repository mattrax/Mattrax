//! Preparing a deployment's configuration, and persisting what it compiles to. Genesis and
//! ordinary deployments share these checks; `Stage` names the rules that differ.

use std::collections::BTreeMap;

use mttx_api::{Issue, Problem};
use mttx_config_schema::{PolicyPlatform, ResolvedConfig};
use mttx_definitions::Source;
use mttx_depot::SecretRejection;
use mttx_domain::{FileInfo, SecretRef, Sha256, TenantId};
use mttx_policy::{Catalog, Invalid, Lint};
use mttx_source::Diagnostic;
use ruse::{Errors, StatusCode};

use crate::android_deploy::{
    PreparedCompilation, prepare_android_compilation, store_android_compilation,
};
use crate::apple_deploy::{PreparedApple, prepare_apple_compilation, store_apple_compilation};
use crate::auth::{internal, invalid_config, problem_with};
use crate::handlers_deployments::{management_host_of, split_validation};
use crate::handlers_files::{finalize_uploads, missing_in_storage};
use crate::http_util::OrInternal as _;
use crate::state::{ApiState, config_key, file_key};
use crate::windows_deploy::{
    PreparedWindows, prepare_windows_compilation, store_windows_compilation,
};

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
    /// `None` when the configuration has no Android policies.
    pub android: Option<PreparedCompilation>,
    /// `None` for genesis, which may not use Apple policies.
    pub apple: Option<PreparedApple>,
    /// `None` when the configuration has no Windows policies.
    pub windows: Option<PreparedWindows>,
}

/// The content-addressed bundles a deployment records.
#[derive(Default)]
pub(crate) struct Bundles {
    pub android_manifest: Option<Sha256>,
    pub apple_bundle: Option<Sha256>,
    pub windows_bundle: Option<Sha256>,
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
        issues.push(Issue::error(
            "tenant-mismatch",
            "/tenant/id".to_owned(),
            format!("configuration is for tenant {configured}, not {tenant}"),
        ));
    }
    let (errors, mut warnings) = split_validation(&config, &state.server_context());
    issues.extend(errors);
    let references = config.references();
    let files: Vec<FileInfo> = references
        .files
        .iter()
        .map(|(file, _)| FileInfo {
            sha256: file.sha256.clone(),
            size: file.size,
        })
        .collect();
    if stage == Stage::Genesis {
        issues.extend(references.secrets.iter().map(|(reference, pointer)| Issue::error("genesis-secret", pointer.clone(), format!(
                "the genesis configuration can't reference secret '{}'; deploy it after creating the tenant",
                reference.name
            ))));
        issues.extend(references.files.iter().map(|(file, _)| Issue::error("genesis-file", String::new(), format!(
                "the genesis configuration can't reference file {}; deploy it after creating the tenant",
                file.sha256
            ))));
        if needs_apns(&config) {
            issues.push(Issue::error("missing-apns", "/tenant/apple".to_owned(), "Apple policies and enrollment need an APNs certificate, which a new tenant doesn't have; deploy them after `mttx apple apns setup`".to_owned()));
        }
    }
    if !issues.is_empty() {
        return Err(invalid_config(issues));
    }

    finalize_uploads(state, tenant, &files).await?;
    let unresolved = missing_in_storage(state, tenant, &files)
        .await
        .map_err(internal)?;
    if !unresolved.is_empty() {
        let issues = unresolved
            .iter()
            .map(|file| {
                Issue::error(
                    "missing-file",
                    String::new(),
                    format!(
                        "file {} ({} bytes) has not been uploaded",
                        file.sha256, file.size
                    ),
                )
            })
            .collect();
        let list = unresolved
            .iter()
            .map(|file| file.sha256.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(problem_with(
            Problem::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "missing-files",
                format!("the configuration references missing files: {list}"),
            )
            .with_issues(issues),
            &[],
        ));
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
                .with_issues(vec![Issue::error(
                    "missing-apns",
                    "/tenant/apple".to_owned(),
                    message,
                )]),
                &[],
            ));
        }
    }

    let catalog = load_catalog(state, tenant, &config)
        .await
        .map_err(invalid_config)?;
    let now = state.now().unix_timestamp();

    let android = if config.has_policies(PolicyPlatform::Android) {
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
                prepare_apple_compilation(state, tenant, &config, &origin, &catalog, now)
                    .await
                    .map_err(invalid_config)?,
            )
        }
        Stage::Genesis => None,
    };
    let windows = if config.has_policies(PolicyPlatform::Windows) {
        Some(prepare_windows_compilation(&config, &catalog, now).map_err(invalid_config)?)
    } else {
        None
    };
    if let Some(apple) = &apple {
        warnings.extend(apple.warnings.iter().cloned());
    }
    if let Some(windows) = &windows {
        warnings.extend(windows.warnings.iter().cloned());
    }

    let bytes = serde_json::to_vec(&config)
        .map_err(|error| internal(format!("encode configuration: {error}")))?;
    let sha = Sha256::from_bytes(&bytes);
    Ok(Prepared {
        config,
        bytes,
        sha,
        warnings,
        secrets: references.secrets.into_iter().collect(),
        android,
        apple,
        windows,
    })
}

/// Loads the definition sources a configuration uses, in the order it lists them. A bundle
/// that is missing or doesn't load refuses the configuration.
async fn load_catalog(
    state: &ApiState,
    tenant: &TenantId,
    config: &ResolvedConfig,
) -> Result<Catalog, Vec<Issue>> {
    let mut sources: Vec<Source> = Vec::with_capacity(config.definitions.len());
    for (index, definition) in config.definitions.iter().enumerate() {
        let pointer = format!("/definitions/{index}/bundle");
        let file = &definition.bundle.file;
        let bytes = state
            .storage
            .get(&file_key(tenant, &file.sha256))
            .await
            .map_err(|error| {
                vec![Issue::error(
                    "internal-error",
                    pointer.clone(),
                    format!("read definitions {}: {error}", file.sha256),
                )]
            })?
            .ok_or_else(|| {
                vec![Issue::error(
                    "missing-file",
                    pointer.clone(),
                    format!("definitions bundle {} is missing from storage", file.sha256),
                )]
            })?;
        let source = mttx_definitions::load_bundle(&bytes)
            .map_err(|message| vec![Issue::error("definition-bundle-invalid", pointer, message)])?;
        sources.push(source);
    }
    Ok(Catalog::new(sources))
}

/// The validity errors a policy's parse diagnostics become, at `pointer`.
pub(crate) fn parse_issues(
    pointer: &str,
    source: &str,
    diagnostics: Vec<Diagnostic>,
) -> Vec<Issue> {
    diagnostics
        .into_iter()
        .map(|diagnostic| {
            Issue::error(
                "policy-parse",
                pointer,
                format!("{source}: {}", diagnostic.issue.message),
            )
        })
        .collect()
}

/// The validity errors a policy that doesn't compile becomes, at `pointer`.
pub(crate) fn invalid_issues(pointer: &str, source: &str, invalids: Vec<Invalid>) -> Vec<Issue> {
    invalids
        .into_iter()
        .map(|invalid| {
            Issue::error(
                "policy-schema",
                format!("{pointer}{}", invalid.pointer),
                format!("{source}: {}", invalid.message),
            )
        })
        .collect()
}

/// The warnings a policy's lints become, for the policy at `index`.
pub(crate) fn lint_issues(index: usize, source: &str, lints: Vec<Lint>) -> Vec<Issue> {
    lints
        .into_iter()
        .map(|lint| {
            let detail = if lint.pointer.is_empty() {
                lint.message
            } else {
                format!("{}: {}", lint.pointer, lint.message)
            };
            Issue::warning(
                lint.code,
                format!("/policies/{index}"),
                format!("{source}: {detail}"),
            )
        })
        .collect()
}

/// Stores the configuration and its compilations. Every write is content-addressed,
/// so a refused or abandoned deployment leaves nothing that a later one can't reuse.
/// Returns the bundle hashes the deployment records.
pub(crate) async fn persist(
    state: &ApiState,
    tenant: &TenantId,
    prepared: &Prepared,
) -> Result<Bundles, Errors<()>> {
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
    let windows_bundle = match &prepared.windows {
        Some(windows) => store_windows_compilation(state, tenant, windows)
            .await
            .or_internal()?,
        None => None,
    };
    Ok(Bundles {
        android_manifest,
        apple_bundle,
        windows_bundle,
    })
}

/// Apple policies and enrollment need an APNs certificate.
fn needs_apns(config: &ResolvedConfig) -> bool {
    config.has_policies(PolicyPlatform::Apple)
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
            Issue::error(code, secrets.get(&reference).cloned().unwrap_or_default(), message)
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
