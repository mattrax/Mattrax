#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! Mattrax Cloud mode: every link completion is attested by the platform key,
//! a link Cloud Services doesn't host is refused, and a cloud tenant can't be unlinked.

#[path = "common/links.rs"]
mod links;

use links::{approval_state, complete_callback, complete_response, start_link};
use mttx_services_sdk::SigningKey;
use mttx_testkit::{FakeHttp, FakeResponse, StatusCode, TestResponseExt as _, TestServer};
use serde_json::json;

fn platform_key() -> SigningKey {
    SigningKey::from_seed(&[7u8; 32]).unwrap()
}

async fn cloud_server(fake: &FakeHttp) -> TestServer {
    let key = platform_key().to_pkcs8_base64().unwrap();
    TestServer::builder()
        .services_url(fake.url())
        .cloud_platform_key(key)
        .build()
        .await
}

#[tokio::test]
async fn cloud_completions_carry_an_attestation_from_the_platform_key() {
    let fake = FakeHttp::start().await;
    let server = cloud_server(&fake).await;
    let tenant = server.tenant().await;
    let started = start_link(&server, &tenant, None).await;
    fake.enqueue(complete_response("tl_test", true, tenant.owner.as_str()));

    complete_callback(&server, &approval_state(&started.approve_url), "code-1").await;

    let complete = fake
        .requests()
        .into_iter()
        .find(|request| request.path.ends_with("/tenant-links/complete"))
        .unwrap();
    let attestation = &complete.json()["attestation"];
    assert_eq!(attestation["key_id"], platform_key().fingerprint());
    assert!(attestation["signature"].is_string());
}

#[tokio::test]
async fn cloud_refuses_a_link_that_is_not_hosted_and_revokes_it() {
    let fake = FakeHttp::start().await;
    let server = cloud_server(&fake).await;
    let tenant = server.tenant().await;
    let started = start_link(&server, &tenant, None).await;
    fake.enqueue(complete_response("tl_test", false, tenant.owner.as_str()));
    fake.enqueue(FakeResponse::status(StatusCode::OK));

    let location =
        complete_callback(&server, &approval_state(&started.approve_url), "code-1").await;

    assert!(location.ends_with("link_error=not_hosted"), "{location}");
    assert!(
        server
            .depot()
            .tenant_service_link_get(&tenant.id)
            .await
            .unwrap()
            .is_none()
    );
    let revoke = fake.requests().into_iter().last().unwrap();
    assert!(revoke.path.ends_with("/tenant-links/me"));
}

#[tokio::test]
async fn cloud_tenants_cannot_be_unlinked() {
    let fake = FakeHttp::start().await;
    let server = cloud_server(&fake).await;
    let tenant = server.tenant().await;

    server
        .delete_as(
            format!("/api/v1/tenants/{}/services", tenant.id),
            &tenant.token,
        )
        .send()
        .await
        .assert_error(StatusCode::CONFLICT, "cloud-tenant-always-linked");
}
