use std::sync::Arc;

use mttx_api::{
    DELETE_SECRET, LIST_SECRETS, ListState, PUT_SECRET, PutSecretRequest, SecretList, Secrets,
    SecretsRead, SecretsWrite,
};
use ruse::{Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;

use crate::auth::{TenantPermissionLayer, problem};
use crate::http_util::OrInternal as _;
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
    let layer = TenantPermissionLayer::<SecretsRead>::new(&state);
    LIST_SECRETS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = &req.path.tenant;
            let _caller: &mttx_api::TenantCaller = req.provided.get();
            let list_state = req.query.state.unwrap_or_default();
            let items = state
                .depot
                .secret_list(tenant, list_state != ListState::Active)
                .await
                .or_internal()?
                .into_iter()
                .filter(|secret| match list_state {
                    ListState::Active => secret.deleted_at.is_none(),
                    ListState::Deleted => secret.deleted_at.is_some(),
                    ListState::All => true,
                })
                .collect();
            Ok(Responses::new(SecretList { items }))
        }
    })
}

fn put_secret(state: Arc<ApiState>) -> Handled<Secrets> {
    let layer = TenantPermissionLayer::<SecretsWrite>::new(&state);
    PUT_SECRET.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let name = req.path.name.clone();
            let _caller: &mttx_api::TenantCaller = req.provided.get();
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
            let envelope = state.crypto.encrypt(&tenant, &name, &value).or_internal()?;
            let info = state
                .depot
                .secret_create(&tenant, &name, &envelope)
                .await
                .or_internal()?;
            Ok(Responses::new(info))
        }
    })
}

fn delete_secret(state: Arc<ApiState>) -> Handled<Secrets> {
    let layer = TenantPermissionLayer::<SecretsWrite>::new(&state);
    DELETE_SECRET.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let name = req.path.name.clone();
            let _caller: &mttx_api::TenantCaller = req.provided.get();
            let deleted = state
                .depot
                .secret_delete(&tenant, &name)
                .await
                .or_internal()?;
            if deleted {
                Ok(Responses::new(()))
            } else {
                Err(problem(
                    StatusCode::NOT_FOUND,
                    "secret-not-found",
                    "secret not found",
                ))
            }
        }
    })
}
