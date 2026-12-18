//! Secret handlers.

use std::sync::Arc;

use mttx_api::{
    DELETE_SECRET, LIST_SECRETS, PUT_SECRET, PutSecretRequest, SecretList, Secrets, SecretsRead,
    SecretsWrite,
};
use ruse::{Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;

use crate::auth::{TenantScopeLayer, internal, problem};
use crate::http_util::{no_content, with_state};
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

fn list_secrets(state: Arc<ApiState>) -> Handled<Secrets> {
    let layer = TenantScopeLayer::<SecretsRead>::new(&state);
    LIST_SECRETS.handle_with(
        (layer,),
        with_state!(state, |state, req| {
            let _caller: &mttx_api::TenantCaller<SecretsRead> = req.provided.get();
            let items = state
                .depot
                .secret_list(&req.path.tenant, req.query.include_deleted.unwrap_or(false))
                .await
                .map_err(internal)?;
            Ok(Responses::new(SecretList { items }))
        }),
    )
}

fn put_secret(state: Arc<ApiState>) -> Handled<Secrets> {
    let layer = TenantScopeLayer::<SecretsWrite>::new(&state);
    PUT_SECRET.handle_with(
        (layer,),
        with_state!(state, |state, req| {
            let tenant = req.path.tenant.clone();
            let name = req.path.name.clone();
            let _caller: &mttx_api::TenantCaller<SecretsWrite> = req.provided.get();
            let PutSecretRequest { value } = req.payload;
            if value.len() > MAX_SECRET_BYTES {
                return Err(problem(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "invalid-secret",
                    format!("secret values must be at most {MAX_SECRET_BYTES} bytes"),
                ));
            }
            if value.contains('\0') {
                return Err(problem(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "invalid-secret",
                    "secret values must be valid UTF-8 text without NUL bytes",
                ));
            }
            let envelope = state
                .crypto
                .encrypt(&tenant, &name, &value)
                .map_err(internal)?;
            let info = state
                .depot
                .secret_create(&tenant, &name, &envelope)
                .await
                .map_err(internal)?;
            Ok(Responses::new(info))
        }),
    )
}

fn delete_secret(state: Arc<ApiState>) -> Handled<Secrets> {
    let layer = TenantScopeLayer::<SecretsWrite>::new(&state);
    DELETE_SECRET.handle_with(
        (layer,),
        with_state!(state, |state, req| {
            let tenant = req.path.tenant.clone();
            let name = req.path.name.clone();
            let _caller: &mttx_api::TenantCaller<SecretsWrite> = req.provided.get();
            let deleted = state
                .depot
                .secret_delete(&tenant, &name)
                .await
                .map_err(internal)?;
            if deleted {
                Ok(Responses::raw(no_content()))
            } else {
                Err(problem(
                    StatusCode::NOT_FOUND,
                    "secret-not-found",
                    "secret not found",
                ))
            }
        }),
    )
}
