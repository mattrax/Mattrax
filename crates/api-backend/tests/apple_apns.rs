#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! Apple APNs certificate admin API: status, importing certificates and the
//! unavailable Services signing path.

#![allow(clippy::unwrap_used)]

use mttx_api::AppleApnsStatus;
use mttx_testkit::{
    APPLE_TOPIC, ApnsIdentity, AppleTenant, FakeHttp, StatusCode, TestResponseExt, TestServer,
};

async fn with_services() -> (TestServer, FakeHttp, AppleTenant) {
    let services = FakeHttp::start().await;
    let server = TestServer::builder()
        .services_url(services.url())
        .build()
        .await;
    let apple = server.apple_tenant().await;
    (server, services, apple)
}

async fn status(server: &TestServer, apple: &AppleTenant) -> AppleApnsStatus {
    server
        .get(format!("/api/v1/tenants/{}/apple/apns", apple.id()))
        .bearer(apple.token())
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json()
}
#[tokio::test]
async fn apns_endpoints_require_secret_scopes() {
    let (server, services, apple) = with_services().await;
    let devices = server
        .token_for(&apple.tenant.owner, "devices:read devices:manage")
        .await;
    let base = format!("/api/v1/tenants/{}/apple/apns", apple.id());

    server
        .get(&base)
        .bearer(&devices)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-scope");
    server
        .post(format!("{base}/requests"))
        .bearer(&devices)
        .json(serde_json::json!({"apple_id": "it@example.test"}))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-scope");
    // Secret scopes no longer grant APNs access.
    let secrets = server
        .token_for(&apple.tenant.owner, "secrets:read secrets:write")
        .await;
    server
        .get(&base)
        .bearer(&secrets)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-scope");
    let read_only = server.token_for(&apple.tenant.owner, "apns:read").await;
    server
        .post(format!("{base}/import"))
        .bearer(&read_only)
        .json(serde_json::json!({"certificate": "pem"}))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-scope");
    server
        .get(&base)
        .bearer(&read_only)
        .send()
        .await
        .assert_status(StatusCode::OK);
    assert!(services.requests().is_empty());
}

#[tokio::test]
async fn another_tenants_apns_status_is_hidden() {
    let (server, _services, apple) = with_services().await;
    let other = server.tenant().await;

    server
        .get(format!("/api/v1/tenants/{}/apple/apns", other.id))
        .bearer(apple.token())
        .send()
        .await
        .assert_status(StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn status_reports_the_active_certificate() {
    let (server, services, apple) = with_services().await;

    let status = status(&server, &apple).await;

    let active = status.active.expect("active certificate");
    assert_eq!(active.topic, APPLE_TOPIC);
    assert!(status.pending.is_none());
    assert!(services.requests().is_empty(), "nothing pending to poll");
}

#[tokio::test]
async fn import_needs_a_pending_request() {
    let (server, _services, apple) = with_services().await;

    server
        .post(format!("/api/v1/tenants/{}/apple/apns/import", apple.id()))
        .bearer(apple.token())
        .json(
            serde_json::json!({"certificate": ApnsIdentity::generate(APPLE_TOPIC).certificate_pem}),
        )
        .send()
        .await
        .assert_error(StatusCode::CONFLICT, "no-apns-request");
}

#[tokio::test]
async fn services_signing_is_unavailable_until_tenants_can_link() {
    let (server, services, apple) = with_services().await;

    server
        .post(format!(
            "/api/v1/tenants/{}/apple/apns/requests",
            apple.id()
        ))
        .bearer(apple.token())
        .json(serde_json::json!({"apple_id": "it@example.test"}))
        .send()
        .await
        .assert_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "services-signing-unavailable",
        );
    assert!(services.requests().is_empty());
}

#[tokio::test]
async fn import_rejects_certificates_that_are_not_for_the_key() {
    let (server, _services, apple) = with_services().await;
    let import = format!("/api/v1/tenants/{}/apple/apns/import", apple.id());
    let key = ApnsIdentity::generate(APPLE_TOPIC).private_key_pem;

    for certificate in [
        "not a certificate".to_owned(),
        String::new(),
        // A certificate for some other key.
        ApnsIdentity::generate(APPLE_TOPIC).certificate_pem,
    ] {
        server
            .post(&import)
            .bearer(apple.token())
            .json(serde_json::json!({
                "certificate": certificate,
                "private_key": key,
                "apple_id": "it@example.test",
            }))
            .send()
            .await
            .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-certificate");
    }
}
