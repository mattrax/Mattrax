//! Secret handlers.

use std::sync::Arc;

use mttx_api::{
    DELETE_SECRET, LIST_SECRETS, PUT_SECRET, PutSecretRequest, SecretList, Secrets, SecretsRead,
    SecretsWrite,
};
use ruse::{Group, Responses};
use ruse_openapi::OpenAPI;

use crate::auth::{TenantScopeLayer, not_found, unprocessable_entity};
use crate::http_util::MapDbError as _;
use crate::http_util::no_content;
use crate::http_util::scoped_route;
use crate::state::ApiState;

const MAX_SECRET_BYTES: usize = 64 * 1024;

pub fn secrets(state: Arc<ApiState>) -> Group<Secrets> {
    Group::<Secrets>::new()
        .annotate(OpenAPI::Description(
            "Manage the encrypted secrets that configuration refers to by name.",
        ))
        .with(list_secrets(Arc::clone(&state)))
        .with(put_secret(Arc::clone(&state)))
        .with(delete_secret(state))
}

scoped_route!(list_secrets => LIST_SECRETS, Secrets, TenantScopeLayer, SecretsRead, |state, req| {
    let _caller: &mttx_api::TenantCaller<SecretsRead> = req.provided.get();
    let items = state
        .depot
        .secret_list(&req.path.tenant, req.query.include_deleted.unwrap_or(false))
        .await
        .db()?;
    Ok(Responses::new(SecretList { items }))
});
scoped_route!(put_secret => PUT_SECRET, Secrets, TenantScopeLayer, SecretsWrite, |state, req| {
    let tenant = req.path.tenant.clone();
    let name = req.path.name.clone();
    let _caller: &mttx_api::TenantCaller<SecretsWrite> = req.provided.get();
    let PutSecretRequest { value } = req.payload;
    if value.len() > MAX_SECRET_BYTES {
        return Err(unprocessable_entity(
            "invalid-secret",
            format!("secret values must be at most {MAX_SECRET_BYTES} bytes"),
        ));
    }
    if value.contains('\0') {
        return Err(unprocessable_entity(
            "invalid-secret",
            "secret values must be valid UTF-8 text without NUL bytes",
        ));
    }
    let envelope = state.crypto.encrypt(&tenant, &name, &value).db()?;
    let info = state
        .depot
        .secret_create(&tenant, &name, &envelope)
        .await
        .db()?;
    Ok(Responses::new(info))
});
scoped_route!(delete_secret => DELETE_SECRET, Secrets, TenantScopeLayer, SecretsWrite, |state, req| {
    let tenant = req.path.tenant.clone();
    let name = req.path.name.clone();
    let _caller: &mttx_api::TenantCaller<SecretsWrite> = req.provided.get();
    let deleted = state.depot.secret_delete(&tenant, &name).await.db()?;
    if deleted {
        Ok(Responses::raw(no_content()))
    } else {
        Err(not_found("secret-not-found", "secret not found"))
    }
});
