//! Deployment handlers.

use std::collections::BTreeSet;
use std::sync::Arc;

use mttx_api::{
    APPROVE_DEPLOYMENT, ApproveDeploymentRequest, CREATE_DEPLOYMENT, CreateDeploymentRequest,
    DeploymentList, DeploymentPath, Deployments, GET_DEPLOYMENT, GET_DEPLOYMENT_CONFIG, Issue,
    LIST_DEPLOYMENTS, ListDeploymentsQuery, PROMOTE_DEPLOYMENT, REDEPLOY_DEPLOYMENT,
    RedeployDeploymentRequest,
};
use mttx_config::ResolvedConfig;
use mttx_depot::{DeploymentApprove, DeploymentCreate, DeploymentPromote, NewDeployment, Page};
use mttx_domain::{Email, FileInfo, SecretName, Sha256, TenantId};
use ruse::{Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;
use serde_json::Value;

use crate::android_deploy::{
    prepare_android_compilation, store_android_compilation, sync_tenant_domain,
};
use crate::auth::{internal, invalid_config, problem, tenant_not_found};
use crate::state::{ApiState, config_key, file_key};

pub fn deployments(state: Arc<ApiState>) -> Group<Deployments> {
    Group::<Deployments>::new()
        .annotate(OpenAPI::Description(
            "Deployment creation, approval and promotion.",
        ))
        .with(create_deployment(Arc::clone(&state)))
        .with(list_deployments(Arc::clone(&state)))
        .with(get_deployment(Arc::clone(&state)))
        .with(get_deployment_config(Arc::clone(&state)))
        .with(approve_deployment(Arc::clone(&state)))
        .with(promote_deployment(Arc::clone(&state)))
        .with(redeploy_deployment(state))
}

struct Collected {
    secrets: Vec<(SecretName, String)>,
    files: Vec<FileInfo>,
    accounts: Vec<Email>,
    issues: Vec<Issue>,
}

fn collect_config(config: &ResolvedConfig) -> Collected {
    let mut collected = Collected {
        secrets: Vec::new(),
        files: Vec::new(),
        accounts: Vec::new(),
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

    // Accounts must be literal emails because the server cannot decrypt secrets
    // to populate tenant access.
    if let Some(Value::Array(accounts)) = value.get("accounts") {
        let mut seen = BTreeSet::new();
        for (index, account) in accounts.iter().enumerate() {
            let Some(object) = account.as_object() else {
                collected.issues.push(Issue {
                    code: "invalid-account".to_owned(),
                    pointer: format!("/accounts/{index}"),
                    message: "account entries must be objects".to_owned(),
                });
                continue;
            };
            match object.get("email") {
                Some(Value::String(email)) => match Email::parse(email) {
                    Ok(email) => {
                        if seen.insert(email.clone()) {
                            collected.accounts.push(email);
                        }
                    }
                    Err(error) => collected.issues.push(Issue {
                        code: "invalid-account".to_owned(),
                        pointer: format!("/accounts/{index}/email"),
                        message: error.to_string(),
                    }),
                },
                Some(Value::Object(map)) if map.contains_key("$secret") => {
                    collected.issues.push(Issue {
                        code: "invalid-account".to_owned(),
                        pointer: format!("/accounts/{index}/email"),
                        message: "account emails must be literal values, not secret references"
                            .to_owned(),
                    })
                }
                _ => collected.issues.push(Issue {
                    code: "invalid-account".to_owned(),
                    pointer: format!("/accounts/{index}/email"),
                    message: "each account needs an email address".to_owned(),
                }),
            }
        }
    }

    collected
}

fn escape_pointer(segment: &str) -> String {
    segment.replace('~', "~0").replace('/', "~1")
}

fn walk_value(value: &Value, pointer: String, collected: &mut Collected) {
    match value {
        Value::Object(map) => {
            if map.len() == 1 {
                if let Some(Value::String(name)) = map.get("$secret") {
                    match SecretName::parse(name) {
                        Ok(name) => {
                            if !collected
                                .secrets
                                .iter()
                                .any(|(existing, _)| existing == &name)
                            {
                                collected.secrets.push((name, pointer));
                            }
                        }
                        Err(error) => collected.issues.push(Issue {
                            code: "invalid-secret".to_owned(),
                            pointer: format!("{pointer}/$secret"),
                            message: error.to_string(),
                        }),
                    }
                    return;
                }
                if let Some(Value::Object(file)) = map.get("$file") {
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

fn validate_tenant_id(config: &ResolvedConfig, tenant: &TenantId) -> Option<Issue> {
    config.tenant.id.as_ref().and_then(|id| {
        (id != tenant).then(|| Issue {
            code: "tenant-mismatch".to_owned(),
            pointer: "/tenant/id".to_owned(),
            message: format!("configuration is for tenant {id}, not {tenant}"),
        })
    })
}

fn validate_config_shape(config: &ResolvedConfig) -> Option<Issue> {
    if config.tenant.name.trim().is_empty() {
        Some(Issue {
            code: "missing-name".to_owned(),
            pointer: "/tenant/name".to_owned(),
            message: "tenant name must not be empty".to_owned(),
        })
    } else {
        None
    }
}

async fn ensure_files_present(
    state: &ApiState,
    tenant: &TenantId,
    files: &[FileInfo],
) -> Result<Vec<FileInfo>, ruse::Errors<()>> {
    let hashes: Vec<Sha256> = files.iter().map(|file| file.sha256.clone()).collect();
    let missing = state
        .depot
        .missing_files(tenant, &hashes)
        .await
        .map_err(internal)?;
    let mut unresolved = Vec::new();
    for file in files {
        if !missing.contains(&file.sha256) {
            continue;
        }
        let key = file_key(tenant, &file.sha256);
        let head = state
            .storage
            .head(&key)
            .await
            .map_err(|error| internal(format!("check stored file: {error}")))?;
        if head == Some(file.size) {
            state
                .depot
                .file_record(tenant, file)
                .await
                .map_err(internal)?;
        } else {
            unresolved.push(file.clone());
        }
    }
    Ok(unresolved)
}

fn create_deployment(state: Arc<ApiState>) -> Handled<Deployments> {
    CREATE_DEPLOYMENT.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let caller = state
                .authenticate_tenant(&req.raw().headers, &tenant)
                .await?;
            let CreateDeploymentRequest { config, message } = req.payload;

            let mut issues = Vec::new();
            if let Some(issue) = validate_tenant_id(&config, &tenant) {
                issues.push(issue);
            }
            if let Some(issue) = validate_config_shape(&config) {
                issues.push(issue);
            }
            let collected = collect_config(&config);
            issues.extend(collected.issues);
            if !issues.is_empty() {
                return Err(invalid_config(issues));
            }

            // Check secrets.
            let existing_secrets = state.depot.secret_list(&tenant).await.map_err(internal)?;
            let existing_secret_names: BTreeSet<SecretName> = existing_secrets
                .into_iter()
                .map(|secret| secret.name)
                .collect();
            let missing_secret_issues: Vec<Issue> = collected
                .secrets
                .iter()
                .filter(|(name, _)| !existing_secret_names.contains(name))
                .map(|(name, pointer)| Issue {
                    code: "missing-secret".to_owned(),
                    pointer: pointer.clone(),
                    message: format!("secret '{name}' does not exist"),
                })
                .collect();
            if !missing_secret_issues.is_empty() {
                let list = collected
                    .secrets
                    .iter()
                    .filter(|(name, _)| !existing_secret_names.contains(name))
                    .map(|(name, _)| name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(crate::auth::problem_with(
                    mttx_api::Problem::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "missing-secrets",
                        format!("the configuration references missing secrets: {list}"),
                    )
                    .with_issues(missing_secret_issues),
                    &[],
                ));
            }

            // Check files.
            let unresolved = ensure_files_present(&state, &tenant, &collected.files).await?;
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

            let prepared = match prepare_android_compilation(&state, &tenant, &config).await {
                Ok(prepared) => prepared,
                Err(issues) => return Err(invalid_config(issues)),
            };

            let config_bytes = serde_json::to_vec(&config)
                .map_err(|error| internal(format!("encode configuration: {error}")))?;
            let sha = Sha256::from_bytes(&config_bytes);
            let key = config_key(&tenant, &sha);
            state
                .storage
                .put(&key, &config_bytes)
                .await
                .map_err(|error| internal(format!("store configuration: {error}")))?;

            let secrets: Vec<SecretName> = collected
                .secrets
                .into_iter()
                .map(|(name, _)| name)
                .collect();
            let files: Vec<Sha256> = collected
                .files
                .into_iter()
                .map(|file| file.sha256)
                .collect();
            let actor = caller.actor();
            let result = state
                .depot
                .deployment_create(
                    &tenant,
                    NewDeployment {
                        config: sha,
                        message,
                        secrets,
                        files,
                        accounts: collected.accounts,
                    },
                    &actor,
                )
                .await
                .map_err(internal)?;

            match result {
                DeploymentCreate::Created(deployment) => {
                    store_android_compilation(&state, &tenant, deployment.version, &prepared)
                        .await
                        .map_err(internal)?;
                    Ok(Responses::new(deployment))
                }
                DeploymentCreate::TenantNotFound => Err(tenant_not_found()),
                DeploymentCreate::MissingSecrets(missing) => {
                    let issues = missing
                        .iter()
                        .map(|name| Issue {
                            code: "missing-secret".to_owned(),
                            pointer: String::new(),
                            message: format!("secret '{name}' does not exist"),
                        })
                        .collect();
                    Err(crate::auth::problem_with(
                        mttx_api::Problem::new(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "missing-secrets",
                            "the configuration references missing secrets",
                        )
                        .with_issues(issues),
                        &[],
                    ))
                }
                DeploymentCreate::MissingFiles(missing) => {
                    let issues = missing
                        .iter()
                        .map(|sha| Issue {
                            code: "missing-file".to_owned(),
                            pointer: String::new(),
                            message: format!("file {sha} has not been uploaded"),
                        })
                        .collect();
                    Err(crate::auth::problem_with(
                        mttx_api::Problem::new(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "missing-files",
                            "the configuration references missing files",
                        )
                        .with_issues(issues),
                        &[],
                    ))
                }
            }
        }
    })
}

fn list_deployments(state: Arc<ApiState>) -> Handled<Deployments> {
    LIST_DEPLOYMENTS.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let _caller = state
                .authenticate_tenant(&req.raw().headers, &tenant)
                .await?;
            let ListDeploymentsQuery { limit, cursor } = req.query;
            let limit = limit.unwrap_or(20).clamp(1, 100);
            let page = state
                .depot
                .deployment_list(&tenant, Page { limit, cursor })
                .await
                .map_err(internal)?;
            Ok(Responses::new(DeploymentList {
                items: page.items,
                active: page.active,
                next_cursor: page.next_cursor,
            }))
        }
    })
}

fn get_deployment(state: Arc<ApiState>) -> Handled<Deployments> {
    GET_DEPLOYMENT.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let DeploymentPath { tenant, version } = &req.path;
            let _caller = state
                .authenticate_tenant(&req.raw().headers, tenant)
                .await?;
            let detail = state
                .depot
                .deployment_get(tenant, *version)
                .await
                .map_err(internal)?
                .ok_or_else(|| {
                    problem(
                        StatusCode::NOT_FOUND,
                        "deployment-not-found",
                        "deployment not found",
                    )
                })?;
            Ok(Responses::new(detail))
        }
    })
}

fn get_deployment_config(state: Arc<ApiState>) -> Handled<Deployments> {
    GET_DEPLOYMENT_CONFIG.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let DeploymentPath { tenant, version } = &req.path;
            let _caller = state
                .authenticate_tenant(&req.raw().headers, tenant)
                .await?;
            let config = state
                .active_config(tenant, *version)
                .await
                .map_err(internal)?
                .ok_or_else(|| {
                    problem(
                        StatusCode::NOT_FOUND,
                        "deployment-not-found",
                        "deployment configuration not found",
                    )
                })?;
            Ok(Responses::new(config))
        }
    })
}

fn approve_deployment(state: Arc<ApiState>) -> Handled<Deployments> {
    APPROVE_DEPLOYMENT.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let DeploymentPath { tenant, version } = &req.path;
            let caller = state
                .authenticate_tenant(&req.raw().headers, tenant)
                .await?;
            if !caller.is_account() {
                return Err(problem(
                    StatusCode::FORBIDDEN,
                    "approval-requires-account",
                    "approving a deployment requires a signed-in account",
                ));
            }
            let ApproveDeploymentRequest { force } = req.payload;
            match state
                .depot
                .deployment_approve(tenant, *version, force.unwrap_or(false), &caller.actor())
                .await
                .map_err(internal)?
            {
                DeploymentApprove::Approved(deployment) => {
                    if let Ok(Some(config)) = state.active_config(tenant, deployment.version).await
                        && let Err(error) = sync_tenant_domain(&state, tenant, &config).await
                    {
                        eprintln!("could not update tenant domain: {error}");
                    }
                    Ok(Responses::new(deployment))
                }
                DeploymentApprove::NotFound => Err(problem(
                    StatusCode::NOT_FOUND,
                    "deployment-not-found",
                    "deployment not found",
                )),
                DeploymentApprove::NotPending => Err(problem(
                    StatusCode::CONFLICT,
                    "not-pending",
                    "the deployment has already been approved",
                )),
                DeploymentApprove::StaleBase { base, active } => Err(problem(
                    StatusCode::CONFLICT,
                    "stale-base",
                    format!(
                        "the active deployment changed since this one was created (base {}, active {})",
                        base.map(|v| v.to_string()).unwrap_or_else(|| "none".to_owned()),
                        active
                            .map(|v| v.to_string())
                            .unwrap_or_else(|| "none".to_owned())
                    ),
                )),
            }
        }
    })
}

fn promote_deployment(state: Arc<ApiState>) -> Handled<Deployments> {
    PROMOTE_DEPLOYMENT.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let DeploymentPath { tenant, version } = &req.path;
            let caller = state
                .authenticate_tenant(&req.raw().headers, tenant)
                .await?;
            if !caller.is_account() {
                return Err(problem(
                    StatusCode::FORBIDDEN,
                    "approval-requires-account",
                    "promoting a deployment requires a signed-in account",
                ));
            }
            match state
                .depot
                .deployment_promote(tenant, *version)
                .await
                .map_err(internal)?
            {
                DeploymentPromote::Promoted(deployment) => {
                    if let Ok(Some(config)) = state.active_config(tenant, deployment.version).await
                        && let Err(error) = sync_tenant_domain(&state, tenant, &config).await
                    {
                        eprintln!("could not update tenant domain: {error}");
                    }
                    Ok(Responses::new(deployment))
                }
                DeploymentPromote::NotFound => Err(problem(
                    StatusCode::NOT_FOUND,
                    "deployment-not-found",
                    "deployment not found",
                )),
                DeploymentPromote::NotApproved => Err(problem(
                    StatusCode::CONFLICT,
                    "not-approved",
                    "only approved deployments can be promoted",
                )),
            }
        }
    })
}

fn redeploy_deployment(state: Arc<ApiState>) -> Handled<Deployments> {
    REDEPLOY_DEPLOYMENT.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let DeploymentPath { tenant, version } = &req.path;
            let caller = state
                .authenticate_tenant(&req.raw().headers, tenant)
                .await?;
            let RedeployDeploymentRequest { message } = req.payload;

            let Some(sha) = state
                .depot
                .deployment_config(tenant, *version)
                .await
                .map_err(internal)?
            else {
                return Err(problem(
                    StatusCode::NOT_FOUND,
                    "deployment-not-found",
                    "deployment not found",
                ));
            };
            let Some(detail) = state
                .depot
                .deployment_get(tenant, *version)
                .await
                .map_err(internal)?
            else {
                return Err(problem(
                    StatusCode::NOT_FOUND,
                    "deployment-not-found",
                    "deployment not found",
                ));
            };

            let key = config_key(tenant, &sha);
            let Some(bytes) = state.storage.get(&key).await.map_err(internal)? else {
                return Err(internal("deployment configuration blob is missing"));
            };
            let config: ResolvedConfig = serde_json::from_slice(&bytes)
                .map_err(|error| internal(format!("stored configuration is invalid: {error}")))?;
            let collected = collect_config(&config);
            if !collected.issues.is_empty() {
                return Err(invalid_config(collected.issues));
            }
            let prepared = match prepare_android_compilation(&state, tenant, &config).await {
                Ok(prepared) => prepared,
                Err(issues) => return Err(invalid_config(issues)),
            };

            let actor = caller.actor();
            let result = state
                .depot
                .deployment_create(
                    tenant,
                    NewDeployment {
                        config: sha,
                        message,
                        secrets: detail.secrets,
                        files: detail.files.into_iter().map(|f| f.sha256).collect(),
                        accounts: collected.accounts,
                    },
                    &actor,
                )
                .await
                .map_err(internal)?;
            match result {
                DeploymentCreate::Created(deployment) => {
                    store_android_compilation(&state, tenant, deployment.version, &prepared)
                        .await
                        .map_err(internal)?;
                    Ok(Responses::new(deployment))
                }
                DeploymentCreate::TenantNotFound => Err(tenant_not_found()),
                DeploymentCreate::MissingSecrets(missing) => {
                    let list = missing
                        .iter()
                        .map(|name| name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    let issues = missing
                        .iter()
                        .map(|name| Issue {
                            code: "missing-secret".to_owned(),
                            pointer: String::new(),
                            message: format!("secret '{name}' does not exist"),
                        })
                        .collect();
                    Err(crate::auth::problem_with(
                        mttx_api::Problem::new(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "missing-secrets",
                            format!("the deployment references missing secrets: {list}"),
                        )
                        .with_issues(issues),
                        &[],
                    ))
                }
                DeploymentCreate::MissingFiles(missing) => {
                    let issues = missing
                        .iter()
                        .map(|sha| Issue {
                            code: "missing-file".to_owned(),
                            pointer: String::new(),
                            message: format!("file {sha} has not been uploaded"),
                        })
                        .collect();
                    Err(crate::auth::problem_with(
                        mttx_api::Problem::new(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "missing-files",
                            "the deployment references missing files",
                        )
                        .with_issues(issues),
                        &[],
                    ))
                }
            }
        }
    })
}
