#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! Device protocol routes reject missing or invalid credentials before doing any work.

use bytes::Bytes;
use http::{HeaderMap, Method, StatusCode, Uri};
use mttx_api_backend::crypto;
use mttx_depot::{NewAppleEnrollment, NewTenant};
use mttx_domain::TenantId;
use mttx_testkit::{TestResponseExt as _, TestServer, unique_email};

#[tokio::test]
async fn unknown_or_expired_apple_enrollment_tokens_are_refused() {
    let server = TestServer::new().await;

    for path in [
        "/enroll/apple/not-a-real-token",
        "/enroll/apple/not-a-real-token/profile",
    ] {
        server
            .get(path)
            .send()
            .await
            .assert_error(StatusCode::NOT_FOUND, "enrollment-not-found");
    }
    server
        .post("/mdm/apple/scep/not-a-real-token?operation=PKIOperation")
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "enrollment-not-found");

    let expired_token = "aple_expired_test_token";
    let tenant = server.tenant().await.id;
    let now = mttx_testkit::now();
    server
        .depot()
        .apple_enrollment_create(NewAppleEnrollment {
            id: "aen_expired".to_owned(),
            tenant_id: tenant,
            token_sha256: crypto::hash_secret(expired_token),
            expires_at: now.add_seconds(-1),
            max_devices: None,
            created_at: now.add_minutes(-60),
        })
        .await
        .unwrap();
    for path in [
        format!("/enroll/apple/{expired_token}"),
        format!("/enroll/apple/{expired_token}/profile"),
    ] {
        server
            .get(&path)
            .send()
            .await
            .assert_error(StatusCode::GONE, "enrollment-expired");
    }
}

#[tokio::test]
async fn apple_mdm_requests_need_a_well_formed_signature() {
    let server = TestServer::new().await;

    for method in [Method::GET, Method::POST, Method::PUT] {
        server
            .request(method.clone(), "/mdm/apple/mdm")
            .send()
            .await
            .assert_error(StatusCode::BAD_REQUEST, "missing-signature");
        server
            .request(method.clone(), "/mdm/apple/mdm")
            .header("mdm-signature", "not base64!")
            .send()
            .await
            .assert_error(StatusCode::BAD_REQUEST, "invalid-signature");
    }
    server
        .get("/mdm/apple/assets/policy-1")
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "missing-signature");
    server
        .get("/mdm/apple/assets/policy-1")
        .header("mdm-signature", "AAAA")
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-signature");
}

#[tokio::test]
async fn android_management_stream_requires_a_signed_envelope() {
    let server = TestServer::new().await;
    let uri: Uri = "https://mdm.test/mdm/v1/events".parse().unwrap();

    let response = mttx_api_backend::management::handle_request(
        &server.state,
        &Method::GET,
        &uri,
        &HeaderMap::new(),
        Bytes::new(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let body = response.into_body().collect().await.unwrap();
    let body = String::from_utf8_lossy(&body);
    assert!(body.contains("envelope-required"), "{body}");
}
