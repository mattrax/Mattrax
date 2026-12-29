use std::sync::Arc;

use mttx_api::{
    APPROVE_DEPLOYMENT, ApproveDeploymentRequest, COMMIT_DEPLOYMENT, CREATE_DEPLOYMENT,
    CREATE_DEPLOYMENT_DOWNLOADS, CreateDeploymentDownloadsRequest,
    CreateDeploymentDownloadsResponse, CreateDeploymentRequest, DeploymentConfigBody,
    DeploymentList, DeploymentPath, DeploymentUploads, Deployments, DeploymentsApprove,
    DeploymentsRead, DeploymentsWrite, DnsRecordType, GET_DEPLOYMENT, GET_DEPLOYMENT_CONFIG, Grant,
    Issue, LIST_DEPLOYMENTS, ListDeploymentsQuery, REFRESH_DEPLOYMENT_UPLOADS,
};
use mttx_config_schema::ResolvedConfig;
use mttx_depot::{
    ActivationPlan, Compiled, DeploymentApprove, DraftCommit, DraftCreate, DraftFile, DraftRecord,
    NewDraft, ObjectKind, Page,
};
use mttx_domain::{DeploymentDetail, DeploymentId, FileInfo, Permission, Sha256, TenantId};
use ruse::one_of::Two;
use ruse::{Errors, Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;
use serde_json::Value;

use crate::auth::{TenantLayer, caller_of};
use crate::deployment_prepare::{
    Bundles, Compilation, Stage, check, compile, invalid_secrets, persist, store_bundles,
    store_config,
};
use crate::handlers_files::{
    download_url, finalize_uploads, missing_files, missing_hashes, missing_in_storage,
    plan_uploads, unique_files, upload_targets,
};
use crate::http_util::OrInternal as _;
use crate::http_util::{internal, problem, tenant_not_found};
use crate::keys::config_key;
use crate::state::{ApiState, object_key};
use mttx_authz::Granted;

pub fn deployments(state: Arc<ApiState>) -> Group<Deployments> {
    Group::<Deployments>::new()
        .annotate(OpenAPI::Description(
            "Create, upload, commit, list and approve deployments: immutable snapshots of a tenant's configuration, files and secrets. A deployment is created as a draft, its files are uploaded, and it is committed. Approving one activates it.",
        ))
        .with(create_deployment(Arc::clone(&state)))
        .with(refresh_deployment_uploads(Arc::clone(&state)))
        .with(commit_deployment(Arc::clone(&state)))
        .with(create_deployment_downloads(Arc::clone(&state)))
        .with(list_deployments(Arc::clone(&state)))
        .with(get_deployment(Arc::clone(&state)))
        .with(get_deployment_config(Arc::clone(&state)))
        .with(approve_deployment(state))
}

/// Splits the configuration's validation results into errors, which refuse
/// the deployment, and warnings, which the deployment records for approval.
pub(crate) fn split_validation(
    config: &ResolvedConfig,
    server: &mttx_config_schema::ServerContext,
) -> (Vec<Issue>, Vec<Issue>) {
    config
        .validate(server)
        .map_or_else(
            |issues| issues,
            mttx_config_schema::Validated::into_warnings,
        )
        .into_iter()
        .partition(Issue::is_error)
}

/// The configuration's plain `tenant.management_host`, normalised.
pub(crate) fn management_host_of(config: &ResolvedConfig) -> Option<String> {
    config
        .tenant
        .management_host
        .as_ref()
        .and_then(|text| text.as_plain())
        .and_then(mttx_config_schema::normalise_hostname)
}

fn create_deployment(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantLayer::<DeploymentsWrite>::new(&state);
    CREATE_DEPLOYMENT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<DeploymentsWrite> = req.provided.get();
            let tenant = grant.tenant().clone();
            let CreateDeploymentRequest { config, message } = req.payload;

            let checked = check(&state, &tenant, config, Stage::Existing)?;
            let files = unique_files(&checked.files);
            let missing = files_to_upload(&state, grant, &files).await?;
            let planned = plan_uploads(&state, &missing)?;
            let compiled = if missing.is_empty() {
                let compilation = compile(&state, &tenant, &checked, Stage::Existing).await?;
                let bundles = persist(&state, &tenant, &checked, &compilation).await?;
                Some(compiled_of(bundles, &compilation))
            } else {
                store_config(&state, &tenant, &checked).await?;
                None
            };

            let id: DeploymentId = state.new_id();
            let draft_files = files
                .iter()
                .map(|file| DraftFile {
                    sha256: file.sha256.clone(),
                    uploaded: missing.contains(file),
                })
                .collect();
            let result = state
                .depot
                .deployment_draft_create(
                    grant,
                    NewDraft {
                        id: id.clone(),
                        config: checked.sha.clone(),
                        message,
                        secrets: checked.secrets.keys().cloned().collect(),
                        files: draft_files,
                        compiled,
                    },
                )
                .await
                .or_internal()?;
            match result {
                DraftCreate::Created => {}
                DraftCreate::TenantNotFound => return Err(tenant_not_found()),
                DraftCreate::Rejected(rejections) => {
                    return Err(invalid_secrets(&checked.secrets, rejections));
                }
            }

            let uploads = upload_targets(&state, &tenant, planned).await?;
            Ok(Responses::new(DeploymentUploads {
                id,
                existing: existing(&files, &missing),
                uploads,
            }))
        }
    })
}

fn refresh_deployment_uploads(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantLayer::<DeploymentsWrite>::new(&state);
    REFRESH_DEPLOYMENT_UPLOADS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<DeploymentsWrite> = req.provided.get();
            let DeploymentPath { tenant, deployment } = &req.path;
            let draft = live_draft(&state, grant, deployment).await?;
            let files = stored_files(&state, tenant, &draft.config).await?;
            let missing = files_to_upload(&state, grant, &files).await?;
            let planned = plan_uploads(&state, &missing)?;
            let hashes: Vec<Sha256> = missing.iter().map(|file| file.sha256.clone()).collect();
            state
                .depot
                .deployment_draft_mark_uploaded(grant, deployment, &hashes)
                .await
                .or_internal()?;
            let uploads = upload_targets(&state, tenant, planned).await?;
            Ok(Responses::new(DeploymentUploads {
                id: deployment.clone(),
                existing: existing(&files, &missing),
                uploads,
            }))
        }
    })
}

fn commit_deployment(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantLayer::<DeploymentsWrite>::new(&state);
    COMMIT_DEPLOYMENT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<DeploymentsWrite> = req.provided.get();
            let DeploymentPath { tenant, deployment } = &req.path;
            let Some(draft) = state
                .depot
                .deployment_draft(grant, deployment)
                .await
                .or_internal()?
            else {
                let committed = state
                    .depot
                    .deployment_is_committed(grant, deployment)
                    .await
                    .or_internal()?;
                return Err(if committed {
                    already_committed()
                } else {
                    deployment_not_found()
                });
            };

            let files = stored_files(&state, tenant, &draft.config).await?;
            finalize_uploads(&state, tenant, &files).await?;
            let missing = missing_in_storage(&state, tenant, &files)
                .await
                .map_err(internal)?;
            if !missing.is_empty() {
                return Err(missing_files(&missing));
            }
            if !draft.compiled {
                let config = stored_config(&state, tenant, &draft.config).await?;
                let checked = check(&state, tenant, config, Stage::Existing)?;
                let compilation = compile(&state, tenant, &checked, Stage::Existing).await?;
                let bundles = store_bundles(&state, tenant, &compilation).await?;
                let recorded = state
                    .depot
                    .deployment_draft_compile(grant, deployment, compiled_of(bundles, &compilation))
                    .await
                    .or_internal()?;
                if !recorded {
                    return Err(deployment_not_found());
                }
            }

            let objects = state
                .depot
                .deployment_objects(grant, deployment)
                .await
                .or_internal()?;
            let pending = state
                .depot
                .deployment_object_deletions_among(grant, &objects)
                .await
                .or_internal()?;
            if !pending.is_empty() {
                return Err(pending_error(&pending, &files));
            }
            for (kind, sha256) in objects {
                if kind != ObjectKind::File
                    && state
                        .storage
                        .head(&object_key(tenant, kind, &sha256))
                        .await
                        .or_internal()?
                        .is_none()
                {
                    return Err(draft_incomplete());
                }
            }

            match state
                .depot
                .deployment_commit(grant, deployment)
                .await
                .or_internal()?
            {
                DraftCommit::Committed(deployment) => Ok(Responses::new(deployment)),
                DraftCommit::NotFound => Err(deployment_not_found()),
                DraftCommit::AlreadyCommitted => Err(already_committed()),
                DraftCommit::NotCompiled => Err(internal(
                    "the draft was committed before its configuration compiled",
                )),
                DraftCommit::PendingDeletion(pending) => Err(pending_error(&pending, &files)),
            }
        }
    })
}

fn create_deployment_downloads(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantLayer::<DeploymentsRead>::new(&state);
    CREATE_DEPLOYMENT_DOWNLOADS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<DeploymentsRead> = req.provided.get();
            let DeploymentPath { tenant, deployment } = &req.path;
            let request: CreateDeploymentDownloadsRequest = req.payload;
            let referenced = state
                .depot
                .deployment_files(grant, deployment)
                .await
                .or_internal()?
                .ok_or_else(deployment_not_found)?;
            if let Some(unknown) = request
                .sha256
                .iter()
                .find(|sha256| !referenced.contains(sha256))
            {
                return Err(problem(
                    StatusCode::NOT_FOUND,
                    "file-not-found",
                    format!("file {unknown} is not referenced by this deployment"),
                ));
            }
            let missing = missing_hashes(&state, tenant, &request.sha256)
                .await
                .map_err(internal)?;
            if let Some(first) = missing.first() {
                return Err(problem(
                    StatusCode::NOT_FOUND,
                    "file-not-found",
                    format!("file {first} is not stored"),
                ));
            }
            let mut downloads = Vec::new();
            for sha256 in &request.sha256 {
                downloads.push(
                    download_url(&state, tenant, sha256)
                        .await
                        .map_err(internal)?,
                );
            }
            state
                .depot
                .file_downloads_issued(grant, &request.sha256)
                .await
                .or_internal()?;
            Ok(Responses::new(CreateDeploymentDownloadsResponse {
                downloads,
            }))
        }
    })
}

/// The files a deployment's uploads cover and which of them storage lacks.
fn existing(files: &[FileInfo], missing: &[FileInfo]) -> Vec<FileInfo> {
    files
        .iter()
        .filter(|file| !missing.contains(file))
        .cloned()
        .collect()
}

/// What a compiled configuration records on its draft.
fn compiled_of(bundles: Bundles, compilation: &Compilation) -> Compiled {
    Compiled {
        android_manifest: bundles.android_manifest,
        apple_bundle: bundles.apple_bundle,
        windows_bundle: bundles.windows_bundle,
        warnings: compilation.warnings.clone(),
        android_declarations: compilation
            .android
            .as_ref()
            .map(|android| android.declaration_hashes())
            .unwrap_or_default(),
        apple_assets: compilation
            .apple
            .as_ref()
            .map(|apple| apple.asset_hashes())
            .unwrap_or_default(),
        policies: compilation
            .android
            .as_ref()
            .map(|android| android.policies.clone())
            .unwrap_or_default(),
    }
}

fn deployment_not_found() -> Errors<()> {
    problem(
        StatusCode::NOT_FOUND,
        "deployment-not-found",
        "deployment not found",
    )
}

/// The files a draft must upload: those storage lacks, and those waiting to be deleted, which an
/// upload makes present again.
async fn files_to_upload(
    state: &ApiState,
    grant: &Grant<DeploymentsWrite>,
    files: &[FileInfo],
) -> Result<Vec<FileInfo>, Errors<()>> {
    let tenant = grant.tenant();
    let absent = missing_in_storage(state, tenant, files)
        .await
        .map_err(internal)?;
    let objects: Vec<(ObjectKind, Sha256)> = files
        .iter()
        .map(|file| (ObjectKind::File, file.sha256.clone()))
        .collect();
    let pending = state
        .depot
        .deployment_object_deletions_among(grant, &objects)
        .await
        .or_internal()?;
    Ok(files
        .iter()
        .filter(|file| {
            absent.contains(file) || pending.iter().any(|(_, sha256)| *sha256 == file.sha256)
        })
        .cloned()
        .collect())
}

/// Why objects waiting to be deleted block a commit. A file can be uploaded again, so it's a
/// missing file; any other object means the draft must be created again.
fn pending_error<L: ruse::ResponseSet>(
    pending: &[(ObjectKind, Sha256)],
    files: &[FileInfo],
) -> Errors<L> {
    if pending.iter().any(|(kind, _)| *kind != ObjectKind::File) {
        return draft_incomplete();
    }
    let missing: Vec<FileInfo> = files
        .iter()
        .filter(|file| pending.iter().any(|(_, sha256)| *sha256 == file.sha256))
        .cloned()
        .collect();
    missing_files(&missing)
}

fn draft_incomplete<L: ruse::ResponseSet>() -> Errors<L> {
    problem(
        StatusCode::CONFLICT,
        "draft-incomplete",
        "this draft's stored configuration or a compiled object it depends on was removed, so it can't be committed",
    )
}

fn already_committed<L: ruse::ResponseSet>() -> Errors<L> {
    problem(
        StatusCode::CONFLICT,
        "already-committed",
        "this deployment was already committed",
    )
}

/// The draft with this ID. Committed, expired and unknown deployments are not found.
async fn live_draft(
    state: &ApiState,
    grant: &Grant<DeploymentsWrite>,
    deployment: &DeploymentId,
) -> Result<DraftRecord, Errors<()>> {
    state
        .depot
        .deployment_draft(grant, deployment)
        .await
        .or_internal()?
        .ok_or_else(deployment_not_found)
}

/// The configuration a draft stored when it was created.
async fn stored_config(
    state: &ApiState,
    tenant: &TenantId,
    sha256: &Sha256,
) -> Result<ResolvedConfig, Errors<()>> {
    let bytes = state
        .storage
        .get(&config_key(tenant, sha256))
        .await
        .or_internal()?
        .ok_or_else(draft_incomplete::<()>)?;
    serde_json::from_slice(&bytes)
        .map_err(|error| internal(format!("decode configuration: {error}")))
}

/// The distinct files a draft's stored configuration references.
async fn stored_files(
    state: &ApiState,
    tenant: &TenantId,
    sha256: &Sha256,
) -> Result<Vec<FileInfo>, Errors<()>> {
    let config = stored_config(state, tenant, sha256).await?;
    let files: Vec<FileInfo> = config
        .references()
        .files
        .into_iter()
        .map(|(file, _)| FileInfo {
            sha256: file.sha256,
            size: file.size,
        })
        .collect();
    Ok(unique_files(&files))
}

fn list_deployments(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantLayer::<DeploymentsRead>::new(&state);
    LIST_DEPLOYMENTS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<DeploymentsRead> = req.provided.get();
            let ListDeploymentsQuery { limit, cursor } = req.query;
            let limit = limit.unwrap_or(20).clamp(1, 100);
            let page = state
                .depot
                .deployment_list(grant, Page { limit, cursor })
                .await
                .or_internal()?;
            Ok(Responses::new(DeploymentList {
                items: page.items,
                next_cursor: page.next_cursor,
            }))
        }
    })
}

fn get_deployment(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantLayer::<DeploymentsRead>::new(&state);
    GET_DEPLOYMENT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<DeploymentsRead> = req.provided.get();
            let DeploymentPath { tenant, deployment } = &req.path;
            let record = state
                .depot
                .deployment_get(grant, deployment)
                .await
                .or_internal()?
                .ok_or_else(|| {
                    problem(
                        StatusCode::NOT_FOUND,
                        "deployment-not-found",
                        "deployment not found",
                    )
                })?;
            let config = state
                .env()
                .active_config(tenant, deployment.clone())
                .await
                .or_internal()?
                .ok_or_else(|| {
                    internal("the configuration of an existing deployment is missing")
                })?;
            Ok(Responses::new(DeploymentDetail {
                deployment: record.deployment,
                secrets: record.secrets,
                files: config
                    .config
                    .references()
                    .files
                    .into_iter()
                    .map(|(file, _)| FileInfo {
                        sha256: file.sha256,
                        size: file.size,
                    })
                    .collect(),
            }))
        }
    })
}

fn get_deployment_config(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantLayer::<DeploymentsRead>::new(&state);
    GET_DEPLOYMENT_CONFIG.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<DeploymentsRead> = req.provided.get();
            let DeploymentPath { tenant, deployment } = &req.path;
            let config = state
                .env()
                .active_config(tenant, deployment.clone())
                .await
                .or_internal()?
                .ok_or_else(|| {
                    problem(
                        StatusCode::NOT_FOUND,
                        "deployment-not-found",
                        "deployment configuration not found",
                    )
                })?;
            state
                .depot
                .deployment_config_read(grant, deployment)
                .await
                .or_internal()?;
            match req.negotiated::<DeploymentConfigBody>().index() {
                0 => Ok(Responses::new(Two::A(config.config.clone()))),
                _ => {
                    let yaml = render_yaml(&config.config).map_err(internal)?;
                    Ok(Responses::new(Two::B(yaml)))
                }
            }
        }
    })
}

/// The deployment's configuration as the YAML a tenant repository holds: `tenant.id` and
/// `tenant.server` are removed, since the client writes those, and definition sources are written
/// as their specs, without their bundles. Optional and empty values are left out by the
/// serialisation itself.
pub fn render_yaml(config: &ResolvedConfig) -> Result<Value, String> {
    let mut value = config
        .to_source_value()
        .map_err(|error| error.to_string())?;
    if let Some(tenant) = value.get_mut("tenant").and_then(Value::as_object_mut) {
        tenant.remove("id");
        tenant.remove("server");
    }
    Ok(value)
}

/// Whether the tenant's domain has a `_mattrax.<domain>` TXT record naming the tenant.
async fn verify_domain(
    state: &ApiState,
    tenant: &TenantId,
    domain: &str,
) -> Result<(), Errors<()>> {
    let name = format!("_mattrax.{domain}");
    let records = crate::dns::records(state, &name, DnsRecordType::Txt)
        .await
        .map_err(|error| {
            problem(
                StatusCode::CONFLICT,
                "domain-unverified",
                format!("could not read the TXT record at {name}: {error}"),
            )
        })?;
    if records
        .iter()
        .any(|record| crate::handlers_domains::verification_matches(tenant, record))
    {
        return Ok(());
    }
    Err(problem(
        StatusCode::CONFLICT,
        "domain-unverified",
        format!("add a TXT record at {name} containing the tenant ID {tenant}"),
    ))
}

fn approve_deployment(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantLayer::<DeploymentsApprove>::new(&state);
    APPROVE_DEPLOYMENT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<DeploymentsApprove> = req.provided.get();
            let tenant = grant.tenant();
            let DeploymentPath { deployment, .. } = &req.path;
            let ApproveDeploymentRequest { force } = req.payload;
            let current = state
                .depot
                .tenant_get(tenant)
                .await
                .or_internal()?
                .ok_or_else(tenant_not_found)?;
            let target = state.env()
                .active_config(tenant, deployment.clone())
                .await
                .or_internal()?
                .ok_or_else(|| {
                    problem(
                        StatusCode::NOT_FOUND,
                        "deployment-not-found",
                        "deployment not found",
                    )
                })?;
            let domain = target
                .config
                .tenant
                .domain
                .as_ref()
                .map(|domain| domain.as_str().to_owned());
            let management_host = management_host_of(&target.config);
            let mut verified_domain = false;
            if let Some(domain) = &domain
                && !state.hosts().is_trusted(domain)
                && current.domain.as_deref() != Some(domain.as_str())
            {
                verify_domain(&state, tenant, domain).await?;
                verified_domain = true;
            }
            let mut warnings = Vec::new();
            if current.management_host != management_host {
                let enrolled = state
                    .depot
                    .tenant_enrolled_device_count(tenant)
                    .await
                    .or_internal()?;
                if enrolled > 0 {
                    warnings.push(crate::warnings::management_host_changed(enrolled));
                }
            }
            let access = state.env()
                .cached_access(&target)
                .await
                .map_err(|_| internal("the deployment's configuration does not compile"))?;
            let approver = caller_of(grant);
            if !access.accepts(&approver, state.now())
                || !access.permissions(&approver).contains(&Permission::DeploymentsApprove)
            {
                state
                    .depot
                    .deployment_approval_refused(
                        grant,
                        deployment,
                        "this approval would remove the approver's access to the tenant or its deployments:approve permission",
                    )
                    .await
                    .or_internal()?;
                return Err(problem(
                    StatusCode::CONFLICT,
                    "approver-locked-out",
                    "this approval would remove your access to the tenant or your deployments:approve permission",
                ));
            }
            let plan = ActivationPlan {
                force: force.unwrap_or(false),
                domain,
                management_host,
                warnings,
                audit_retention_days: mttx_config_schema::audit_retention_days(&target.config.tenant),
                verified_domain,
            };
            match state
                .depot
                .deployment_approve(grant, deployment.clone(), plan)
                .await
                .or_internal()?
            {
                DeploymentApprove::Approved(deployment) => {
                    let push_state = Arc::clone(&state);
                    let push_tenant = tenant.clone();
                    state.spawn(async move {
                        crate::apple_push::push_all(push_state, push_tenant).await;
                    });
                    Ok(Responses::new(deployment))
                }
                DeploymentApprove::NotFound => Err(problem(
                    StatusCode::NOT_FOUND,
                    "deployment-not-found",
                    "deployment not found",
                )),
                DeploymentApprove::AlreadyActive => Err(problem(
                    StatusCode::CONFLICT,
                    "already-active",
                    "this deployment is already the active version",
                )),
                DeploymentApprove::Warnings(warnings) => Err(crate::http_util::problem_with(
                    mttx_api::Problem::new(
                        StatusCode::CONFLICT,
                        "unacknowledged-warnings",
                        "approving this deployment requires force to acknowledge its warnings",
                    )
                    .with_issues(warnings),
                    &[],
                )),
                DeploymentApprove::DomainTaken => Err(problem(
                    StatusCode::CONFLICT,
                    "domain-taken",
                    "another tenant already uses this domain or management host",
                )),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::BTreeMap;

    use mttx_config_schema::{
        AccessEntry, AndroidConfig, AndroidEnrollment, AndroidEnrollmentMode, AppleConfig,
        AppleEnrollment, Asset, AssetFile, DefinitionSource, DefinitionSourceSpec, Provider,
        ResolvedConfig, SamlConfig, Support, Text,
    };
    use mttx_domain::{Email, Sha256, TenantId};
    use mttx_testkit::minimal_config;

    use super::render_yaml;

    fn configuration(on: &mut impl FnMut() -> bool) -> ResolvedConfig {
        let tenant = TenantId::parse("tnt_01JH6Z3Q8YV7M2K4D9R5T0W000").unwrap();
        let owner = Email::parse("owner@example.test").unwrap();
        let mut config = minimal_config(&tenant, &owner);
        config.tenant.id = Some(tenant);
        config.tenant.server = Some("https://mdm.example.test".to_owned());
        if on() {
            config.tenant.support = Some(Support {
                name: Text::Plain("IT".to_owned()),
                email: Text::Plain("it@example.test".to_owned()),
            });
        }
        if on() {
            config.tenant.max_devices = Some(25);
        }
        if on() {
            config.tenant.management_host = Some(Text::Plain("mdm.example.test".to_owned()));
        }
        if on() {
            config.tenant.apple = Some(AppleConfig {
                enrollment: on().then_some(AppleEnrollment {}),
            });
        }
        if on() {
            let mode = if on() {
                AndroidEnrollmentMode::WorkProfile
            } else {
                AndroidEnrollmentMode::DeviceOwner
            };
            config.tenant.android = Some(AndroidConfig {
                enrollment: on().then_some(AndroidEnrollment { mode }),
            });
        }
        if on() {
            config
                .tenant
                .roles
                .insert("auditor".to_owned(), vec!["devices:manage".to_owned()]);
        }
        if on() {
            config.definitions.push(DefinitionSource {
                spec: DefinitionSourceSpec::Github {
                    github: "mattrax/configurations@1.0.0".to_owned(),
                },
                bundle: Asset {
                    file: AssetFile {
                        sha256: Sha256::from_bytes(b"bundle"),
                        size: 6,
                        name: "definitions.json".to_owned(),
                    },
                },
            });
        }
        if on() {
            config.definitions.push(DefinitionSource {
                spec: DefinitionSourceSpec::Git {
                    git: "https://github.com/acme/mdm-definitions".to_owned(),
                    rev: "v2.0.1".to_owned(),
                    path: on().then(|| "definitions".to_owned()),
                },
                bundle: Asset {
                    file: AssetFile {
                        sha256: Sha256::from_bytes(b"checkout"),
                        size: 8,
                        name: "definitions.json".to_owned(),
                    },
                },
            });
        }
        if on() {
            config.tenant.providers.push(Provider {
                id: "idp".to_owned(),
                name: on().then(|| Text::Plain("Corp".to_owned())),
                saml: Some(SamlConfig {
                    metadata: None,
                    metadata_url: Some(Text::Plain("https://idp.example.test/metadata".to_owned())),
                }),
                oidc: None,
                max_session_age: on().then(|| "12h".to_owned()),
            });
        }
        if on() {
            config.tenant.access.push(AccessEntry {
                role: None,
                roles: vec!["auditor".to_owned()],
                provider: "idp".to_owned(),
                subject: on().then(|| "alice".to_owned()),
                email: None,
                email_domain: Some("example.test".to_owned()),
                claims: BTreeMap::new(),
            });
        }
        config
    }

    #[tear_pbt::test]
    fn the_yaml_export_parses_back_to_the_same_configuration(bytes: Vec<u8>) {
        let mut bits = bytes.into_iter();
        let mut on = || bits.next().is_some_and(|byte| byte % 2 == 1);
        let config = configuration(&mut on);
        let yaml = serde_norway::to_string(&render_yaml(&config).unwrap()).unwrap();
        let mut value: serde_json::Value = serde_norway::from_str(&yaml).unwrap();
        let specs = value
            .as_object_mut()
            .unwrap()
            .remove("definitions")
            .unwrap_or_else(|| serde_json::json!([]));
        let specs: Vec<DefinitionSourceSpec> = serde_json::from_value(specs).unwrap();
        let mut parsed: ResolvedConfig = serde_json::from_value(value).unwrap();
        assert_eq!(
            specs,
            config
                .definitions
                .iter()
                .map(|source| source.spec.clone())
                .collect::<Vec<_>>()
        );
        parsed.definitions = config.definitions.clone();
        parsed.tenant.id = config.tenant.id.clone();
        parsed.tenant.server = config.tenant.server.clone();
        assert_eq!(parsed, config);
    }
}
