//! Deployment handlers.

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
use mttx_domain::{Email, FileInfo, SecretName, SecretRef, Sha256, TenantId};
use ruse::{Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;
use serde_json::Value;

use crate::android_deploy::{
    prepare_android_compilation, store_android_compilation, sync_tenant_domain,
};
use crate::apple_deploy::{prepare_apple_compilation, store_apple_compilation};
use crate::auth::{TenantScopeLayer, internal, invalid_config, problem, tenant_not_found};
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
            if map.len() == 1 {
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

async fn ensure_files_present<L>(
    state: &ApiState,
    tenant: &TenantId,
    files: &[FileInfo],
) -> Result<Vec<FileInfo>, ruse::Errors<L>> {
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
    let layer = TenantScopeLayer::<DeploymentsWrite>::new(&state);
    CREATE_DEPLOYMENT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &TenantCaller<DeploymentsWrite> = req.provided.get();
            let actor = caller.actor();
            let tenant = req.path.tenant.clone();
            let origin = state.base_url(&req.raw().headers);
            let CreateDeploymentRequest {
                config,
                message,
                allow_topic_change,
            } = req.payload;
            let allow_topic_change = allow_topic_change.unwrap_or(false);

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

            // Check secrets: every reference must point at the latest live version.
            let existing_secrets = state
                .depot
                .secret_list(&tenant, false)
                .await
                .map_err(internal)?;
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

            // Validate Apple APNs settings when Apple management is used.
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
                match config
                    .tenant
                    .apple
                    .as_ref()
                    .and_then(|apple| apple.apns.as_ref())
                {
                    None => {
                        return Err(crate::auth::problem_with(
                            mttx_api::Problem::new(
                                StatusCode::UNPROCESSABLE_ENTITY,
                                "missing-apns",
                                "Apple policies and enrollment require tenant.apple.apns",
                            )
                            .with_issues(vec![Issue {
                                code: "missing-apns".to_owned(),
                                pointer: "/tenant/apple/apns".to_owned(),
                                message: "add an apns block with certificate and private_key secrets"
                                    .to_owned(),
                            }]),
                            &[],
                        ));
                    }
                    Some(apns) => {
                        let cert_ref = apns.certificate.to_domain();
                        let key_ref = apns.private_key.to_domain();
                        let mut apns_issues = Vec::new();
                        let cert_env = state
                            .depot
                            .secret_version_get(&tenant, &cert_ref.name, cert_ref.version)
                            .await
                            .map_err(internal)?;
                        let key_env = state
                            .depot
                            .secret_version_get(&tenant, &key_ref.name, key_ref.version)
                            .await
                            .map_err(internal)?;
                        let (Some(cert_env), Some(key_env)) = (cert_env, key_env) else {
                            return Err(crate::auth::problem_with(
                                mttx_api::Problem::new(
                                    StatusCode::UNPROCESSABLE_ENTITY,
                                    "invalid-secrets",
                                    "APNs certificate or private key secret version is missing",
                                ),
                                &[],
                            ));
                        };
                        let cert_pem = state
                            .crypto
                            .decrypt(&tenant, &cert_ref.name, &cert_env)
                            .map_err(|error| internal(format!("decrypt APNs certificate: {error}")))?;
                        let key_pem = state
                            .crypto
                            .decrypt(&tenant, &key_ref.name, &key_env)
                            .map_err(|error| internal(format!("decrypt APNs private key: {error}")))?;
                        match (
                            apple_certs::Certificate::from_pem(&cert_pem),
                            apple_certs::PrivateKey::from_pem(&key_pem),
                        ) {
                            (Ok(cert), Ok(key)) => {
                                let now = mttx_domain::Timestamp::now();
                                match apple_certs::validate_apns_certificate(
                                    cert.to_der(),
                                    &key,
                                    now.unix_timestamp(),
                                ) {
                                    Ok(info) => {
                                        if info.not_after < now.add_days(30).unix_timestamp() {
                                            eprintln!(
                                                "warning: tenant {tenant} APNs certificate expires soon"
                                            );
                                        }
                                        if let Ok(Some(active)) = state.depot.tenant_get(&tenant).await
                                            && let Some(active_version) = active.active_deployment
                                            && let Ok(Some(active_config)) =
                                                state.active_config(&tenant, active_version).await
                                            && let Ok(Some(active_credentials)) =
                                                crate::apple_push::credentials_from_config(
                                                    &state,
                                                    &tenant,
                                                    active_version,
                                                    &active_config,
                                                )
                                                .await
                                            && active_credentials.topic != info.topic
                                            && !allow_topic_change
                                        {
                                            apns_issues.push(Issue {
                                                code: "topic-change".to_owned(),
                                                pointer: "/tenant/apple/apns/certificate".to_owned(),
                                                message: format!(
                                                    "the APNs topic '{}' differs from the active deployment's topic '{}'; pass --allow-topic-change to replace it",
                                                    info.topic, active_credentials.topic
                                                ),
                                            });
                                        }
                                    }
                                    Err(error) => {
                                        apns_issues.push(Issue {
                                            code: "invalid-apns-certificate".to_owned(),
                                            pointer: "/tenant/apple/apns".to_owned(),
                                            message: error.to_string(),
                                        });
                                    }
                                }
                            }
                            (Err(error), _) => apns_issues.push(Issue {
                                code: "invalid-apns-certificate".to_owned(),
                                pointer: "/tenant/apple/apns/certificate".to_owned(),
                                message: format!("invalid APNs certificate: {error}"),
                            }),
                            (_, Err(error)) => apns_issues.push(Issue {
                                code: "invalid-apns-key".to_owned(),
                                pointer: "/tenant/apple/apns/private_key".to_owned(),
                                message: format!("invalid APNs private key: {error}"),
                            }),
                        }
                        if !apns_issues.is_empty() {
                            return Err(invalid_config(apns_issues));
                        }
                    }
                }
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
            let prepared_apple = match prepare_apple_compilation(&state, &tenant, &config, &origin).await {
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
                    store_apple_compilation(&state, &tenant, deployment.version, &prepared_apple)
                        .await
                        .map_err(internal)?;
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
    let layer = TenantScopeLayer::<DeploymentsRead>::new(&state);
    GET_DEPLOYMENT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let DeploymentPath { tenant, version } = &req.path;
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
    let layer = TenantScopeLayer::<DeploymentsRead>::new(&state);
    GET_DEPLOYMENT_CONFIG.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let DeploymentPath { tenant, version } = &req.path;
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
    let layer = TenantScopeLayer::<DeploymentsApprove>::new(&state);
    APPROVE_DEPLOYMENT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &TenantCaller<DeploymentsApprove> = req.provided.get();
            let actor = caller.actor();
            let DeploymentPath { tenant, version } = &req.path;
            let ApproveDeploymentRequest { force } = req.payload;
            match state
                .depot
                .deployment_approve(tenant, *version, force.unwrap_or(false), &actor)
                .await
                .map_err(internal)?
            {
                DeploymentApprove::Approved(deployment) => {
                    if let Ok(Some(config)) = state.active_config(tenant, deployment.version).await
                        && let Err(error) = sync_tenant_domain(&state, tenant, &config).await
                    {
                        eprintln!("could not update tenant domain: {error}");
                    }
                    let push_state = Arc::clone(&state);
                    let push_tenant = tenant.clone();
                    tokio::spawn(async move {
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
    let layer = TenantScopeLayer::<DeploymentsPromote>::new(&state);
    PROMOTE_DEPLOYMENT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let DeploymentPath { tenant, version } = &req.path;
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
                    let push_state = Arc::clone(&state);
                    let push_tenant = tenant.clone();
                    tokio::spawn(async move {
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
