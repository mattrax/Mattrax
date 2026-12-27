use std::sync::Arc;

use mttx_api::{
    APPROVE_DEPLOYMENT, ApproveDeploymentRequest, CREATE_DEPLOYMENT, CreateDeploymentRequest,
    DeploymentConfigBody, DeploymentList, DeploymentPath, Deployments, DeploymentsApprove,
    DeploymentsRead, DeploymentsWrite, DnsRecordType, GET_DEPLOYMENT, GET_DEPLOYMENT_CONFIG, Issue,
    LIST_DEPLOYMENTS, ListDeploymentsQuery, TenantCaller,
};
use mttx_config_schema::ResolvedConfig;
use mttx_depot::{ActivationPlan, DeploymentApprove, DeploymentCreate, NewDeployment, Page};
use mttx_domain::{
    DeploymentDetail, FileInfo, Permission, SecretName, SecretRef, Sha256, TenantId,
};
use ruse::one_of::Two;
use ruse::{Errors, Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;
use serde_json::Value;

use crate::android_deploy::normalize_domain;
use crate::auth::{TenantLayer, internal, problem, tenant_not_found};
use crate::deployment_prepare::{Stage, invalid_secrets, persist, prepare};
use crate::handlers_files::missing_in_storage;
use crate::http_util::OrInternal as _;
use crate::state::ApiState;

pub fn deployments(state: Arc<ApiState>) -> Group<Deployments> {
    Group::<Deployments>::new()
        .annotate(OpenAPI::Description(
            "Create, list and approve deployments: immutable snapshots of a tenant's configuration, files and secrets. Approving one activates it.",
        ))
        .with(create_deployment(Arc::clone(&state)))
        .with(list_deployments(Arc::clone(&state)))
        .with(get_deployment(Arc::clone(&state)))
        .with(get_deployment_config(Arc::clone(&state)))
        .with(approve_deployment(state))
}

pub(crate) struct Collected {
    pub(crate) secrets: Vec<(SecretRef, String)>,
    pub(crate) files: Vec<FileInfo>,
    pub(crate) issues: Vec<Issue>,
}

pub(crate) fn collect_config(config: &ResolvedConfig) -> Collected {
    let mut collected = Collected {
        secrets: Vec::new(),
        files: Vec::new(),
        issues: Vec::new(),
    };
    let Ok(value) = serde_json::to_value(config) else {
        collected.issues.push(Issue {
            code: "invalid-config".to_owned(),
            pointer: String::new(),
            message: "configuration could not be serialized".to_owned(),
        });
        return collected;
    };

    walk_value(&value, String::new(), &mut collected);
    collected
}

fn escape_pointer(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

fn walk_value(value: &Value, pointer: String, collected: &mut Collected) {
    match value {
        Value::Object(map) => {
            if let Some(secret_name) = map.get("$secret") {
                let Some(name) = secret_name.as_str() else {
                    collected.issues.push(Issue {
                        code: "invalid-secret".to_owned(),
                        pointer: format!("{pointer}/$secret"),
                        message: "$secret must be a string".to_owned(),
                    });
                    return;
                };
                let name = match SecretName::parse(name) {
                    Ok(name) => name,
                    Err(error) => {
                        collected.issues.push(Issue {
                            code: "invalid-secret".to_owned(),
                            pointer: format!("{pointer}/$secret"),
                            message: error.to_string(),
                        });
                        return;
                    }
                };
                let version = match map.get("version").and_then(Value::as_u64) {
                    Some(version) if version >= 1 && version <= u64::from(u32::MAX) => {
                        version as u32
                    }
                    Some(_) => {
                        collected.issues.push(Issue {
                            code: "invalid-secret".to_owned(),
                            pointer: format!("{pointer}/version"),
                            message: "secret version must be a positive integer".to_owned(),
                        });
                        return;
                    }
                    None => {
                        collected.issues.push(Issue {
                            code: "secret-version-required".to_owned(),
                            pointer: pointer.clone(),
                            message: format!("secret '{name}' must name a version"),
                        });
                        return;
                    }
                };
                let reference = SecretRef { name, version };
                if !collected
                    .secrets
                    .iter()
                    .any(|(existing, _)| existing == &reference)
                {
                    collected.secrets.push((reference, pointer));
                }
                return;
            }
            if map.len() == 1
                && let Some(Value::Object(file)) = map.get("$file")
            {
                let sha = file
                    .get("sha256")
                    .and_then(Value::as_str)
                    .and_then(|value| Sha256::from_hex(value).ok());
                let size = file.get("size").and_then(Value::as_u64);
                match (sha, size) {
                    (Some(sha256), Some(size)) => {
                        if !collected.files.iter().any(|f| f.sha256 == sha256) {
                            collected.files.push(FileInfo { sha256, size });
                        }
                    }
                    _ => collected.issues.push(Issue {
                        code: "invalid-file".to_owned(),
                        pointer: format!("{pointer}/$file"),
                        message: "file reference is missing a valid sha256 or size".to_owned(),
                    }),
                }
                return;
            }
            for (key, child) in map {
                let child_pointer = format!("{pointer}/{}", escape_pointer(key));
                walk_value(child, child_pointer, collected);
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                walk_value(item, format!("{pointer}/{index}"), collected);
            }
        }
        _ => {}
    }
}

/// Splits the configuration's validation results into errors, which refuse
/// the deployment, and warnings, which the deployment records for approval.
pub(crate) fn split_validation(
    config: &ResolvedConfig,
    server: &mttx_config_schema::ServerContext,
) -> (Vec<Issue>, Vec<Issue>) {
    let (warnings, errors): (Vec<_>, Vec<_>) = config
        .validate(server)
        .into_iter()
        .partition(|issue| issue.warning);
    (
        errors.into_iter().map(Issue::from).collect(),
        warnings.into_iter().map(Issue::from).collect(),
    )
}

/// The configuration's plain `tenant.management_host`, normalised.
pub(crate) fn management_host_of(config: &ResolvedConfig) -> Option<String> {
    config
        .tenant
        .management_host
        .as_ref()
        .and_then(|text| text.as_plain())
        .and_then(normalize_domain)
}

fn create_deployment(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantLayer::<DeploymentsWrite>::new(&state);
    CREATE_DEPLOYMENT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &TenantCaller = req.provided.get();
            let actor = caller.actor().clone();
            let tenant = req.path.tenant.clone();
            let CreateDeploymentRequest { config, message } = req.payload;

            let prepared = prepare(&state, &tenant, config, Stage::Existing).await?;
            let unresolved = missing_in_storage(&state, &tenant, &prepared.files)
                .await
                .map_err(internal)?;
            if !unresolved.is_empty() {
                let issues = unresolved
                    .iter()
                    .map(|file| Issue {
                        code: "missing-file".to_owned(),
                        pointer: String::new(),
                        message: format!(
                            "file {} ({} bytes) has not been uploaded",
                            file.sha256, file.size
                        ),
                    })
                    .collect();
                let list = unresolved
                    .iter()
                    .map(|file| file.sha256.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(crate::auth::problem_with(
                    mttx_api::Problem::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "missing-files",
                        format!("the configuration references missing files: {list}"),
                    )
                    .with_issues(issues),
                    &[],
                ));
            }

            let (android_manifest, apple_bundle) = persist(&state, &tenant, &prepared).await?;
            let result = state
                .depot
                .deployment_create(
                    &tenant,
                    NewDeployment {
                        config: prepared.sha.clone(),
                        message,
                        secrets: prepared.secrets.keys().cloned().collect(),
                        android_manifest,
                        apple_bundle,
                        warnings: prepared.warnings.clone(),
                        policies: prepared
                            .android
                            .as_ref()
                            .map(|android| android.policies.clone())
                            .unwrap_or_default(),
                    },
                    &actor,
                )
                .await
                .or_internal()?;

            match result {
                DeploymentCreate::Created(deployment) => Ok(Responses::new(deployment)),
                DeploymentCreate::TenantNotFound => Err(tenant_not_found()),
                DeploymentCreate::Rejected(rejections) => {
                    Err(invalid_secrets(&prepared.secrets, rejections))
                }
            }
        }
    })
}

fn list_deployments(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantLayer::<DeploymentsRead>::new(&state);
    LIST_DEPLOYMENTS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let ListDeploymentsQuery { limit, cursor } = req.query;
            let limit = limit.unwrap_or(20).clamp(1, 100);
            let page = state
                .depot
                .deployment_list(&tenant, Page { limit, cursor })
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
            let DeploymentPath { tenant, version } = &req.path;
            let record = state
                .depot
                .deployment_get(tenant, *version)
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
                .active_config(tenant, *version)
                .await
                .or_internal()?
                .ok_or_else(|| {
                    internal("the configuration of an existing deployment is missing")
                })?;
            Ok(Responses::new(DeploymentDetail {
                deployment: record.deployment,
                secrets: record.secrets,
                files: collect_config(&config.config).files,
            }))
        }
    })
}

fn get_deployment_config(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantLayer::<DeploymentsRead>::new(&state);
    GET_DEPLOYMENT_CONFIG.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let DeploymentPath { tenant, version } = &req.path;
            let config = state
                .active_config(tenant, *version)
                .await
                .or_internal()?
                .ok_or_else(|| {
                    problem(
                        StatusCode::NOT_FOUND,
                        "deployment-not-found",
                        "deployment configuration not found",
                    )
                })?;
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

/// The deployment's configuration as the YAML a tenant repository holds: defaults and empty values
/// left out, and `tenant.id` and `tenant.server` removed, since the client writes those.
pub fn render_yaml(config: &ResolvedConfig) -> Result<Value, String> {
    let mut value = serde_json::to_value(config).map_err(|error| error.to_string())?;
    if let Some(tenant) = value.get_mut("tenant").and_then(Value::as_object_mut) {
        tenant.remove("id");
        tenant.remove("server");
    }
    prune(&mut value);
    Ok(value)
}

fn prune(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for child in map.values_mut() {
                prune(child);
            }
            map.retain(|_, child| !is_empty(child));
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                prune(item);
            }
            items.retain(|item| !is_empty(item));
        }
        _ => {}
    }
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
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
        .any(|record| record.contains(tenant.as_str()))
    {
        return Ok(());
    }
    Err(problem(
        StatusCode::CONFLICT,
        "domain-unverified",
        format!("add a TXT record at {name} containing the tenant ID {tenant}"),
    ))
}

/// The warning for changing a tenant's management host while devices are enrolled: Apple
/// devices keep the URL they enrolled with, so they stay on the old host.
fn management_host_changed(enrolled: u32) -> Issue {
    Issue {
        code: "management-host-changed".to_owned(),
        pointer: "/tenant/management_host".to_owned(),
        message: format!(
            "{enrolled} enrolled devices would be left on the old management host: Apple devices keep the management URL they enrolled with and can't move without re-enrolling. Approve with force to continue."
        ),
    }
}

fn approve_deployment(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantLayer::<DeploymentsApprove>::new(&state);
    APPROVE_DEPLOYMENT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &TenantCaller = req.provided.get();
            let actor = caller.actor().clone();
            let DeploymentPath { tenant, version } = &req.path;
            let ApproveDeploymentRequest { force } = req.payload;
            let current = state
                .depot
                .tenant_get(tenant)
                .await
                .or_internal()?
                .ok_or_else(tenant_not_found)?;
            let target = state
                .active_config(tenant, *version)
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
                .and_then(|text| text.as_plain())
                .and_then(normalize_domain);
            let management_host = management_host_of(&target.config);
            if let Some(domain) = &domain
                && !state.hosts().is_trusted(domain)
                && current.domain.as_deref() != Some(domain.as_str())
            {
                verify_domain(&state, tenant, domain).await?;
            }
            let mut warnings = Vec::new();
            if current.management_host != management_host {
                let enrolled = state
                    .depot
                    .tenant_enrolled_device_count(tenant)
                    .await
                    .or_internal()?;
                if enrolled > 0 {
                    warnings.push(management_host_changed(enrolled));
                }
            }
            let access = state
                .cached_access(&target)
                .await
                .map_err(|_| internal("the deployment's configuration does not compile"))?;
            let approver = caller.caller();
            if !access.accepts(approver, state.now())
                || !access.permissions(approver).contains(&Permission::DeploymentsApprove)
            {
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
            };
            match state
                .depot
                .deployment_approve(tenant, *version, &actor, plan)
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
                DeploymentApprove::Warnings(warnings) => Err(crate::auth::problem_with(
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
