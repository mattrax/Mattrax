//! The System tag: health and status.

use std::sync::Arc;

use mttx_api::{
    GET_HEALTH, Health, HealthStatus, HealthUnavailable, System, TenantCreation, Version,
};
use ruse::{Errors, Group, Handled, Responses};
use ruse_openapi::OpenAPI;

use crate::auth::PublicLayer;
use crate::state::ApiState;

pub fn system(state: Arc<ApiState>) -> Group<System> {
    Group::<System>::new()
        .annotate(OpenAPI::Description("Server health and status."))
        .with(health(state))
}

fn health(state: Arc<ApiState>) -> Handled<System> {
    GET_HEALTH.handle_with((PublicLayer,), move |_request| {
        let state = Arc::clone(&state);
        async move {
            let version = Version::parse(mttx_version::version!()).unwrap_or_default();
            let storage = match state.storage.health().await {
                Ok(()) => HealthStatus::Ok,
                Err(error) => {
                    tracing::error!(%error, "health: storage is unavailable");
                    HealthStatus::Unavailable
                }
            };
            let depot = match state.depot.health().await {
                Ok(()) => HealthStatus::Ok,
                Err(error) => {
                    tracing::error!(%error, "health: the depot is unavailable");
                    HealthStatus::Unavailable
                }
            };
            let health = Health {
                version,
                storage,
                depot,
                services: state.services_mode(),
                tenant_creation: TenantCreation {
                    services: state.tenant_creators.services,
                    keys: state.tenant_creators.key_ids(),
                },
            };
            if storage == HealthStatus::Ok && depot == HealthStatus::Ok {
                Ok(Responses::new(health))
            } else {
                Err(Errors::new(HealthUnavailable(health)))
            }
        }
    })
}
