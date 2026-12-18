//! Deployment handlers.

use std::collections::BTreeSet;
use std::sync::Arc;

use mttx_api::{
    APPROVE_DEPLOYMENT, CREATE_DEPLOYMENT, CreateDeploymentRequest, DeploymentList, DeploymentPath,
    Deployments, DeploymentsApprove, DeploymentsPromote, DeploymentsRead, DeploymentsWrite,
    GET_DEPLOYMENT, GET_DEPLOYMENT_CONFIG, Issue, LIST_DEPLOYMENTS, ListDeploymentsQuery,
    PROMOTE_DEPLOYMENT, TenantCaller,
};
use mttx_config_schema::{PolicyEntry, ResolvedConfig};
use mttx_depot::{DeploymentApprove, DeploymentCreate, DeploymentPromote, NewDeployment, Page};
use mttx_domain::{DeploymentVersion, Email, FileInfo, SecretName, SecretRef, Sha256, TenantId};
use ruse::{Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;
use serde_json::Value;

use crate::android_deploy::{
    prepare_android_compilation, store_android_compilation, sync_tenant_domain,
};
use crate::apple_deploy::{prepare_apple_compilation, store_apple_compilation};
use crate::auth::{
    TenantScopeLayer, internal, invalid_config, issues_problem, problem, tenant_not_found,
};
use crate::http_util::{issue, with_state};
use crate::state::{ApiState, config_key, file_key};

pub fn deployments(state: Arc<ApiState>) -> Group<Deployments> {
    Group::<Deployments>::new() .annotate(OpenAPI::Description(
            "Create, approve and promote deployments: immutable snapshots of a tenant's configuration, files and secrets.",
        )) .with(create_deployment(Arc::clone(&state)))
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

impl Collected {
    fn error(&mut self, code: &'static str, pointer: String, message: impl Into<String>) {
        self.issues.push(issue(code, pointer, message));
    }
}

fn collect_config(config: &ResolvedConfig) -> Collected {
    let mut collected = Collected {
        secrets: Vec::new(),
        files: Vec::new(),
        accounts: Vec::new(),
        issues: Vec::new(),
    };
    let Ok(value) = serde_json::to_value(config) else {
        collected.error(
            "invalid-config",
            String::new(),
            "configuration could not be serialized",
        );
        return collected;
    };
    walk_value(&value, String::new(), &mut collected);

    // Accounts must be literal emails because the server cannot decrypt secrets
    // to populate tenant access.
    if let Some(Value::Array(accounts)) = value.get("accounts") {
        let mut seen = BTreeSet::new();
        for (index, account) in accounts.iter().enumerate() {
            let pointer = format!("/accounts/{index}");
            let Some(object) = account.as_object() else {
                collected.error(
                    "invalid-account",
                    pointer,
                    "account entries must be objects",
                );
                continue;
            };
            match object.get("email") {
                Some(Value::String(email)) => match Email::parse(email) {
                    Ok(email) => {
                        if seen.insert(email.clone()) {
                            collected.accounts.push(email);
                        }
                    }
                    Err(error) => collected.error(
                        "invalid-account",
                        format!("{pointer}/email"),
                        error.to_string(),
                    ),
                },
                Some(Value::Object(map)) if map.contains_key("$secret") => collected.error(
                    "invalid-account",
                    format!("{pointer}/email"),
                    "account emails must be literal values, not secret references",
                ),
                _ => collected.error(
                    "invalid-account",
                    format!("{pointer}/email"),
                    "each account needs an email address",
                ),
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
                    collected.error(
                        "invalid-secret",
                        format!("{pointer}/$secret"),
                        "$secret must be a string",
                    );
                    return;
                };
                let name = match SecretName::parse(name) {
                    Ok(name) => name,
                    Err(error) => {
                        collected.error(
                            "invalid-secret",
                            format!("{pointer}/$secret"),
                            error.to_string(),
                        );
                        return;
                    }
                };
                let version = match map.get("version").and_then(Value::as_u64) {
                    Some(version) if version >= 1 && version <= u64::from(u32::MAX) => {
                        version as u32
                    }
                    Some(_) => {
                        collected.error(
                            "invalid-secret",
                            format!("{pointer}/version"),
                            "secret version must be a positive integer",
                        );
                        return;
                    }
                    None => {
                        collected.error(
                            "secret-version-required",
                            pointer.clone(),
                            format!("secret '{name}' must name a version"),
                        );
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
                    _ => collected.error(
                        "invalid-file",
                        format!("{pointer}/$file"),
                        "file reference is missing a valid sha256 or size",
                    ),
                }
                return;
            }
            for (key, child) in map {
                walk_value(
                    child,
                    format!("{pointer}/{}", escape_pointer(key)),
                    collected,
                );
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
        (id != tenant).then(|| {
            issue(
                "tenant-mismatch",
                "/tenant/id",
                format!("configuration is for tenant {id}, not {tenant}"),
            )
        })
    })
}

fn validate_config_shape(config: &ResolvedConfig) -> Option<Issue> {
    config.tenant.name.trim().is_empty().then(|| {
        issue(
            "missing-name",
            "/tenant/name",
            "tenant name must not be empty",
        )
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
        .map_err(internal)?;
    let mut unresolved = Vec::new();
    for file in files {
        if !missing.contains(&file.sha256) {
            continue;
        }
        let head = state
            .storage
            .head(&file_key(tenant, &file.sha256))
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
    CREATE_DEPLOYMENT.handle_with((layer,), with_state!(state, |state, req| {
        let caller: &TenantCaller<DeploymentsWrite> = req.provided.get();
        let actor = caller.actor();
        let tenant = req.path.tenant.clone();
        let origin = state.base_url(&req.raw().headers);
        let CreateDeploymentRequest { config, message } = req.payload;

        let mut issues = Vec::new();
        issues.extend(validate_tenant_id(&config, &tenant));
        issues.extend(validate_config_shape(&config));
        let collected = collect_config(&config);
        issues.extend(collected.issues); if !issues.is_empty() {
            return Err(invalid_config(issues)); }

        // Check secrets: every reference must point at the latest live version.
        let existing_secrets = state.depot.secret_list(&tenant, false).await.map_err(internal)?;
        let mut secret_issues = Vec::new();
        for (reference, pointer) in &collected.secrets {
            let Some(info) = existing_secrets.iter().find(|secret| secret.name == reference.name) else {
                secret_issues.push(issue("missing-secret", pointer.clone(),
                    format!("secret '{}' does not exist", reference.name)));
                continue; };
            if info.latest_version != reference.version {
                secret_issues.push(issue("stale-secret", pointer.clone(), format!(
                    "secret '{}' is referenced at version {}, but the latest live version is {}",
                    reference.name, reference.version, info.latest_version)));
            } } if !secret_issues.is_empty() {
            return Err(issues_problem(StatusCode::UNPROCESSABLE_ENTITY, "invalid-secrets",
                "every secret reference must name the latest live version of an existing secret", secret_issues));
        }

        // Apple management needs an APNs certificate, imported with `mttx apple apns`.
        if config.policies.iter().any(|entry| matches!(entry, PolicyEntry::Apple(_)))
            || config.tenant.apple.as_ref().and_then(|apple| apple.enrollment.as_ref()).is_some()
        {
            let message = match crate::apple_push::active_credentials(&state, &tenant).await {
                Ok(Some(_)) => None,
                Ok(None) => Some("Apple policies and enrollment need an APNs certificate; run `mttx apple apns setup`".to_owned()),
                Err(error) => Some(format!(
                    "the APNs certificate is unusable: {error}; run `mttx apple apns setup` to renew it")),
            }; if let Some(message) = message {
                return Err(issues_problem(StatusCode::UNPROCESSABLE_ENTITY, "missing-apns", message.clone(),
                    vec![issue("missing-apns", "/tenant/apple", message)]));
            } }

        // Check files.
        let unresolved = ensure_files_present(&state, &tenant, &collected.files).await?;
        if !unresolved.is_empty() {
            let issues = unresolved.iter().map(|file| issue("missing-file", "",
                format!("file {} ({} bytes) has not been uploaded", file.sha256, file.size))).collect();
            let list = unresolved.iter().map(|file| file.sha256.to_string()).collect::<Vec<_>>().join(", ");
            return Err(issues_problem(StatusCode::UNPROCESSABLE_ENTITY, "missing-files",
                format!("the configuration references missing files: {list}"), issues));
        }

        let prepared = match prepare_android_compilation(&state, &tenant, &config).await {
            Ok(prepared) => prepared, Err(issues) => return Err(invalid_config(issues)),
        };
        let prepared_apple = match prepare_apple_compilation(&state, &tenant, &config, &origin).await {
            Ok(prepared) => prepared, Err(issues) => return Err(invalid_config(issues)),
        };

        let config_bytes = serde_json::to_vec(&config)
            .map_err(|error| internal(format!("encode configuration: {error}")))?;
        let sha = Sha256::from_bytes(&config_bytes);
        state.storage.put(&config_key(&tenant, &sha), &config_bytes).await
            .map_err(|error| internal(format!("store configuration: {error}")))?;

        let secrets = collected.secrets.into_iter().map(|(reference, _)| reference).collect();
        let files = collected.files.into_iter().map(|file| file.sha256).collect();
        let result = state.depot.deployment_create(&tenant, NewDeployment {
            config: sha, message, secrets, files, accounts: collected.accounts, warnings: Vec::new(),
        }, &actor).await.map_err(internal)?;

        match result { DeploymentCreate::Created(deployment) => {
                store_android_compilation(&state, &tenant, deployment.version, &prepared).await
                    .map_err(internal)?;
                store_apple_compilation(&state, &tenant, deployment.version, &prepared_apple).await
                    .map_err(internal)?;
                Ok(Responses::new(deployment)) }
            DeploymentCreate::TenantNotFound => Err(tenant_not_found()),
            DeploymentCreate::MissingSecrets(missing) => Err(issues_problem(
                StatusCode::UNPROCESSABLE_ENTITY, "missing-secrets", "the configuration references missing secrets",
                missing.iter().map(|reference| issue("missing-secret", "",
                    format!("secret '{reference}' does not exist"))).collect())),
            DeploymentCreate::StaleSecrets(stale) => Err(issues_problem(
                StatusCode::UNPROCESSABLE_ENTITY, "stale-secrets",
                "the configuration references superseded secret versions",
                stale.iter().map(|reference| issue("stale-secret", "",
                    format!("secret '{reference}' is not the latest live version"))).collect())),
            DeploymentCreate::MissingFiles(missing) => Err(issues_problem(
                StatusCode::UNPROCESSABLE_ENTITY, "missing-files", "the configuration references missing files",
                missing.iter().map(|sha| issue("missing-file", "", format!("file {sha} has not been uploaded")))
                    .collect())), } }))
}

fn list_deployments(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantScopeLayer::<DeploymentsRead>::new(&state);
    LIST_DEPLOYMENTS.handle_with(
        (layer,),
        with_state!(state, |state, req| {
            let ListDeploymentsQuery { limit, cursor } = req.query;
            let page = state
                .depot
                .deployment_list(
                    &req.path.tenant,
                    Page {
                        limit: limit.unwrap_or(20).clamp(1, 100),
                        cursor,
                    },
                )
                .await
                .map_err(internal)?;
            Ok(Responses::new(DeploymentList {
                items: page.items,
                active: page.active,
                next_cursor: page.next_cursor,
            }))
        }),
    )
}

fn get_deployment(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantScopeLayer::<DeploymentsRead>::new(&state);
    GET_DEPLOYMENT.handle_with(
        (layer,),
        with_state!(state, |state, req| {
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
        }),
    )
}

fn get_deployment_config(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantScopeLayer::<DeploymentsRead>::new(&state);
    GET_DEPLOYMENT_CONFIG.handle_with(
        (layer,),
        with_state!(state, |state, req| {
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
        }),
    )
}

async fn after_activation(state: &Arc<ApiState>, tenant: &TenantId, version: DeploymentVersion) {
    if let Ok(Some(config)) = state.active_config(tenant, version).await
        && let Err(error) = sync_tenant_domain(state, tenant, &config).await
    {
        eprintln!("could not update tenant domain: {error}");
    }
    let push_state = Arc::clone(state);
    let push_tenant = tenant.clone();
    tokio::spawn(async move {
        crate::apple_push::push_all(push_state, push_tenant).await;
    });
}

fn approve_deployment(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantScopeLayer::<DeploymentsApprove>::new(&state);
    APPROVE_DEPLOYMENT.handle_with(
        (layer,),
        with_state!(state, |state, req| {
            let caller: &TenantCaller<DeploymentsApprove> = req.provided.get();
            let DeploymentPath { tenant, version } = &req.path;
            let force = req.payload.force.unwrap_or(false);
            match state
                .depot
                .deployment_approve(tenant, *version, force, &caller.actor())
                .await
                .map_err(internal)?
            {
                DeploymentApprove::Approved(deployment) => {
                    after_activation(&state, tenant, deployment.version).await;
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
                DeploymentApprove::Warnings(warnings) => Err(issues_problem(
                    StatusCode::CONFLICT,
                    "unacknowledged-warnings",
                    "approving this deployment requires force to acknowledge its warnings",
                    warnings,
                )),
            }
        }),
    )
}

fn promote_deployment(state: Arc<ApiState>) -> Handled<Deployments> {
    let layer = TenantScopeLayer::<DeploymentsPromote>::new(&state);
    PROMOTE_DEPLOYMENT.handle_with(
        (layer,),
        with_state!(state, |state, req| {
            let DeploymentPath { tenant, version } = &req.path;
            match state
                .depot
                .deployment_promote(tenant, *version)
                .await
                .map_err(internal)?
            {
                DeploymentPromote::Promoted(deployment) => {
                    after_activation(&state, tenant, deployment.version).await;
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
        }),
    )
}
