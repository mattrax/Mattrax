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
use mttx_depot::NewTenant;
use mttx_domain::TenantId;
use mttx_testkit::{TestResponseExt as _, TestServer, unique_email};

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
