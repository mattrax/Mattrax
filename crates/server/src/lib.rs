//! Implementations of the Mattrax HTTP API.

pub mod s3;

use mttx_api::{GET_HEALTH, Health, System, Unhealthy};
use ruse::{Errors, Group, Handled, Responses};
use ruse_openapi::OpenAPI;

pub use s3::Bucket;

/// The `System` tag and everything mounted under it.
pub fn system(bucket: Bucket) -> Group<System> {
    Group::<System>::new()
        .annotate(OpenAPI::Description("Health and status endpoints."))
        .with(health(bucket))
}

/// `GET /health`: report that the server and its bucket are healthy.
fn health(bucket: Bucket) -> Handled<System> {
    GET_HEALTH.handle(move |_request| {
        let bucket = bucket.clone();
        async move {
            let version = env!("CARGO_PKG_VERSION").to_owned();

            match bucket.check().await {
                Ok(()) => Ok(Responses::new(Health {
                    status: "ok".to_owned(),
                    version,
                    bucket: "ok".to_owned(),
                })),
                Err(error) => Err(Errors::new(Unhealthy {
                    status: "degraded".to_owned(),
                    version,
                    bucket: "unavailable".to_owned(),
                    error: error.to_string(),
                })),
            }
        }
    })
}
