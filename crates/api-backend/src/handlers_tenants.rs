use std::sync::Arc;

use mttx_api::{
    AccountCaller, AdminOrScopeCaller, CREATE_TENANT, CreateTenantRequest, CreateTenantResponse,
    DELETE_TENANT, GET_TENANT, Issue, LIST_TENANTS, Problem, RESTORE_TENANT, TenantCaller,
    TenantList, TenantPath, Tenants, TenantsRead, TenantsWrite,
};
use mttx_depot::{NewTenant, TenantCreate, TenantDelete, TenantRestore};
use mttx_domain::TenantId;
use ruse::{Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;

use crate::auth::{
    AccountScopeLayer, AdminOrScopeLayer, TenantScopeLayer, account_required, internal, problem,
    problem_with, tenant_not_found, unauthorized,
};
use crate::state::ApiState;

pub fn tenants(state: Arc<ApiState>) -> Group<Tenants> {
    Group::<Tenants>::new()
        .annotate(OpenAPI::Description(
            "Create, list, delete and restore tenants.",
        ))
        .with(list_tenants(Arc::clone(&state)))
        .with(create_tenant(Arc::clone(&state)))
        .with(get_tenant(Arc::clone(&state)))
        .with(delete_tenant(Arc::clone(&state)))
        .with(restore_tenant(state))
}

fn list_tenants(state: Arc<ApiState>) -> Handled<Tenants> {
    let layer = AccountScopeLayer::<TenantsRead>::new(&state);
    LIST_TENANTS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &AccountCaller<TenantsRead> = req.provided.get();
            let include_deleted = req.query.include_deleted.unwrap_or(false);
            let items = state
                .depot
                .tenant_list_for(caller.email(), include_deleted)
                .await
                .map_err(internal)?;
            Ok(Responses::new(TenantList { items }))
        }
    })
}

fn create_tenant(state: Arc<ApiState>) -> Handled<Tenants> {
    let layer = AdminOrScopeLayer::<TenantsWrite>::new(&state);
    CREATE_TENANT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &AdminOrScopeCaller<TenantsWrite> = req.provided.get();
            #[cfg(feature = "cloud")]
            let headers = req.raw().headers.clone();
            let CreateTenantRequest { name, owner_email } = req.payload;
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

            let (owner, issue_grant) = match state.registration {
                mttx_api::Registration::Disabled => {
                    return Err(problem(
                        StatusCode::FORBIDDEN,
                        "registration-disabled",
                        "this server does not allow creating tenants",
                    ));
                }
                mttx_api::Registration::Admin => {
                    if !matches!(caller, AdminOrScopeCaller::Admin) {
                        return Err(unauthorized("invalid admin token"));
                    }
                    let Some(owner_email) = owner_email else {
                        return Err(problem_with(
                            Problem::new(
                                StatusCode::UNPROCESSABLE_ENTITY,
                                "invalid-tenant",
                                "owner_email is required in admin registration mode",
                            )
                            .with_issues(vec![Issue {
                                code: "missing-owner-email".to_owned(),
                                pointer: "/owner_email".to_owned(),
                                message: "owner_email is required".to_owned(),
                            }]),
                            &[],
                        ));
                    };
                    (owner_email, true)
                }
                mttx_api::Registration::Open => {
                    let AdminOrScopeCaller::Account(account) = caller else {
                        return Err(unauthorized("missing bearer token"));
                    };
                    (account.email().clone(), false)
                }
            };

            let id = TenantId::generate();
            let now = state.now();
            let result = state
                .depot
                .tenant_create(
                    NewTenant {
                        id,
                        name,
                        created_at: now,
                    },
                    &owner,
                )
                .await
                .map_err(internal)?;

            match result {
                TenantCreate::Created { tenant } => {
                    #[cfg(feature = "cloud")]
                    {
                        let server_origin =
                            state.base_url(&headers).trim_end_matches('/').to_owned();
                        if let Err(error) =
                            crate::cloud::provision_tenant(&state, &tenant, server_origin).await
                        {
                            eprintln!(
                                "cloud: could not provision hosted link for tenant {}: {error}",
                                tenant.id
                            );
                        }
                    }
                    let owner_grant = if issue_grant {
                        Some(
                            crate::oauth::issue_cli_grant(&state, &owner)
                                .await
                                .map_err(internal)?,
                        )
                    } else {
                        None
                    };
                    Ok(Responses::new(CreateTenantResponse {
                        tenant,
                        owner_grant,
                    }))
                }
                TenantCreate::EmailLimitReached { max } => Err(problem(
                    StatusCode::FORBIDDEN,
                    "tenant-limit-reached",
                    format!("each account can create at most {max} tenants"),
                )),
            }
        }
    })
}

fn get_tenant(state: Arc<ApiState>) -> Handled<Tenants> {
    let layer = TenantScopeLayer::<TenantsRead>::new(&state);
    GET_TENANT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let _caller: &TenantCaller<TenantsRead> = req.provided.get();
            let TenantPath { tenant } = &req.path;
            let found = state
                .depot
                .tenant_get(tenant)
                .await
                .map_err(internal)?
                .ok_or_else(tenant_not_found)?;
            Ok(Responses::new(found))
        }
    })
}

fn delete_tenant(state: Arc<ApiState>) -> Handled<Tenants> {
    let layer = TenantScopeLayer::<TenantsWrite>::new(&state);
    DELETE_TENANT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &TenantCaller<TenantsWrite> = req.provided.get();
            let tenant = req.path.tenant.clone();
            let Some(email) = caller.account_email() else {
                return Err(account_required());
            };
            match state
                .depot
                .tenant_delete(&tenant, email)
                .await
                .map_err(internal)?
            {
                TenantDelete::Deleted(tenant) => Ok(Responses::new(tenant)),
                TenantDelete::NotFound => Err(tenant_not_found()),
            }
        }
    })
}

fn restore_tenant(state: Arc<ApiState>) -> Handled<Tenants> {
    let layer = AccountScopeLayer::<TenantsWrite>::new(&state);
    RESTORE_TENANT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &AccountCaller<TenantsWrite> = req.provided.get();
            match state
                .depot
                .tenant_restore(&req.path.tenant, caller.email())
                .await
                .map_err(internal)?
            {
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
