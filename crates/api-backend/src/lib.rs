//! Implementations of the Mattrax HTTP API.

use mttx_api::{ComponentStatus, GET_HEALTH, Health, HealthStatus, System, Unhealthy, Version};
use mttx_depot::Depot;
use mttx_storage::Storage;
use ruse::{Errors, Group, Handled, Responses};
use ruse_openapi::OpenAPI;

/// The System tag and everything mounted under it.
pub fn system<S, D>(storage: S, depot: D) -> Group<System>
where
    S: Storage + Clone + 'static,
    D: Depot + Clone + 'static,
{
    Group::<System>::new()
        .annotate(OpenAPI::Description("Health and status endpoints."))
        .with(health(storage, depot))
}

/// GET /health: report that the server, its storage and its depot are healthy.
fn health<S, D>(storage: S, depot: D) -> Handled<System>
where
    S: Storage + Clone + 'static,
    D: Depot + Clone + 'static,
{
    GET_HEALTH.handle(move |_request| {
        let storage = storage.clone();
        let depot = depot.clone();
        async move {
            let version = Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or_default();
            let mut errors = Vec::new();

            let storage_status = match storage.health().await {
                Ok(()) => ComponentStatus::Ok,
                Err(error) => {
                    errors.push(format!("storage: {error}"));
                    ComponentStatus::Unavailable
                }
            };
            let depot_status = match depot.health().await {
                Ok(()) => ComponentStatus::Ok,
                Err(error) => {
                    errors.push(format!("depot: {error}"));
                    ComponentStatus::Unavailable
                }
            };

            if errors.is_empty() {
                Ok(Responses::new(Health {
                    status: HealthStatus::Ok,
                    version,
                    storage: ComponentStatus::Ok,
                    depot: ComponentStatus::Ok,
                }))
            } else {
                Err(Errors::new(Unhealthy {
                    status: HealthStatus::Degraded,
                    version,
                    storage: storage_status,
                    depot: depot_status,
                    error: errors.join("; "),
                }))
            }
        }
    })
}
