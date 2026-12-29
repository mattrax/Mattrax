use std::sync::Arc;

use mttx_api::{
    CREATE_SECRET_VERSION, CreateSecretVersionRequest, DELETE_SECRET, GET_SECRET, Grant,
    LIST_SECRETS, ListState, SecretList, Secrets, SecretsRead, SecretsWrite,
};
use mttx_authz::Authority;
use mttx_authz::Granted;
use ruse::{Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;

use crate::http::sign_in::auth::TenantLayer;
use crate::http_util::OrInternal as _;
use crate::http_util::problem;
use crate::state::ApiState;

const MAX_SECRET_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SecretValueError {
    TooLarge,
    Nul,
}

fn validate_secret_value(value: &str) -> Result<(), SecretValueError> {
    if value.len() > MAX_SECRET_BYTES {
        return Err(SecretValueError::TooLarge);
    }
    if value.contains('\0') {
        return Err(SecretValueError::Nul);
    }
    Ok(())
}

pub fn secrets(state: Arc<ApiState>, authority: Authority) -> Group<Secrets> {
    Group::<Secrets>::new()
        .annotate(OpenAPI::Description(
            "Manage the encrypted secrets that configuration refers to by name.",
        ))
        .with(list_secrets(Arc::clone(&state), authority.clone()))
        .with(get_secret(Arc::clone(&state), authority.clone()))
        .with(create_secret_version(Arc::clone(&state), authority.clone()))
        .with(delete_secret(state, authority.clone()))
}

fn list_secrets(state: Arc<ApiState>, authority: Authority) -> Handled<Secrets> {
    let layer = TenantLayer::<SecretsRead>::new(&state, &authority);
    LIST_SECRETS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<SecretsRead> = req.provided.get();
            let list_state = req.query.state.unwrap_or_default();
            let items = state
                .store
                .depot
                .secret_list(grant, list_state != ListState::Active)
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

fn get_secret(state: Arc<ApiState>, authority: Authority) -> Handled<Secrets> {
    let layer = TenantLayer::<SecretsRead>::new(&state, &authority);
    GET_SECRET.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<SecretsRead> = req.provided.get();
            let name = req.path.name.clone();
            let detail = state
                .store
                .depot
                .secret_detail(grant, &name)
                .await
                .or_internal()?
                .ok_or_else(|| {
                    problem(
                        StatusCode::NOT_FOUND,
                        "secret-not-found",
                        "secret not found",
                    )
                })?;
            Ok(Responses::new(detail))
        }
    })
}

fn create_secret_version(state: Arc<ApiState>, authority: Authority) -> Handled<Secrets> {
    let layer = TenantLayer::<SecretsWrite>::new(&state, &authority);
    CREATE_SECRET_VERSION.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<SecretsWrite> = req.provided.get();
            let tenant = grant.tenant().clone();
            let name = req.path.name.clone();
            let CreateSecretVersionRequest { value } = req.payload;
            if let Err(error) = validate_secret_value(&value) {
                return Err(match error {
                    SecretValueError::TooLarge => problem(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "invalid-secret",
                        format!("secret values must be at most {MAX_SECRET_BYTES} bytes"),
                    ),
                    SecretValueError::Nul => problem(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "invalid-secret",
                        "secret values must be valid UTF-8 text without NUL bytes",
                    ),
                });
            }
            let envelope = state
                .secrets
                .crypto
                .encrypt(&tenant, &name, &value)
                .or_internal()?;
            let info = state
                .store
                .depot
                .secret_create(grant, &name, &envelope)
                .await
                .or_internal()?;
            Ok(Responses::new(info))
        }
    })
}

fn delete_secret(state: Arc<ApiState>, authority: Authority) -> Handled<Secrets> {
    let layer = TenantLayer::<SecretsWrite>::new(&state, &authority);
    DELETE_SECRET.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let grant: &Grant<SecretsWrite> = req.provided.get();
            let name = req.path.name.clone();
            let deleted = state
                .store
                .depot
                .secret_delete(grant, &name)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_values_reject_nuls_and_bodies_larger_than_the_limit() {
        assert_eq!(validate_secret_value("value"), Ok(()));
        assert_eq!(validate_secret_value(""), Ok(()));
        assert_eq!(validate_secret_value("a\0b"), Err(SecretValueError::Nul));
        let at_limit = "a".repeat(MAX_SECRET_BYTES);
        assert_eq!(validate_secret_value(&at_limit), Ok(()));
        let over_limit = "a".repeat(MAX_SECRET_BYTES + 1);
        assert_eq!(
            validate_secret_value(&over_limit),
            Err(SecretValueError::TooLarge)
        );
    }
}
