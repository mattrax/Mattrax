#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! The public health endpoint.

use mttx_testkit::{StatusCode, TestServer};

#[tokio::test]
async fn health_needs_no_credential_and_reports_healthy_dependencies() {
    let server = TestServer::new().await;

    let health = server
        .get("/api/v1/health")
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();

    assert_eq!(health["storage"], "ok");
    assert_eq!(health["depot"], "ok");
    assert!(health["version"].is_string(), "{health}");
    assert!(health.get("error").is_none(), "{health}");
}
