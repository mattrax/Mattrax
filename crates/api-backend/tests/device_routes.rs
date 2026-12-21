#![allow(clippy::unwrap_used)]

mod common;

use bytes::Bytes;
use http::StatusCode;
use mttx_api::Registration;
use mttx_api_backend::crypto;
use mttx_api_backend::management::{ListenerKind, handle_request};
use mttx_depot::NewAppleEnrollment;
use mttx_domain::TenantId;

use common::*;

#[tokio::test]
async fn unauthenticated_device_routes_reject_missing_tokens_and_signatures() {
    let app = setup(Registration::Disabled, None, false, fixed_time()).await;

    // Enrollment and SCEP links only accept known, unexpired tokens.
    for path in [
        "/enroll/apple/not-a-real-token",
        "/enroll/apple/not-a-real-token/profile",
        "/mdm/apple/scep/not-a-real-token?operation=GetCACert",
    ] {
        let (status, _, body) = get(&app, path).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
        assert_eq!(
            json(&body)["code"],
            "enrollment-not-found",
            "{path}: {body}"
        );
    }
    let (status, _, body) = send(
        &app,
        "POST",
        "/mdm/apple/scep/not-a-real-token?operation=PKIOperation",
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(json(&body)["code"], "enrollment-not-found");

    let expired_token = "aple_expired_test_token";
    let tenant = TenantId::generate();
    app.state
        .depot
        .tenant_create(
            mttx_depot::NewTenant {
                id: tenant.clone(),
                name: "Acme".to_owned(),
                created_at: fixed_time(),
            },
            &mttx_domain::Email::parse("owner@acme.example").expect("test email"),
        )
        .await
        .unwrap();
    app.state
        .depot
        .apple_enrollment_create(NewAppleEnrollment {
            id: "aen_expired".to_owned(),
            tenant_id: tenant,
            token_sha256: crypto::hash_secret(expired_token),
            expires_at: fixed_time().add_seconds(-1),
            max_devices: None,
            created_at: fixed_time().add_minutes(-60),
        })
        .await
        .unwrap();
    for path in [
        format!("/enroll/apple/{expired_token}"),
        format!("/enroll/apple/{expired_token}/profile"),
    ] {
        let (status, _, body) = get(&app, &path).await;
        assert_eq!(status, StatusCode::GONE, "{path}: {body}");
        assert_eq!(json(&body)["code"], "enrollment-expired", "{path}: {body}");
    }

    // Apple MDM check-in, command results and asset downloads all verify the
    // CMS Mdm-Signature header before reading the request payload.
    for method in ["GET", "POST", "PUT"] {
        let (status, _, body) = send(&app, method, "/mdm/apple/mdm", &[], None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{method}: {body}");
        assert_eq!(json(&body)["code"], "missing-signature", "{method}: {body}");
        let (status, _, body) = send(
            &app,
            method,
            "/mdm/apple/mdm",
            &[("mdm-signature", "not base64!")],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{method}: {body}");
        assert_eq!(json(&body)["code"], "invalid-signature", "{method}: {body}");
    }
    let (status, _, body) = get(&app, "/mdm/apple/assets/policy-1").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(json(&body)["code"], "missing-signature");
    let (status, _, body) = get_headers(
        &app,
        "/mdm/apple/assets/policy-1",
        &[("mdm-signature", "AAAA")],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(json(&body)["code"], "invalid-signature");

    // The Android management SSE endpoint requires a client certificate before
    // holding the connection open.
    let uri: http::Uri = "https://mdm.test/mdm/v1/events".parse().unwrap();
    let response = handle_request(
        &app.state,
        ListenerKind::Normal,
        None,
        &http::Method::GET,
        &uri,
        &http::HeaderMap::new(),
        Bytes::new(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let body = http_body_util::BodyExt::collect(response.into_body())
        .await
        .unwrap()
        .to_bytes();
    let body = body_text(&body);
    assert!(body.contains("client-certificate-required"), "{body}");
}
