//! Tenant routes: list, create, get, delete and restore.

use std::collections::BTreeMap;
use std::sync::Arc;

use mttx_api::access::{Caller, TenantCaller, TenantsWrite};
use mttx_api::{
    CREATE_TENANT, CreateTenantRequest, CreateTenantResponse, DELETE_TENANT, GET_TENANT, Issue,
    LIST_TENANTS, Problem, RESTORE_TENANT, TenantEntry, TenantList, TenantPath, TenantView,
    Tenants,
};
use mttx_config_schema::{MATTRAX_PROVIDER, PolicyEntry, ResolvedConfig};
use mttx_depot::{NewDeployment, NewTenant, TenantCreate, TenantDelete, TenantRestore};
use mttx_domain::{Actor, DeploymentVersion, Permission, Sha256, Tenant, TenantId};
use ruse::response::Created;
use ruse::{Errors, Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;
use serde_json::json;

use crate::access::{SessionRef, Who};
use crate::android_deploy::{prepare_android_compilation, store_android_compilation};
use crate::auth::{
    PublicLayer, SessionLayer, TenantAdminLayer, TenantPermissionIncludingDeletedLayer,
    TenantPermissionLayer, invalid_config, problem, problem_with, tenant_not_found,
};
use crate::creation::{self, Creator, GrantError, VerifiedGrant};
use crate::handlers_deployments::collect_config;
use crate::http_util::OrInternal as _;
use crate::services;
use crate::sessions;
use crate::state::{ApiState, config_key};

pub fn tenants(state: Arc<ApiState>) -> Group<Tenants> {
    Group::<Tenants>::new()
        .annotate(OpenAPI::Description(
            "Create, list, read, delete and restore tenants.",
        ))
        .with(list_tenants(Arc::clone(&state)))
        .with(create_tenant(Arc::clone(&state)))
        .with(get_tenant(Arc::clone(&state)))
        .with(delete_tenant(Arc::clone(&state)))
        .with(restore_tenant(state))
}

fn list_tenants(state: Arc<ApiState>) -> Handled<Tenants> {
    let layer = SessionLayer::new(&state);
    LIST_TENANTS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &Caller = req.provided.get();
            let deleted = req.query.deleted.unwrap_or(false);
            let session_id = caller.session().ok_or_else(|| {
                problem(
                    StatusCode::UNAUTHORIZED,
                    "session-required",
                    "this endpoint needs a session",
                )
            })?;
            let record = state
                .depot
                .session_get(session_id)
                .await
                .or_internal()?
                .ok_or_else(|| {
                    problem(
                        StatusCode::UNAUTHORIZED,
                        "session-revoked",
                        "this session has ended",
                    )
                })?;
            let identity = sessions::identity_of(&record);
            let who = Who {
                identity: identity.clone(),
                session: Some(SessionRef {
                    id: record.id.clone(),
                    origin: record.origin.clone(),
                    claims_checked_at: record.claims_checked_at,
                }),
            };
            let hashes = crate::access::lookup_hashes(&identity);
            let candidates = state
                .depot
                .tenant_grants_lookup(&hashes)
                .await
                .or_internal()?;
            let mut items = Vec::new();
            for id in candidates {
                let context = state.tenant_context(&id, true).await?;
                if context.tenant.deleted_at.is_some() != deleted {
                    continue;
                }
                if !context.access.accepts(&who, state.now()) {
                    continue;
                }
                let permissions = context.access.permissions(&who);
                if permissions.is_empty() {
                    continue;
                }
                items.push(TenantEntry {
                    tenant: context.tenant,
                    permissions: permission_names(permissions.iter().copied()),
                });
            }
            Ok(Responses::new(TenantList { items }))
        }
    })
}

fn create_tenant(state: Arc<ApiState>) -> Handled<Tenants> {
    CREATE_TENANT.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let CreateTenantRequest {
                tenant_id,
                name,
                grant,
                config,
            } = req.payload;
            if state.tenant_creators.is_off() {
                return Err(problem(
                    StatusCode::FORBIDDEN,
                    "tenant-creation-off",
                    "this server doesn't allow creating tenants: MATTRAX_TENANT_CREATORS is none",
                ));
            }
            let name = name.trim().to_owned();
            if name.is_empty() || name.chars().count() > 200 {
                return Err(problem_with(
                    Problem::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "invalid-tenant",
                        "tenant name must be between 1 and 200 characters",
                    )
                    .with_issues(vec![Issue {
                        code: "invalid-name".to_owned(),
                        pointer: "/name".to_owned(),
                        message: "name must be between 1 and 200 characters".to_owned(),
                    }]),
                    &[],
                ));
            }
            let grant = creation::verify(&state, &grant, &tenant_id)
                .await
                .map_err(|error| match error {
                    GrantError::Unreachable(_) => problem(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "services-unavailable",
                        error.to_string(),
                    ),
                    GrantError::Internal(_) => problem(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "internal",
                        error.to_string(),
                    ),
                    _ => problem(StatusCode::UNAUTHORIZED, "invalid-grant", error.to_string()),
                })?;
            let creator = grant.actor(&state.mattrax_identity().unwrap_or_default());

            if let Some(created_by) = state
                .depot
                .tenant_created_by(&tenant_id)
                .await
                .or_internal()?
            {
                return existing_tenant(&state, &tenant_id, &created_by, &creator).await;
            }

            let config = match (config, grant.creator()) {
                (Some(config), _) => config,
                (None, Creator::Account { subject, .. }) => {
                    account_genesis(&tenant_id, &name, subject).or_internal()?
                }
                (None, Creator::Key { .. }) => {
                    return Err(problem(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "config-required",
                        "a key grant needs the genesis configuration in `config`",
                    ));
                }
            };

            match create_genesis(&state, &grant, &name, config).await? {
                TenantCreated::Created(tenant) => {
                    Ok(Responses::new(CreateTenantResponse { tenant }))
                }
                TenantCreated::Exists { created_by } => {
                    existing_tenant(&state, &tenant_id, &created_by, &creator).await
                }
            }
        }
    })
}

/// A retried creation by the same creator returns the existing tenant,
/// storing the genesis compilation if an earlier attempt stopped before it;
/// anyone else gets a conflict.
async fn existing_tenant(
    state: &ApiState,
    tenant: &TenantId,
    created_by: &Actor,
    creator: &Actor,
) -> Result<Responses<Created<CreateTenantResponse>>, Errors<()>> {
    if !same_requester(created_by, creator) {
        return Err(problem(
            StatusCode::CONFLICT,
            "tenant-id-taken",
            "this tenant ID belongs to another creator",
        ));
    }
    store_missing_genesis_compilation(state, tenant).await?;
    let tenant = state
        .depot
        .tenant_get_any(tenant)
        .await
        .or_internal()?
        .ok_or_else(tenant_not_found)?;
    Ok(Responses::new(CreateTenantResponse { tenant }))
}

/// Compiles and stores the genesis deployment's Android declarations when it
/// has no manifest, which happens when creation stopped after the tenant was
/// committed.
async fn store_missing_genesis_compilation(
    state: &ApiState,
    tenant: &TenantId,
) -> Result<(), Errors<()>> {
    let genesis = DeploymentVersion::new(1).or_internal()?;
    if state
        .depot
        .deployment_manifest_get(tenant, genesis)
        .await
        .or_internal()?
        .is_some()
    {
        return Ok(());
    }
    let Some(sha) = state
        .depot
        .deployment_config(tenant, genesis)
        .await
        .or_internal()?
    else {
        return Ok(());
    };
    let bytes = state
        .storage
        .get(&config_key(tenant, &sha))
        .await
        .or_internal()?
        .ok_or("the genesis configuration is missing from storage")
        .or_internal()?;
    let config: ResolvedConfig = serde_json::from_slice(&bytes).or_internal()?;
    let prepared = prepare_android_compilation(state, tenant, &config)
        .await
        .map_err(invalid_config)?;
    store_android_compilation(state, tenant, genesis, &prepared)
        .await
        .or_internal()
}

/// Two identities are the same person when the provider and subject match. The email can change.
fn same_requester(left: &Actor, right: &Actor) -> bool {
    left.provider == right.provider && left.subject == right.subject
}

/// The genesis a services grant gets by default: its Mattrax account is `administrator`.
fn account_genesis(id: &TenantId, name: &str, subject: &str) -> Result<ResolvedConfig, String> {
    serde_json::from_value(json!({
        "tenant": {
            "id": id.as_str(),
            "name": name,
            "access": [{
                "role": "administrator",
                "provider": MATTRAX_PROVIDER,
                "subject": subject,
            }],
        },
    }))
    .map_err(|error| error.to_string())
}

/// The outcome of creating a tenant's genesis.
pub(crate) enum TenantCreated {
    Created(Tenant),
    Exists { created_by: Actor },
}

/// Creates the tenant a verified grant names, activated with `config` as its
/// genesis deployment. The configuration goes through the same validation and
/// compilation as a deployment, and may reference no secrets or files.
pub(crate) async fn create_genesis(
    state: &ApiState,
    grant: &VerifiedGrant,
    name: &str,
    mut config: ResolvedConfig,
) -> Result<TenantCreated, Errors<()>> {
    let id = grant.tenant();
    let mut issues: Vec<Issue> = Vec::new();
    match &config.tenant.id {
        Some(configured) if configured != id => issues.push(Issue {
            code: "tenant-mismatch".to_owned(),
            pointer: "/tenant/id".to_owned(),
            message: format!("configuration is for tenant {configured}, not {id}"),
        }),
        Some(_) => {}
        None => config.tenant.id = Some(id.clone()),
    }
    issues.extend(
        config
            .validate(&state.server_context())
            .into_iter()
            .filter(|issue| !issue.warning)
            .map(Issue::from),
    );
    let collected = collect_config(&config);
    issues.extend(collected.issues);
    issues.extend(collected.secrets.iter().map(|(reference, pointer)| Issue {
        code: "genesis-secret".to_owned(),
        pointer: pointer.clone(),
        message: format!(
            "the genesis configuration can't reference secret '{}'; deploy it after creating the tenant",
            reference.name
        ),
    }));
    issues.extend(collected.files.iter().map(|file| Issue {
        code: "genesis-file".to_owned(),
        pointer: String::new(),
        message: format!(
            "the genesis configuration can't reference file {}; deploy it after creating the tenant",
            file.sha256
        ),
    }));
    let has_apple = config
        .policies
        .iter()
        .any(|entry| matches!(entry, PolicyEntry::Apple(_)))
        || config
            .tenant
            .apple
            .as_ref()
            .and_then(|apple| apple.enrollment.as_ref())
            .is_some();
    if has_apple {
        issues.push(Issue {
            code: "missing-apns".to_owned(),
            pointer: "/tenant/apple".to_owned(),
            message: "Apple policies and enrollment need an APNs certificate, which a new tenant doesn't have; deploy them after `mttx apple apns setup`".to_owned(),
        });
    }
    if !issues.is_empty() {
        return Err(invalid_config(issues));
    }
    let prepared = prepare_android_compilation(state, id, &config)
        .await
        .map_err(invalid_config)?;
    let access = state
        .compile_access(&config, &BTreeMap::new())
        .map_err(|issues| invalid_config(issues.into_iter().map(Issue::from).collect()))?;
    let bytes = serde_json::to_vec(&config).or_internal()?;
    let sha = Sha256::from_bytes(&bytes);
    state
        .storage
        .put(&config_key(id, &sha), &bytes)
        .await
        .or_internal()?;
    let created = state
        .depot
        .tenant_create(
            NewTenant {
                id: id.clone(),
                name: name.to_owned(),
                enrollment_token: enrollment_token(state),
                created_at: state.now(),
            },
            NewDeployment {
                config: sha,
                message: Some("genesis".to_owned()),
                secrets: Vec::new(),
                files: Vec::new(),
                warnings: Vec::new(),
            },
            &grant.actor(&state.mattrax_identity().unwrap_or_default()),
            &access.index_rows(),
        )
        .await
        .or_internal()?;
    Ok(match created {
        TenantCreate::Created(tenant) => {
            if let Some(version) = tenant.active_deployment {
                store_android_compilation(state, id, version, &prepared)
                    .await
                    .or_internal()?;
            }
            state.services.publish();
            TenantCreated::Created(tenant)
        }
        TenantCreate::Exists { created_by } => TenantCreated::Exists { created_by },
    })
}

/// 128 random bits, URL-safe. The enrollment URL carries it.
pub fn enrollment_token(state: &ApiState) -> String {
    let mut bytes = [0u8; 16];
    state.entropy.fill_bytes(&mut bytes);
    crate::crypto::SecretCrypto::base64url(&bytes)
}

fn permission_names(permissions: impl Iterator<Item = Permission>) -> Vec<String> {
    permissions
        .map(|permission| permission.name().to_owned())
        .collect()
}

fn get_tenant(state: Arc<ApiState>) -> Handled<Tenants> {
    let layer = TenantAdminLayer::new(&state);
    GET_TENANT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &TenantCaller = req.provided.get();
            let TenantPath { tenant } = &req.path;
            let record = state
                .depot
                .tenant_get(tenant)
                .await
                .or_internal()?
                .ok_or_else(tenant_not_found)?;
            let enrollment_url = if caller.has(Permission::DevicesManage) {
                let token = state
                    .depot
                    .tenant_enrollment_token(tenant)
                    .await
                    .or_internal()?
                    .ok_or_else(tenant_not_found)?;
                Some(format!(
                    "{}/enroll/{token}",
                    state.base_url().trim_end_matches('/')
                ))
            } else {
                None
            };
            let warnings = crate::warnings::warnings(&state, tenant)
                .await
                .or_internal()?;
            let services = mttx_api::TenantServices {
                state: services::api_state(&state),
                key_id: services::key_id(&state).await.or_internal()?,
                enrollment_limit: state
                    .depot
                    .tenant_enrollment_limit(tenant)
                    .await
                    .or_internal()?,
                active_devices: state
                    .depot
                    .tenant_enrolled_device_count(tenant)
                    .await
                    .or_internal()?,
            };
            Ok(Responses::new(TenantView {
                tenant: record,
                actor: caller.actor().clone(),
                permissions: permission_names(caller.permissions().iter().copied()),
                warnings,
                enrollment_url,
                services,
            }))
        }
    })
}

fn delete_tenant(state: Arc<ApiState>) -> Handled<Tenants> {
    let layer = TenantPermissionLayer::<TenantsWrite>::new(&state);
    DELETE_TENANT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            match state
                .depot
                .tenant_delete(&req.path.tenant)
                .await
                .or_internal()?
            {
                TenantDelete::Deleted(tenant) => {
                    state.services.publish();
                    Ok(Responses::new(tenant))
                }
                TenantDelete::NotFound => Err(tenant_not_found()),
            }
        }
    })
}

fn restore_tenant(state: Arc<ApiState>) -> Handled<Tenants> {
    let layer = TenantPermissionIncludingDeletedLayer::<TenantsWrite>::new(&state);
    RESTORE_TENANT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            match state
                .depot
                .tenant_restore(&req.path.tenant)
                .await
                .or_internal()?
            {
                TenantRestore::Restored(tenant) => {
                    state.services.publish();
                    Ok(Responses::new(tenant))
                }
                TenantRestore::NotFound => Err(tenant_not_found()),
                TenantRestore::NotDeleted => Err(problem(
                    StatusCode::CONFLICT,
                    "not-deleted",
                    "the tenant is already active",
                )),
                TenantRestore::Expired => Err(problem(
                    StatusCode::GONE,
                    "tenant-expired",
                    "the tenant restore window has passed",
                )),
            }
        }
    })
}
