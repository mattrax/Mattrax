//! The System tag: health and status.

use std::sync::Arc;

use mttx_api::{GET_HEALTH, Health, HealthStatus, System, Unhealthy, Version};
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

            if errors.is_empty() {
                Ok(Responses::new(Health {
                    version,
                    storage: storage_status,
                    depot: depot_status,
                    registration: state.registration,
                    login: state.login_mode(),
                }))
            } else {
                Err(Errors::new(Unhealthy {
                    version,
                    storage: storage_status,
                    depot: depot_status,
                    registration: state.registration,
                    login: state.login_mode(),
                    error: errors.join("; "),
                }))
            }
        }
    })
}
