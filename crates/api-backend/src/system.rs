//! The System tag: health and status.

use std::sync::Arc;

use mttx_api::{GET_HEALTH, Health, HealthStatus, HealthUnavailable, System, Version};
use ruse::{Errors, Group, Handled, Responses};
use ruse_openapi::OpenAPI;

use crate::auth::PublicLayer;
use crate::state::ApiState;

/// The System tag and everything mounted under it.
pub fn system(state: Arc<ApiState>) -> Group<System> {
    Group::<System>::new()
        .annotate(OpenAPI::Description("Server health and status."))
        .with(health(state))
}

fn health(state: Arc<ApiState>) -> Handled<System> {
    GET_HEALTH.handle_with((PublicLayer,), move |_request| {
        let state = Arc::clone(&state);
        async move {
            let version = Version::parse(mattrax_version::version!()).unwrap_or_default();
            let mut errors = Vec::new();

            let storage_status = match state.storage.health().await {
                Ok(()) => HealthStatus::Ok,
                Err(error) => {
                    errors.push(format!("storage: {error}"));
                    HealthStatus::Unavailable
                }
            };
            let depot_status = match state.depot.health().await {
                Ok(()) => HealthStatus::Ok,
                Err(error) => {
                    errors.push(format!("depot: {error}"));
                    HealthStatus::Unavailable
                }
            };

            let error = (!errors.is_empty()).then(|| errors.join("; "));
            let login = if state.mailer.is_some()
                || crate::services::has_active_link(&state)
                    .await
                    .unwrap_or(false)
            {
                mttx_api::LoginMode::Email
            } else {
                mttx_api::LoginMode::TokenOnly
            };
            let health = Health {
                version,
                storage: storage_status,
                depot: depot_status,
                registration: state.registration,
                login,
                error,
            };
            if health.error.is_some() {
                Err(Errors::new(HealthUnavailable(health)))
            } else {
                Ok(Responses::new(health))
            }
        }
    })
}
