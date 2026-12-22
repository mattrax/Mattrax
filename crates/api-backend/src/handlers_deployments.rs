use std::collections::BTreeSet;
use std::sync::Arc;

use mttx_api::{
    APPROVE_DEPLOYMENT, ApproveDeploymentRequest, CREATE_DEPLOYMENT, CreateDeploymentRequest,
    DeploymentList, DeploymentPath, Deployments, DeploymentsApprove, DeploymentsPromote,
    DeploymentsRead, DeploymentsWrite, GET_DEPLOYMENT, GET_DEPLOYMENT_CONFIG, Issue,
    LIST_DEPLOYMENTS, ListDeploymentsQuery, PROMOTE_DEPLOYMENT, TenantCaller,
};
use mttx_config_schema::{PolicyEntry, ResolvedConfig};
use mttx_depot::{DeploymentApprove, DeploymentCreate, DeploymentPromote, NewDeployment, Page};
use mttx_domain::{
    Actor, DeploymentStatus, Email, FileInfo, SecretName, SecretRef, Sha256, TenantId,
};
use ruse::{Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;
use serde_json::Value;

use crate::android_deploy::{
    prepare_android_compilation, store_android_compilation, sync_tenant_domain,
};
use crate::apple_deploy::{prepare_apple_compilation, store_apple_compilation};
use crate::auth::{TenantScopeLayer, internal, invalid_config, problem, tenant_not_found};
use crate::http_util::OrInternal as _;
use crate::state::{ApiState, config_key, file_key};

pub fn deployments(state: Arc<ApiState>) -> Group<Deployments> {
    Group::<Deployments>::new()
        .annotate(OpenAPI::Description(
            "Create, approve and promote deployments: immutable snapshots of a tenant's configuration, files and secrets.",
        ))
        .with(create_deployment(Arc::clone(&state)))
        .with(list_deployments(Arc::clone(&state)))
        .with(get_deployment(Arc::clone(&state)))
        .with(get_deployment_config(Arc::clone(&state)))
        .with(approve_deployment(Arc::clone(&state)))
        .with(promote_deployment(state))
}

struct Collected {
    secrets: Vec<(SecretRef, String)>,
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

/// Warnings for changes an approver should look at closely: losing
/// administrators, or changing what GitHub Actions may do.
fn change_warnings(
    active: &ResolvedConfig,
    config: &ResolvedConfig,
    accounts: &[Email],
) -> Vec<Issue> {
    let mut warnings = Vec::new();
    let removed: Vec<String> = config_accounts(active)
        .filter(|email| !accounts.contains(email))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|email| email.to_string())
        .collect();
    if !removed.is_empty() {
        warnings.push(Issue {
            code: "accounts-removed".to_owned(),
            pointer: "/accounts".to_owned(),
            message: format!(
                "this deployment removes {} from accounts, so they lose access to the tenant",
                removed.join(", ")
            ),
        });
    }
    if active.tenant.ci != config.tenant.ci {
        warnings.push(Issue {
            code: "ci-changed".to_owned(),
            pointer: "/tenant/ci".to_owned(),
            message: "this deployment changes which GitHub Actions workflows can use the tenant, or what they can do".to_owned(),
        });
    }
    warnings
}

fn config_accounts(config: &ResolvedConfig) -> impl Iterator<Item = Email> {
    config.accounts.iter().filter_map(|account| {
        account
            .email
            .as_plain()
            .and_then(|value| Email::parse(value).ok())
    })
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

async fn ensure_files_present<L: ruse::ResponseSet>(
    state: &ApiState,
    tenant: &TenantId,
    files: &[FileInfo],
) -> Result<Vec<FileInfo>, ruse::Errors<L>> {
    let hashes: Vec<Sha256> = files.iter().map(|file| file.sha256.clone()).collect();
    let missing = state
        .depot
        .missing_files(tenant, &hashes)
        .await
        .or_internal()?;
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
            state.depot.file_record(tenant, file).await.or_internal()?;
        } else {
            unresolved.push(file.clone());
        }
    }
    Ok(unresolved)
}

fn create_deployment(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantScopeLayer::<DeploymentsWrite>::new(&state);
    CREATE_DEPLOYMENT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &TenantCaller<DeploymentsWrite> = req.provided.get();
            let actor = caller.actor();
            let tenant = req.path.tenant.clone();
            let origin = state.base_url();
            let CreateDeploymentRequest { config, message } = req.payload;

            let mut issues = Vec::new();
            if let Some(issue) = validate_tenant_id(&config, &tenant) {
                issues.push(issue);
            }
            issues.extend(config.validate().into_iter().map(Issue::from));
            let collected = collect_config(&config);
            issues.extend(collected.issues);
            if !issues.is_empty() {
                return Err(invalid_config(issues));
            }

            if matches!(actor, Actor::Github { .. })
                && !crate::oidc::github_can_create_deployments(&actor, &config)
            {
                return Err(problem(
                    StatusCode::CONFLICT,
                    "github-access-removed",
                    format!(
                        "this deployment changes `tenant.ci` so that {actor} could no longer create deployments; an administrator must create it instead"
                    ),
                ));
            }

            let active = state
                .active_config_and_version(&tenant)
                .await
                .map_err(|error| internal(format!("load active configuration: {error}")))?;
            let warnings = active
                .map(|(active, _)| change_warnings(&active.config, &config, &collected.accounts))
                .unwrap_or_default();

            // Check secrets: every reference must point at the latest live version.
            let existing_secrets = state
                .depot
                .secret_list(&tenant, false)
                .await
                .or_internal()?;
            let mut secret_issues = Vec::new();
            for (reference, pointer) in &collected.secrets {
                let Some(info) = existing_secrets
                    .iter()
                    .find(|secret| secret.name == reference.name)
                else {
                    secret_issues.push(Issue {
                        code: "missing-secret".to_owned(),
                        pointer: pointer.clone(),
                        message: format!("secret '{}' does not exist", reference.name),
                    });
                    continue;
                };
                if info.latest_version != reference.version {
                    secret_issues.push(Issue {
                        code: "stale-secret".to_owned(),
                        pointer: pointer.clone(),
                        message: format!(
                            "secret '{}' is referenced at version {}, but the latest live version is {}",
                            reference.name, reference.version, info.latest_version
                        ),
                    });
                }
            }
            if !secret_issues.is_empty() {
                return Err(crate::auth::problem_with(
                    mttx_api::Problem::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "invalid-secrets",
                        "every secret reference must name the latest live version of an existing secret",
                    )
                    .with_issues(secret_issues),
                    &[],
                ));
            }

            // Apple management needs an APNs certificate, imported with `mttx apple apns`.
            let has_apple_policy = config
                .policies
                .iter()
                .any(|entry| matches!(entry, PolicyEntry::Apple(_)));
            let has_apple_enrollment = config
                .tenant
                .apple
                .as_ref()
                .and_then(|apple| apple.enrollment.as_ref())
                .is_some();
            if has_apple_policy || has_apple_enrollment {
                let message = match crate::apple_push::active_credentials(&state, &tenant).await {
                    Ok(Some(_)) => None,
                    Ok(None) => Some("Apple policies and enrollment need an APNs certificate; run `mttx apple apns setup`".to_owned()),
                    Err(error) => Some(format!("the APNs certificate is unusable: {error}; run `mttx apple apns setup` to renew it")),
                };
                if let Some(message) = message {
                    return Err(crate::auth::problem_with(
                        mttx_api::Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "missing-apns", message.clone())
                            .with_issues(vec![Issue {
                                code: "missing-apns".to_owned(),
                                pointer: "/tenant/apple".to_owned(),
                                message,
                            }]),
                        &[],
                    ));
                }
            }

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
            let prepared_apple = match prepare_apple_compilation(&state, &tenant, &config, origin).await {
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

            let secrets: Vec<SecretRef> = collected
                .secrets
                .into_iter()
                .map(|(reference, _)| reference)
                .collect();
            let files: Vec<Sha256> = collected
                .files
                .into_iter()
                .map(|file| file.sha256)
                .collect();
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
                        warnings,
                    },
                    &actor,
                )
                .await
                .or_internal()?;

            match result {
                DeploymentCreate::Created(deployment) => {
                    store_android_compilation(&state, &tenant, deployment.version, &prepared)
                        .await
                        .or_internal()?;
                    store_apple_compilation(&state, &tenant, deployment.version, &prepared_apple)
                        .await
                        .or_internal()?;
                    Ok(Responses::new(deployment))
                }
                DeploymentCreate::TenantNotFound => Err(tenant_not_found()),
                DeploymentCreate::MissingSecrets(missing) => {
                    let issues = missing
                        .iter()
                        .map(|reference| Issue {
                            code: "missing-secret".to_owned(),
                            pointer: String::new(),
                            message: format!("secret '{reference}' does not exist"),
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
                DeploymentCreate::StaleSecrets(stale) => {
                    let issues = stale
                        .iter()
                        .map(|reference| Issue {
                            code: "stale-secret".to_owned(),
                            pointer: String::new(),
                            message: format!(
                                "secret '{reference}' is not the latest live version"
                            ),
                        })
                        .collect();
                    Err(crate::auth::problem_with(
                        mttx_api::Problem::new(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "stale-secrets",
                            "the configuration references superseded secret versions",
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
    let layer = TenantScopeLayer::<DeploymentsRead>::new(&state);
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
                active: page.active,
                next_cursor: page.next_cursor,
            }))
        }
    })
}

fn get_deployment(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantScopeLayer::<DeploymentsRead>::new(&state);
    GET_DEPLOYMENT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let DeploymentPath { tenant, version } = &req.path;
            let detail = state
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
            Ok(Responses::new(detail))
        }
    })
}

fn get_deployment_config(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantScopeLayer::<DeploymentsRead>::new(&state);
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
            Ok(Responses::new(config.config.clone()))
        }
    })
}

async fn sync_discovery(
    state: &ApiState,
    tenant: &TenantId,
    config: &ResolvedConfig,
) -> Result<(), ruse::Errors<()>> {
    sync_tenant_domain(state, tenant, config)
        .await
        .map_err(|error| internal(format!("could not update the tenant domain: {error}")))?;
    crate::sso::sync_sso_domains(state, tenant, config)
        .await
        .map_err(|error| internal(format!("could not update the tenant SSO domains: {error}")))?;
    Ok(())
}

fn approve_deployment(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantScopeLayer::<DeploymentsApprove>::new(&state);
    APPROVE_DEPLOYMENT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &TenantCaller<DeploymentsApprove> = req.provided.get();
            let actor = caller.actor();
            let DeploymentPath { tenant, version } = &req.path;
            let ApproveDeploymentRequest { force } = req.payload;
            let config =
                ensure_actor_kept(&state, tenant, *version, DeploymentStatus::Pending, &actor)
                    .await?;
            match state
                .depot
                .deployment_approve(tenant, *version, force.unwrap_or(false), &actor)
                .await
                .or_internal()?
            {
                DeploymentApprove::Approved(deployment) => {
                    sync_discovery(&state, tenant, &config).await?;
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
                DeploymentApprove::NotPending => Err(problem(
                    StatusCode::CONFLICT,
                    "not-pending",
                    "the deployment has already been approved",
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
            }
        }
    })
}

/// Refuse to activate a deployment that would remove the account activating
/// it, and return the configuration it activates. Anything unexpected, such as
/// a configuration that can't be loaded, is refused too.
async fn ensure_actor_kept(
    state: &ApiState,
    tenant: &TenantId,
    version: mttx_domain::DeploymentVersion,
    activates_from: DeploymentStatus,
    actor: &Actor,
) -> Result<ResolvedConfig, ruse::Errors<()>> {
    let Actor::Account { email } = actor else {
        return Err(problem(
            StatusCode::FORBIDDEN,
            "account-required",
            "only an account can approve or promote deployments",
        ));
    };
    let detail = state
        .depot
        .deployment_get(tenant, version)
        .await
        .or_internal()?
        .ok_or_else(|| {
            problem(
                StatusCode::NOT_FOUND,
                "deployment-not-found",
                "deployment not found",
            )
        })?;
    if detail.deployment.status != activates_from {
        return Err(match activates_from {
            DeploymentStatus::Pending => problem(
                StatusCode::CONFLICT,
                "not-pending",
                "the deployment has already been approved",
            ),
            DeploymentStatus::Approved => problem(
                StatusCode::CONFLICT,
                "not-approved",
                "only approved deployments can be promoted",
            ),
        });
    }
    let config = state
        .active_config(tenant, version)
        .await
        .or_internal()?
        .ok_or_else(|| internal("the deployment's configuration could not be loaded"))?;
    if config_accounts(&config.config).any(|account| &account == email) {
        Ok(config.config.clone())
    } else {
        Err(problem(
            StatusCode::CONFLICT,
            "approver-removed",
            format!(
                "this deployment removes {email} from accounts, so it would remove your own access; add your account back, or ask another administrator to approve it"
            ),
        ))
    }
}

fn promote_deployment(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantScopeLayer::<DeploymentsPromote>::new(&state);
    PROMOTE_DEPLOYMENT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &TenantCaller<DeploymentsPromote> = req.provided.get();
            let actor = caller.actor();
            let DeploymentPath { tenant, version } = &req.path;
            let config =
                ensure_actor_kept(&state, tenant, *version, DeploymentStatus::Approved, &actor)
                    .await?;
            match state
                .depot
                .deployment_promote(tenant, *version)
                .await
                .or_internal()?
            {
                DeploymentPromote::Promoted(deployment) => {
                    sync_discovery(&state, tenant, &config).await?;
                    let push_state = Arc::clone(&state);
                    let push_tenant = tenant.clone();
                    state.spawn(async move {
                        crate::apple_push::push_all(push_state, push_tenant).await;
                    });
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
