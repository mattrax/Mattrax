//! Apple APNs certificate admin API: starting a signing request through the
//! Mattrax signing service, polling it and importing the certificate.

#![allow(clippy::unwrap_used)]

use mttx_api::{AppleApnsRequestState, AppleApnsStatus, StartAppleApnsResponse};
use mttx_testkit::{
    APPLE_TOPIC, ApnsIdentity, AppleTenant, FakeHttp, FakeResponse, StatusCode, TestResponseExt,
    TestServer,
};

fn link_status(state: &str, plist: Option<&str>) -> serde_json::Value {
    serde_json::json!({
        "id": "link-1",
        "state": state,
        "tenant_name": "Acme",
        "server_origin": "http://mattrax.test",
        "csr_fingerprint": "fingerprint",
        "verified_email": null,
        "expires_at": 4_000_000_000i64,
        "plist": plist,
    })
}

async fn with_services() -> (TestServer, FakeHttp, AppleTenant) {
    let services = FakeHttp::start().await;
    let server = TestServer::builder()
        .services_url(services.url())
        .build()
        .await;
    let apple = server.apple_tenant().await;
    (server, services, apple)
}

/// Start a signing request; the fake signing service answers with link `link-1`.
async fn start_request(server: &TestServer, services: &FakeHttp, apple: &AppleTenant) -> String {
    services.enqueue(FakeResponse::json(
        StatusCode::OK,
        &serde_json::json!({
            "link_id": "link-1",
            "poll_token": "poll-1",
            "verification_url": "https://services.test/services/link/link-1",
            "expires_at": 4_000_000_000i64,
        }),
    ));
    let started: StartAppleApnsResponse = server
        .post(format!(
            "/api/v1/tenants/{}/apple/apns/requests",
            apple.id()
        ))
        .bearer(apple.token())
        .json(serde_json::json!({"apple_id": "it@example.test"}))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json();
    started.id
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
async fn starting_a_request_sends_the_csr_to_the_signing_service() {
    let (server, services, apple) = with_services().await;

    start_request(&server, &services, &apple).await;

    let request = &services.requests()[0];
    assert_eq!(request.path, "/services/api/v1/apns/links");
    let body = request.json();
    assert_eq!(body["tenant_name"], "Acme");
    assert!(!body["csr_der"].as_str().unwrap().is_empty());
}

#[tokio::test]
async fn a_signing_service_failure_is_a_bad_gateway() {
    let (server, services, apple) = with_services().await;
    services.set_fallback(FakeResponse::status(StatusCode::SERVICE_UNAVAILABLE));

    server
        .post(format!(
            "/api/v1/tenants/{}/apple/apns/requests",
            apple.id()
        ))
        .bearer(apple.token())
        .json(serde_json::json!({"apple_id": "it@example.test"}))
        .send()
        .await
        .assert_error(StatusCode::BAD_GATEWAY, "services-unavailable");
}

#[tokio::test]
async fn status_polls_a_pending_request_until_it_is_signed() {
    let (server, services, apple) = with_services().await;
    let id = start_request(&server, &services, &apple).await;
    services.enqueue(FakeResponse::json(
        StatusCode::OK,
        &link_status("pending", None),
    ));
    services.enqueue(FakeResponse::json(
        StatusCode::OK,
        &link_status("signed", Some("PHBsaXN0Lz4=")),
    ));

    let first = status(&server, &apple).await.pending.unwrap();
    assert_eq!(first.id, id);
    assert_eq!(first.state, AppleApnsRequestState::Pending);
    assert_eq!(first.plist, None);

    let second = status(&server, &apple).await.pending.unwrap();
    assert_eq!(second.state, AppleApnsRequestState::Signed);
    assert_eq!(second.plist.as_deref(), Some("PHBsaXN0Lz4="));
    let polls: Vec<_> = services
        .requests()
        .into_iter()
        .filter(|request| request.method == http::Method::GET)
        .collect();
    assert_eq!(polls.len(), 2);
    assert_eq!(
        polls[0].path,
        "/services/api/v1/apns/links/link-1?poll_token=poll-1"
    );

    // Once signed, the stored plist is served without polling again.
    let third = status(&server, &apple).await.pending.unwrap();
    assert_eq!(third.state, AppleApnsRequestState::Signed);
    assert_eq!(services.requests().len(), 3, "one start and two polls");
}

#[tokio::test]
async fn a_denied_request_is_reported_and_no_longer_pending() {
    let (server, services, apple) = with_services().await;
    start_request(&server, &services, &apple).await;
    services.enqueue(FakeResponse::json(
        StatusCode::OK,
        &link_status("denied", None),
    ));

    let pending = status(&server, &apple).await.pending.unwrap();
    assert_eq!(pending.state, AppleApnsRequestState::Denied);
    assert!(pending.error.unwrap().contains("denied"));

    assert!(status(&server, &apple).await.pending.is_none());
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
async fn import_rejects_certificates_that_are_not_for_the_pending_request() {
    let (server, services, apple) = with_services().await;
    start_request(&server, &services, &apple).await;
    let import = format!("/api/v1/tenants/{}/apple/apns/import", apple.id());

    for certificate in [
        "not a certificate".to_owned(),
        String::new(),
        // A certificate for some other key.
        ApnsIdentity::generate(APPLE_TOPIC).certificate_pem,
    ] {
        server
            .post(&import)
            .bearer(apple.token())
            .json(serde_json::json!({ "certificate": certificate }))
            .send()
            .await
            .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-certificate");
    }
}
