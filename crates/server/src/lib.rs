//! Implementations of the Mattrax HTTP API.

use mttx_api::{GET_HEALTH, Health, System};
use ruse::{Group, Handled, Responses};
use ruse_openapi::OpenAPI;

/// The `System` tag and everything mounted under it.
pub fn system() -> Group<System> {
    Group::<System>::new()
        .annotate(OpenAPI::Description("Health and status endpoints."))
        .with(health())
}

/// `GET /health`: report that the server is running.
fn health() -> Handled<System> {
    GET_HEALTH.handle(|_request| async {
        Ok(Responses::new(Health {
            status: "ok".to_owned(),
            version: env!("CARGO_PKG_VERSION").to_owned(),
        }))
    })
}
