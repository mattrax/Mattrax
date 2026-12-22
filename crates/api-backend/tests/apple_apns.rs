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
use mttx_domain::{Email, Permission};
use mttx_testkit::{
    APPLE_TOPIC, ApnsIdentity, AppleTenant, FakeHttp, StatusCode, TestResponse, TestResponseExt,
    TestServer, unique_email,
};

const LOGIN_CLAIM: &str = "groups=mattrax-users";

async fn with_services() -> (TestServer, FakeHttp, AppleTenant) {
    let services = FakeHttp::start().await;
    let server = TestServer::builder()
        .login_claim(LOGIN_CLAIM)
        .services_url(services.url())
        .build()
        .await;
    let apple = server.apple_tenant().await;
    (server, services, apple)
}

async fn status(server: &TestServer, apple: &AppleTenant) -> AppleApnsStatus {
    server
        .get_as(
            format!("/api/v1/tenants/{}/apple/apns", apple.id()),
            apple.token(),
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json()
}

fn expect(response: TestResponse, granted: bool, status: StatusCode, code: &str) {
    if granted {
        response.assert_error(status, code);
    } else {
        response.assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
    }
}

#[tokio::test]
async fn apns_endpoints_need_the_apns_permissions() {
    let services = FakeHttp::start().await;
    let server = TestServer::builder()
        .login_claim(LOGIN_CLAIM)
        .services_url(services.url())
        .build()
        .await;
    let holders: Vec<(Email, Permission)> = Permission::ALL
        .iter()
        .map(|permission| (unique_email("holder"), *permission))
        .collect();
    let apple = server
        .apple_tenant_with(|config| {
            for (index, (email, permission)) in holders.iter().enumerate() {
                let role = format!("role-{index}");
                config
                    .tenant
                    .roles
                    .insert(role.clone(), vec![permission.name().to_owned()]);
                config.tenant.access.push(
                    serde_json::from_value(serde_json::json!({
                        "provider": "server",
                        "email": email.as_str(),
                        "role": role,
                    }))
                    .expect("access entry"),
                );
            }
        })
        .await;
    let base = format!("/api/v1/tenants/{}/apple/apns", apple.id());
    let requests = format!("{base}/requests");
    let import = format!("{base}/import");
    let certificate = ApnsIdentity::generate(APPLE_TOPIC).certificate_pem;

    for (email, permission) in &holders {
        let credential = server.session_for(email).await;
        let read = server.get_as(&base, &credential).send().await;
        if *permission == Permission::ApnsRead {
            read.assert_status(StatusCode::OK);
        } else {
            read.assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
        }
        let start = server
            .post_as(&requests, &credential)
            .json(serde_json::json!({"apple_id": "it@example.test"}))
            .send()
            .await;
        expect(
            start,
            *permission == Permission::ApnsWrite,
            StatusCode::SERVICE_UNAVAILABLE,
            "services-signing-unavailable",
        );
        let imported = server
            .post_as(&import, &credential)
            .json(serde_json::json!({"certificate": certificate}))
            .send()
            .await;
        expect(
            imported,
            *permission == Permission::ApnsWrite,
            StatusCode::CONFLICT,
            "no-apns-request",
        );
    }
    assert!(services.requests().is_empty());
}

#[tokio::test]
async fn another_tenants_apns_status_is_forbidden() {
    let (server, _services, apple) = with_services().await;
    let other = server.tenant().await;

    server
        .get_as(
            format!("/api/v1/tenants/{}/apple/apns", other.id),
            apple.token(),
        )
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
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
        .post_as(
            format!("/api/v1/tenants/{}/apple/apns/import", apple.id()),
            apple.token(),
        )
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
        .post_as(
            format!("/api/v1/tenants/{}/apple/apns/requests", apple.id()),
            apple.token(),
        )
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
            .post_as(&import, apple.token())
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
