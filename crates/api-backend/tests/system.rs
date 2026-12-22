#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! The public health endpoint.

use mttx_api::Registration;
use mttx_testkit::{StatusCode, TestServer};

#[tokio::test]
async fn health_needs_no_token_and_reports_how_tenants_are_created() {
    for (registration, expected) in [
        (Registration::Disabled, "disabled"),
        (Registration::Admin, "admin"),
        (Registration::Open, "open"),
    ] {
        let server = TestServer::builder()
            .registration(registration)
            .build()
            .await;

        let health = server
            .get("/api/v1/health")
            .send()
            .await
            .assert_status(StatusCode::OK)
            .json_value();

        assert_eq!(health["registration"], expected);
        assert_eq!(health["storage"], "ok");
        assert_eq!(health["depot"], "ok");
        assert!(health.get("error").is_none(), "{health}");
    }
}
