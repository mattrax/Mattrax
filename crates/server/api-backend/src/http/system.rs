//! Server health: whether the server and its dependencies are reachable.

use std::sync::Arc;

use mttx_api::{
    GET_HEALTH, Health, HealthStatus, HealthUnavailable, ServicesHealth, TenantCreation, Version,
};
use ruse::{ErasedEndpoint, Errors, Responses};

use crate::http::sign_in::auth::PublicLayer;
use crate::state::ApiState;

pub fn health(state: Arc<ApiState>) -> ErasedEndpoint {
    GET_HEALTH.handle_with((PublicLayer,), move |_request| {
        let state = Arc::clone(&state);
        async move {
            let version = Version::parse(mttx_version::version!()).unwrap_or_default();
            let storage = match state.store.storage.health().await {
                Ok(()) => HealthStatus::Ok,
                Err(error) => {
                    tracing::error!(%error, "health: storage is unavailable");
                    HealthStatus::Unavailable
                }
            };
            let depot = match state.store.depot.health().await {
                Ok(()) => HealthStatus::Ok,
                Err(error) => {
                    tracing::error!(%error, "health: the depot is unavailable");
                    HealthStatus::Unavailable
                }
            };
            let key_id = match crate::jobs::services::key_id(&state).await {
                Ok(key_id) => key_id,
                Err(error) => {
                    tracing::error!(%error, "health: could not read the server key");
                    None
                }
            };
            let health = Health {
                version,
                storage,
                depot,
                services: ServicesHealth {
                    state: crate::jobs::services::api_state(&state),
                    key_id,
                },
                tenant_creation: TenantCreation {
                    services: state.server.tenant_creators.accepts_services_grants(),
                    any_account: state.server.tenant_creators.services,
                    secret: !state.server.tenant_creators.secrets.is_empty(),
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
