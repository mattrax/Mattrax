//! Preparing a deployment's configuration, and persisting what it compiles to. Genesis and
//! ordinary deployments share these checks; `Stage` names the rules that differ.
//!
//! A configuration is checked first, which needs no file contents. It is compiled only once
//! every file it references is stored, since definitions and policies read their bytes.

use mttx_depot::ObjectKind;
use std::collections::BTreeMap;

use mttx_api::{Issue, Problem};
use mttx_config_schema::{PolicyPlatform, ResolvedConfig};
use mttx_depot::SecretRejection;
use mttx_domain::{FileInfo, SecretRef, Sha256, TenantId};
use ruse::{Errors, StatusCode};

use crate::deploy::android_deploy::{
    PreparedCompilation, prepare_android_compilation, store_android_compilation,
};
use crate::deploy::apple_deploy::{
    PreparedApple, prepare_apple_compilation, store_apple_compilation,
};
use crate::deploy::apple_pki::ApplePki;
use crate::deploy::caps::Deploy;
use crate::deploy::deployment_lint::split_validation;
use crate::deploy::keys::object_key;
use crate::deploy::windows_deploy::{
    PreparedWindows, prepare_windows_compilation, store_windows_compilation,
};
use crate::http_util::OrInternal as _;
use crate::http_util::{internal, invalid_config, problem_with};
use crate::net::hosts::management_host_of;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    /// The first deployment of a tenant that is created with it.
    Genesis,
    /// A deployment into a tenant that exists.
    Existing,
}

/// A configuration that passed its own checks. Its files may not be stored yet.
pub(crate) struct Checked {
    pub config: ResolvedConfig,
    pub bytes: Vec<u8>,
    pub sha: Sha256,
    /// The configuration's own warnings.
    pub warnings: Vec<Issue>,
    /// Each secret reference the configuration uses, with the pointer that names it.
    pub secrets: BTreeMap<SecretRef, String>,
    /// Each file the configuration references, once per reference.
    pub files: Vec<FileInfo>,
}

/// What a configuration compiles to, with the warnings the compile adds.
pub(crate) struct Compilation {
    pub warnings: Vec<Issue>,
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

/// Checks a configuration without reading its files. Refusals are returned as problems; nothing is stored.
pub(crate) fn check(
    env: &Deploy<'_>,
    tenant: &TenantId,
    mut config: ResolvedConfig,
    stage: Stage,
) -> Result<Checked, Errors<()>> {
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
    let (errors, warnings) = split_validation(&config, &env.server.clone());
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

    let bytes = serde_json::to_vec(&config)
        .map_err(|error| internal(format!("encode configuration: {error}")))?;
    let sha = Sha256::from_bytes(&bytes);
    Ok(Checked {
        config,
        bytes,
        sha,
        warnings,
        secrets: references.secrets.into_iter().collect(),
        files,
    })
}

/// Compiles a checked configuration: its definitions, and its Android, Apple and Windows policies.
/// Every file the configuration references must be stored, since compiling reads them.
pub(crate) async fn compile(
    env: &Deploy<'_>,
    pki: &ApplePki,
    tenant: &TenantId,
    checked: &Checked,
    stage: Stage,
) -> Result<Compilation, Errors<()>> {
    let config = &checked.config;
    if stage == Stage::Existing && needs_apns(config) {
        let message = match crate::jobs::apple_push::active_credentials(env.depot, env.crypto, env.now(), tenant).await {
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

    let catalog = env
        .catalogs
        .catalog(env.storage, tenant, config)
        .await
        .map_err(invalid_config)?;
    let now = env.now().unix_timestamp();

    let android = if config.has_policies(PolicyPlatform::Android) {
        Some(
            prepare_android_compilation(env, tenant, config)
                .await
                .map_err(invalid_config)?,
        )
    } else {
        None
    };
    let apple = match stage {
        Stage::Existing => {
            let origin = env
                .hosts
                .management_origin_for(tenant, management_host_of(config).as_deref());
            Some(
                prepare_apple_compilation(pki, tenant, config, &origin, &catalog, now)
                    .await
                    .map_err(invalid_config)?,
            )
        }
        Stage::Genesis => None,
    };
    let windows = if config.has_policies(PolicyPlatform::Windows) {
        Some(prepare_windows_compilation(config, &catalog, now).map_err(invalid_config)?)
    } else {
        None
    };
    let mut warnings = checked.warnings.clone();
    if let Some(apple) = &apple {
        warnings.extend(apple.warnings.iter().cloned());
    }
    if let Some(windows) = &windows {
        warnings.extend(windows.warnings.iter().cloned());
    }
    Ok(Compilation {
        warnings,
        android,
        apple,
        windows,
    })
}

/// Checks and compiles a configuration whose files are all stored.
pub(crate) async fn prepare(
    env: &Deploy<'_>,
    pki: &ApplePki,
    tenant: &TenantId,
    config: ResolvedConfig,
    stage: Stage,
) -> Result<(Checked, Compilation), Errors<()>> {
    let checked = check(env, tenant, config, stage)?;
    let compilation = compile(env, pki, tenant, &checked, stage).await?;
    Ok((checked, compilation))
}

/// Stores a checked configuration. Content-addressed, so a refused or abandoned deployment leaves
/// nothing that a later one can't reuse.
pub(crate) async fn store_config(
    env: &Deploy<'_>,
    tenant: &TenantId,
    checked: &Checked,
) -> Result<(), Errors<()>> {
    env.storage
        .put(
            &object_key(tenant, ObjectKind::Config, &checked.sha),
            &checked.bytes,
        )
        .await
        .map_err(|error| internal(format!("store configuration: {error}")))
}

/// Stores a compilation's bundles and returns their hashes, which a deployment records.
pub(crate) async fn store_bundles(
    env: &Deploy<'_>,
    tenant: &TenantId,
    compilation: &Compilation,
) -> Result<Bundles, Errors<()>> {
    let android_manifest = match &compilation.android {
        Some(android) => {
            store_android_compilation(env, tenant, android)
                .await
                .or_internal()?;
            Some(android.manifest_token().clone())
        }
        None => None,
    };
    let apple_bundle = match &compilation.apple {
        Some(apple) => store_apple_compilation(env, tenant, apple)
            .await
            .or_internal()?,
        None => None,
    };
    let windows_bundle = match &compilation.windows {
        Some(windows) => store_windows_compilation(env, tenant, windows)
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

/// Stores the configuration and its compilations, and returns the bundle hashes a deployment records.
pub(crate) async fn persist(
    env: &Deploy<'_>,
    tenant: &TenantId,
    checked: &Checked,
    compilation: &Compilation,
) -> Result<Bundles, Errors<()>> {
    store_config(env, tenant, checked).await?;
    store_bundles(env, tenant, compilation).await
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
