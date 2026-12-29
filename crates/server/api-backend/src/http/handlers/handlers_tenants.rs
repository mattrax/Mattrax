//! Tenant routes: list, create, get, delete and restore.

use mttx_authz::{Authority, TenantsCreate};
use std::collections::BTreeMap;
use std::sync::Arc;

use mttx_api::access::{Admin, Caller, Grant, TenantsWrite};
use mttx_api::{
    CREATE_TENANT, CreateTenantRequest, DELETE_TENANT, GET_TENANT, Issue, LIST_TENANTS, ListState,
    Problem, RESTORE_TENANT, TenantEntry, TenantList, TenantView, Tenants,
};
use mttx_authz::{DeletedTenant, Granted};
use mttx_config_schema::{MATTRAX_PROVIDER, ResolvedConfig};
use mttx_depot::machines::tenant::Error as LifecycleError;
use mttx_depot::{NewDeployment, NewTenant, TenantCreate};
use mttx_domain::audit::RequestOrigin;
use mttx_domain::{Actor, Permission, Tenant, TenantId, Timestamp};
use ruse::response::Created;
use ruse::{Errors, Group, Handled, PeerAddr, Responses, StatusCode};
use ruse_openapi::OpenAPI;
use serde_json::json;

use crate::http::deployment_prepare::{Stage, persist, prepare};
use crate::http::origin::client_origin;
use crate::http::sign_in::auth::{DeletedTenantLayer, PublicLayer, SessionLayer, TenantLayer};
use crate::http_util::OrInternal as _;
use crate::http_util::{internal, invalid_config, problem, problem_with, tenant_not_found};
use crate::identity::creation::{self, Creator, GrantError, Screened, VerifiedGrant};
use crate::jobs::services;
use crate::state::ApiState;

pub fn tenants(state: Arc<ApiState>, authority: Authority) -> Group<Tenants> {
    Group::<Tenants>::new()
        .annotate(OpenAPI::Description(
            "Create, list, read, delete and restore tenants.",
        ))
        .with(list_tenants(Arc::clone(&state)))
        .with(create_tenant(Arc::clone(&state), authority.clone()))
        .with(get_tenant(Arc::clone(&state), authority.clone()))
        .with(crate::http::enrollment::tenant_enrollment(
            Arc::clone(&state),
            authority.clone(),
        ))
        .with(delete_tenant(Arc::clone(&state), authority.clone()))
        .with(restore_tenant(state, authority.clone()))
}

fn list_tenants(state: Arc<ApiState>) -> Handled<Tenants> {
    let layer = SessionLayer::new(&state);
    LIST_TENANTS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let list_state = req.query.state.unwrap_or_default();
            let caller: &Caller = req.provided.get();
            let mut items = Vec::new();
            for (tenant, access) in crate::identity::env::tenant_access(&state.env(), true)
                .await
                .or_internal()?
            {
                let included = match list_state {
                    ListState::Active => tenant.deleted_at.is_none(),
                    ListState::Deleted => tenant.deleted_at.is_some(),
                    ListState::All => true,
                };
                if !included || !access.accepts(caller, state.now()) {
                    continue;
                }
                let permissions = access.permissions(caller);
                if permissions.is_empty() {
                    continue;
                }
                items.push(TenantEntry {
                    tenant,
                    permissions: permission_names(permissions.iter().copied()),
                });
            }
            Ok(Responses::new(TenantList { items }))
        }
    })
}

fn create_tenant(state: Arc<ApiState>, authority: Authority) -> Handled<Tenants> {
    CREATE_TENANT.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        let authority = authority.clone();
        async move {
            let origin = client_origin(
                req.peer_addr().map(|PeerAddr(addr)| addr.ip()),
                &req.raw().headers,
                &state.server.origin,
            );
            let CreateTenantRequest {
                tenant_id,
                name,
                grant,
                setup_secret,
                config,
            } = req.payload;
            if state.server.tenant_creators.is_off() {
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
                    .with_issues(vec![Issue::error(
                        "invalid-name",
                        "/name".to_owned(),
                        "name must be between 1 and 200 characters".to_owned(),
                    )]),
                    &[],
                ));
            }
            let grant = match creation::screen(
                &state.creation_caps(),
                grant.as_deref(),
                setup_secret.as_deref(),
                &tenant_id,
            )
            .await
            {
                Screened::Accepted(grant) => grant,
                Screened::Refused(error) => return Err(grant_refusal(error)),
                Screened::Verify(services) => services
                    .verify(&state.creation_caps())
                    .await
                    .map_err(grant_refusal)?,
            };
            let creator = grant.actor(&state.mattrax_identity().unwrap_or_default());

            if let Some(record) = state
                .store
                .depot
                .tenant_record(&tenant_id)
                .await
                .or_internal()?
            {
                return existing_tenant(&state, &tenant_id, &record.created_by, &creator).await;
            }

            let config = match (config, grant.creator()) {
                (Some(config), _) => config,
                (None, Creator::Account { subject, .. }) => {
                    account_genesis(&tenant_id, &name, subject).or_internal()?
                }
                (None, Creator::Secret { .. }) => {
                    return Err(problem(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "config-required",
                        "a setup secret needs the genesis configuration in `config`",
                    ));
                }
            };

            match create_genesis(&state, &grant, &name, config, origin, authority.clone()).await? {
                TenantCreated::Created(tenant) => Ok(Responses::new(tenant)),
                TenantCreated::Exists { created_by } => {
                    existing_tenant(&state, &tenant_id, &created_by, &creator).await
                }
            }
        }
    })
}

/// The response a refused creation credential gets.
fn grant_refusal(error: GrantError) -> Errors<()> {
    match error {
        GrantError::Unreachable(_) => problem(
            StatusCode::SERVICE_UNAVAILABLE,
            "services-unavailable",
            error.to_string(),
        ),
        GrantError::Internal(_) => internal(error),
        GrantError::NotAllowed => problem(
            StatusCode::FORBIDDEN,
            "creator-not-allowed",
            error.to_string(),
        ),
        _ => problem(StatusCode::UNAUTHORIZED, "invalid-grant", error.to_string()),
    }
}

/// A retried creation by the same creator returns the existing tenant; anyone
/// else gets a conflict.
async fn existing_tenant(
    state: &ApiState,
    tenant: &TenantId,
    created_by: &Actor,
    creator: &Actor,
) -> Result<Responses<Created<Tenant>>, Errors<()>> {
    if !same_requester(created_by, creator) {
        return Err(problem(
            StatusCode::CONFLICT,
            "tenant-id-taken",
            "this tenant ID belongs to another creator",
        ));
    }
    let tenant = state
        .store
        .depot
        .tenant_record(tenant)
        .await
        .or_internal()?
        .map(|record| record.tenant)
        .ok_or_else(tenant_not_found)?;
    Ok(Responses::new(tenant))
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
    config: ResolvedConfig,
    origin: Option<RequestOrigin>,
    authority: Authority,
) -> Result<TenantCreated, Errors<()>> {
    let id = grant.tenant();
    let (checked, compilation) = prepare(
        &state.deploy(),
        &state.secrets.apple_pki,
        id,
        config,
        Stage::Genesis,
    )
    .await?;
    state
        .compile_access(&checked.config, &BTreeMap::new())
        .map_err(invalid_config)?;
    let bundles = persist(&state.deploy(), id, &checked, &compilation).await?;
    let mattrax = state.mattrax_identity().unwrap_or_default();
    let creator = authority.attest::<TenantsCreate>(grant.identity(&mattrax, origin), id.clone());
    let created = state
        .store
        .depot
        .tenant_create(
            &creator,
            NewTenant {
                id: id.clone(),
                name: name.to_owned(),
                created_at: state.now(),
                audit_retention_days: mttx_config_schema::audit_retention_days(
                    &checked.config.tenant,
                ),
            },
            NewDeployment {
                id: state.new_id(),
                config: checked.sha.clone(),
                message: Some("genesis".to_owned()),
                secrets: Vec::new(),
                android_manifest: bundles.android_manifest,
                apple_bundle: bundles.apple_bundle,
                windows_bundle: bundles.windows_bundle,
                warnings: compilation.warnings,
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
            },
        )
        .await
        .or_internal()?;
    Ok(match created {
        TenantCreate::Created(tenant) => TenantCreated::Created(tenant),
        TenantCreate::Exists { created_by } => TenantCreated::Exists { created_by },
    })
}

fn permission_names(permissions: impl Iterator<Item = Permission>) -> Vec<String> {
    permissions
        .map(|permission| permission.name().to_owned())
        .collect()
}

fn get_tenant(state: Arc<ApiState>, authority: Authority) -> Handled<Tenants> {
    let layer = TenantLayer::<Admin>::new(&state, &authority);
    GET_TENANT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<Admin> = req.provided.get();
            let tenant = grant.tenant();
            let record = state
                .store
                .depot
                .tenant_get(tenant)
                .await
                .or_internal()?
                .ok_or_else(tenant_not_found)?;
            let warnings = crate::http::warnings::warnings(&state, tenant)
                .await
                .or_internal()?;
            let services = mttx_api::TenantServices {
                active_devices: state
                    .store
                    .depot
                    .tenant_enrolled_device_count(tenant)
                    .await
                    .or_internal()?,
                allowance: match services::allowance(&state, tenant).await.or_internal()? {
                    Some(mttx_services_sdk::Allowance::Hosted(hosted)) => {
                        Some(mttx_api::DeviceAllowance {
                            allowed_devices: hosted.allowed_devices,
                            free_devices: hosted.free_devices,
                            valid_until: Timestamp::UNIX_EPOCH.add_seconds(hosted.valid_until),
                        })
                    }
                    Some(mttx_services_sdk::Allowance::Unlimited) | None => None,
                },
            };
            let permissions = grant.principal().permissions();
            Ok(Responses::new(TenantView {
                tenant: record,
                permissions: permission_names(permissions.iter().copied()),
                warnings,
                services,
            }))
        }
    })
}

/// The response to a lifecycle transition: the tenant after it, or why it was refused.
fn lifecycle_outcome(
    outcome: Result<Result<Option<Tenant>, LifecycleError>, mttx_depot::Error>,
) -> Result<Tenant, Errors<()>> {
    match outcome.or_internal()? {
        Ok(Some(tenant)) => Ok(tenant),
        Ok(None) => Err(tenant_not_found()),
        Err(LifecycleError::NotFound) => Err(tenant_not_found()),
        Err(LifecycleError::NotDeleted) => Err(problem(
            StatusCode::CONFLICT,
            "not-deleted",
            "the tenant is already active",
        )),
        Err(LifecycleError::NotDue) => Err(internal(
            "a tenant can only be restored or deleted before its purge is due",
        )),
        Err(LifecycleError::Expired) => Err(problem(
            StatusCode::GONE,
            "tenant-expired",
            "the tenant restore window has passed",
        )),
    }
}

fn delete_tenant(state: Arc<ApiState>, authority: Authority) -> Handled<Tenants> {
    let layer = TenantLayer::<TenantsWrite>::new(&state, &authority);
    DELETE_TENANT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<TenantsWrite> = req.provided.get();
            let tenant =
                lifecycle_outcome(state.store.depot.tenant_delete(grant, state.now()).await)?;
            Ok(Responses::new(tenant))
        }
    })
}

fn restore_tenant(state: Arc<ApiState>, authority: Authority) -> Handled<Tenants> {
    let layer = DeletedTenantLayer::<TenantsWrite>::new(&state, &authority);
    RESTORE_TENANT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<TenantsWrite, DeletedTenant> = req.provided.get();
            let tenant =
                lifecycle_outcome(state.store.depot.tenant_restore(grant, state.now()).await)?;
            Ok(Responses::new(tenant))
        }
    })
}
