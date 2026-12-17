//! Implementations of the Mattrax HTTP API.

use std::sync::Arc;

use mttx_api::{GET_HEALTH, Health, HealthStatus, System, Unhealthy, Version};
use mttx_depot::Depot;
use mttx_storage::Storage;
use ruse::{Errors, Group, Handled, Responses};
use ruse_openapi::OpenAPI;

/// The System tag and everything mounted under it.
pub fn system(storage: Arc<dyn Storage>, depot: Arc<dyn Depot>) -> Group<System> {
    Group::<System>::new()
        .annotate(OpenAPI::Description("Health and status endpoints."))
        .with(health(storage, depot))
}

/// GET /health: report that the server, its storage and its depot are healthy.
fn health(storage: Arc<dyn Storage>, depot: Arc<dyn Depot>) -> Handled<System> {
    GET_HEALTH.handle(move |_request| {
        let storage = Arc::clone(&storage);
        let depot = Arc::clone(&depot);
        async move {
            let version = Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or_default();
            let mut errors = Vec::new();

            let storage_status = match storage.health().await {
                Ok(()) => HealthStatus::Ok,
                Err(error) => {
                    errors.push(format!("storage: {error}"));
                    HealthStatus::Unavailable
                }
            };
            let depot_status = match depot.health().await {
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
                }))
            } else {
                Err(Errors::new(Unhealthy {
                    version,
                    storage: storage_status,
                    depot: depot_status,
                    error: errors.join("; "),
                }))
            }
        }
    })
}
