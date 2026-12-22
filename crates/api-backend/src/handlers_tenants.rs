//! Tenant routes: list, create, get, delete and restore.

use std::collections::BTreeMap;
use std::sync::Arc;

use mttx_api::access::{Caller, TenantCaller, TenantsWrite};
use mttx_api::{
    CREATE_TENANT, CreateTenantRequest, CreateTenantResponse, DELETE_TENANT, GET_TENANT, Issue,
    LIST_TENANTS, Problem, RESTORE_TENANT, TenantEntry, TenantList, TenantPath, TenantView,
    Tenants,
};
use mttx_config_schema::ResolvedConfig;
use mttx_depot::{NewDeployment, NewTenant, TenantCreate, TenantDelete, TenantRestore};
use mttx_domain::{Actor, Permission, Sha256, TenantId};
use ruse::response::Created;
use ruse::{Errors, Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;
use serde_json::json;

use crate::access::{SessionRef, Who};
use crate::auth::{
    SessionLayer, TenantAdminLayer, TenantCreatorLayer, TenantPermissionIncludingDeletedLayer,
    TenantPermissionLayer, internal, invalid_config, problem, problem_with, tenant_not_found,
};
use crate::http_util::OrInternal as _;
use crate::sessions;
use crate::state::{ApiState, config_key};

pub fn tenants(state: Arc<ApiState>) -> Group<Tenants> {
    Group::<Tenants>::new()
        .annotate(OpenAPI::Description("Create, list, read, delete and restore tenants."))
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
            let session_id = caller
                .session()
                .ok_or_else(|| problem(StatusCode::UNAUTHORIZED, "session-required", "this endpoint needs a session"))?;
            let record = state
                .depot
                .session_get(session_id)
                .await
                .or_internal()?
                .ok_or_else(|| problem(StatusCode::UNAUTHORIZED, "session-revoked", "this session has ended"))?;
            let identity = sessions::identity_of(&record, &state.server_provider.identity);
            let who = Who {
                identity: identity.clone(),
                session: Some(SessionRef {
                    id: record.id.clone(),
                    origin: record.origin.clone(),
                    claims_checked_at: record.claims_checked_at,
                }),
            };
            let hashes = crate::access::lookup_hashes(&identity);
            let candidates = state.depot.tenant_grants_lookup(&hashes).await.or_internal()?;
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
    let layer = TenantCreatorLayer::new(&state);
    CREATE_TENANT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &Caller = req.provided.get();
            let CreateTenantRequest {
                tenant_id,
                name,
                return_to,
            } = req.payload;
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
            let requester = caller.actor().clone();

            if let Some(creator) = state.depot.tenant_created_by(&tenant_id).await.or_internal()? {
                return existing_tenant(&state, &tenant_id, &creator, &requester).await;
            }
            if state.services_enabled() {
                return Ok(Responses::new(link_creation_pending(&state, &name, return_to.as_deref())?));
            }

            let created = create_genesis(&state, &tenant_id, &name, &requester).await?;
            match created {
                TenantCreate::Created(tenant) => {
                    Ok(Responses::new(CreateTenantResponse::Created { tenant }))
                }
                TenantCreate::Exists { created_by } => {
                    existing_tenant(&state, &tenant_id, &created_by, &requester).await
                }
            }
        }
    })
}

/// A retried creation: the requester who made the tenant gets it back; anyone else gets a conflict.
async fn existing_tenant(
    state: &ApiState,
    tenant: &TenantId,
    creator: &Actor,
    requester: &Actor,
) -> Result<Responses<Created<CreateTenantResponse>>, Errors<()>> {
    if !same_requester(creator, requester) {
        return Err(problem(
            StatusCode::CONFLICT,
            "tenant-id-taken",
            "this tenant ID belongs to another requester",
        ));
    }
    let tenant = state
        .depot
        .tenant_get_any(tenant)
        .await
        .or_internal()?
        .ok_or_else(tenant_not_found)?;
    Ok(Responses::new(CreateTenantResponse::Created { tenant }))
}

/// Two identities are the same person when the provider and subject match. The email can change.
fn same_requester(left: &Actor, right: &Actor) -> bool {
    left.provider == right.provider && left.subject == right.subject
}

/// Cloud Services linking (part 06) creates the tenant when its approval completes.
fn link_creation_pending(
    _state: &ApiState,
    _name: &str,
    _return_to: Option<&str>,
) -> Result<CreateTenantResponse, Errors<()>> {
    Err(problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "services-link-unavailable",
        "linking a new tenant to Mattrax Cloud Services is not available on this server yet",
    ))
}

/// Creates a tenant whose genesis deployment grants the requester `administrator` by subject.
/// The configuration goes through the same validation and compilation as a deployment.
async fn create_genesis(
    state: &ApiState,
    id: &TenantId,
    name: &str,
    creator: &Actor,
) -> Result<TenantCreate, Errors<()>> {
    let resolved: ResolvedConfig = serde_json::from_value(json!({
        "tenant": {
            "id": id.as_str(),
            "name": name,
            "access": [{
                "role": "administrator",
                "provider": "server",
                "subject": creator.subject,
            }],
        },
    }))
    .map_err(internal)?;
    let issues: Vec<Issue> = resolved
        .validate(&state.server_validation())
        .into_iter()
        .filter(|issue| !issue.warning)
        .map(Issue::from)
        .collect();
    if !issues.is_empty() {
        return Err(invalid_config(issues));
    }
    let access = state
        .compile_access(&resolved, &BTreeMap::new())
        .map_err(|_| internal("the genesis configuration does not compile"))?;
    let bytes = serde_json::to_vec(&resolved).map_err(internal)?;
    let sha = Sha256::from_bytes(&bytes);
    state
        .storage
        .put(&config_key(id, &sha), &bytes)
        .await
        .map_err(internal)?;
    state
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
            creator,
            &access.index_rows(),
        )
        .await
        .or_internal()
}

/// 128 random bits, URL-safe. The enrollment URL carries it.
pub fn enrollment_token(state: &ApiState) -> String {
    let mut bytes = [0u8; 16];
    state.entropy.fill_bytes(&mut bytes);
    crate::crypto::SecretCrypto::base64url(&bytes)
}

fn permission_names(permissions: impl Iterator<Item = Permission>) -> Vec<String> {
    permissions.map(|permission| permission.name().to_owned()).collect()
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
            Ok(Responses::new(TenantView {
                tenant: record,
                actor: caller.actor().clone(),
                permissions: permission_names(caller.permissions().iter().copied()),
                warnings: Vec::new(),
                enrollment_url,
            }))
        }
    })
}

fn delete_tenant(state: Arc<ApiState>) -> Handled<Tenants> {
    let layer = TenantPermissionLayer::<TenantsWrite>::new(&state);
    DELETE_TENANT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            match state.depot.tenant_delete(&req.path.tenant).await.or_internal()? {
                TenantDelete::Deleted(tenant) => Ok(Responses::new(tenant)),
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
            match state.depot.tenant_restore(&req.path.tenant).await.or_internal()? {
                TenantRestore::Restored(tenant) => Ok(Responses::new(tenant)),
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

