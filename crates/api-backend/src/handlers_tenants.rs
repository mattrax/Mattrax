//! Tenant handlers.

use std::sync::Arc;

use mttx_api::{
    AccountCaller, AdminOrScopeCaller, CREATE_TENANT, CreateTenantRequest, CreateTenantResponse,
    DELETE_TENANT, GET_TENANT, LIST_TENANTS, RESTORE_TENANT, TenantCaller, TenantList, TenantPath,
    Tenants, TenantsRead, TenantsWrite,
};
use mttx_depot::{NewTenant, TenantCreate, TenantDelete, TenantRestore};
use mttx_domain::{TenantId, Timestamp};
use ruse::{Group, Responses};
use ruse_openapi::OpenAPI;

use crate::auth::{
    AccountScopeLayer, AdminOrScopeLayer, TenantScopeLayer, account_required, conflict, forbidden,
    gone, tenant_not_found, unauthorized, unprocessable_issues,
};
use crate::http_util::MapDbError as _;
use crate::http_util::issue;
use crate::http_util::scoped_route;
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

scoped_route!(list_tenants => LIST_TENANTS, Tenants, AccountScopeLayer, TenantsRead, |state, req| {
    let caller: &AccountCaller<TenantsRead> = req.provided.get();
    let items = state
        .depot
        .tenant_list_for(caller.email(), req.query.include_deleted.unwrap_or(false))
        .await
        .db()?;
    Ok(Responses::new(TenantList { items }))
});
scoped_route!(create_tenant => CREATE_TENANT, Tenants, AdminOrScopeLayer, TenantsWrite, |state, req| {
    let caller: &AdminOrScopeCaller<TenantsWrite> = req.provided.get();
    let CreateTenantRequest { name, owner_email } = req.payload;
    let name = name.trim().to_owned();
    if name.is_empty() || name.chars().count() > 200 {
        return Err(unprocessable_issues(
            "invalid-tenant",
            "tenant name must be between 1 and 200 characters",
            vec![issue("invalid-name", "/name", "name must be between 1 and 200 characters")],
        ));
    }
    let (owner, issue_grant) = match state.registration {
        mttx_api::Registration::Disabled => {
            return Err(forbidden(
                "registration-disabled",
                "this server does not allow creating tenants",
            ));
        }
        mttx_api::Registration::Admin => {
            if !matches!(caller, AdminOrScopeCaller::Admin) {
                return Err(unauthorized("invalid admin token"));
            }
            let Some(owner_email) = owner_email else {
                return Err(unprocessable_issues(
                    "invalid-tenant",
                    "owner_email is required in admin registration mode",
                    vec![issue("missing-owner-email", "/owner_email", "owner_email is required")],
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
    let result = state
        .depot
        .tenant_create(
            NewTenant {
                id: TenantId::generate(),
                name,
                created_at: Timestamp::now(),
            },
            &owner,
        )
        .await
        .db()?;
    match result {
        TenantCreate::Created { tenant } => {
            let owner_grant = if issue_grant {
                Some(crate::oauth::issue_cli_grant(&state, &owner).await.db()?)
            } else {
                None
            };
            Ok(Responses::new(CreateTenantResponse {
                tenant,
                owner_grant,
            }))
        }
        TenantCreate::EmailLimitReached { max } => Err(forbidden(
            "tenant-limit-reached",
            format!("each account can create at most {max} tenants"),
        )),
    }
});
scoped_route!(get_tenant => GET_TENANT, Tenants, TenantScopeLayer, TenantsRead, |state, req| {
    let _caller: &TenantCaller<TenantsRead> = req.provided.get();
    let TenantPath { tenant } = &req.path;
    let found = state
        .depot
        .tenant_get(tenant)
        .await
        .db()?
        .ok_or_else(tenant_not_found)?;
    Ok(Responses::new(found))
});
scoped_route!(delete_tenant => DELETE_TENANT, Tenants, TenantScopeLayer, TenantsWrite, |state, req| {
    let caller: &TenantCaller<TenantsWrite> = req.provided.get();
    let Some(email) = caller.account_email() else {
        return Err(account_required());
    };
    match state
        .depot
        .tenant_delete(&req.path.tenant, email)
        .await
        .db()?
    {
        TenantDelete::Deleted(tenant) => Ok(Responses::new(tenant)),
        TenantDelete::NotFound => Err(tenant_not_found()),
    }
});
scoped_route!(restore_tenant => RESTORE_TENANT, Tenants, AccountScopeLayer, TenantsWrite, |state, req| {
    let caller: &AccountCaller<TenantsWrite> = req.provided.get();
    match state
        .depot
        .tenant_restore(&req.path.tenant, caller.email())
        .await
        .db()?
    {
        TenantRestore::Restored(tenant) => Ok(Responses::new(tenant)),
        TenantRestore::NotFound => Err(tenant_not_found()),
        TenantRestore::NotDeleted => {
            Err(conflict("not-deleted", "the tenant is already active"))
        }
        TenantRestore::Expired => Err(gone(
            "tenant-expired",
            "the tenant restore window has passed",
        )),
    }
});
