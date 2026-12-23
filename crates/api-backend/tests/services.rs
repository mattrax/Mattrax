#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! Tenant links to Mattrax Cloud Services, driven through the API against a
//! fake Services HTTP server: the approval, its callback, unlinking, the
//! heartbeat and synchronous APNs signing.

#[path = "common/links.rs"]
mod links;

use links::{approval_state, complete_callback, complete_response, linked_tenant, start_link};
use mttx_api::StartAppleApnsResponse;
use mttx_depot::TenantServiceLinkStatus;
use mttx_testkit::{FakeHttp, FakeResponse, StatusCode, TestResponseExt as _, TestServer};
use serde_json::json;

#[tokio::test]
async fn start_link_returns_an_approval_for_this_origin() {
    let fake = FakeHttp::start().await;
    let server = TestServer::builder().services_url(fake.url()).build().await;
    let tenant = server.tenant().await;

    let started = start_link(&server, &tenant, None).await;

    let approval = url::Url::parse(&started.approve_url).unwrap();
    assert!(
        started
            .approve_url
            .starts_with(&format!("{}/services/link?", fake.url()))
    );
    let origin = approval
        .query_pairs()
        .find(|(name, _)| name == "origin")
        .unwrap()
        .1
        .into_owned();
    assert_eq!(origin, server.state.base_url());
    assert!(approval.query_pairs().any(|(name, _)| name == "key_sha256"));
    assert!(
        server
            .depot()
            .tenant_service_link_get(&tenant.id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn start_link_is_refused_when_services_are_off() {
    let server = TestServer::builder()
        .services_url("off")
        .server_oidc("https://idp.example.test", "mattrax")
        .build()
        .await;
    let tenant = server.tenant().await;

    server
        .post_as(
            format!("/api/v1/tenants/{}/services/link", tenant.id),
            &tenant.token,
        )
        .json(json!({}))
        .send()
        .await
        .assert_error(StatusCode::CONFLICT, "services-off");
}

#[tokio::test]
async fn callback_links_the_tenant_and_returns_to_its_page() {
    let fake = FakeHttp::start().await;
    let server = TestServer::builder().services_url(fake.url()).build().await;
    let tenant = server.tenant().await;
    let started = start_link(&server, &tenant, Some(&format!("/t/{}/devices", tenant.id))).await;
    fake.enqueue(complete_response("tl_test", false, tenant.owner.as_str()));

    let location =
        complete_callback(&server, &approval_state(&started.approve_url), "code-1").await;

    assert_eq!(location, format!("/t/{}/devices", tenant.id));
    let link = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.status, TenantServiceLinkStatus::Active);
    assert_eq!(link.link_id, "tl_test");
    let complete = fake
        .requests()
        .into_iter()
        .find(|request| request.path.ends_with("/tenant-links/complete"))
        .unwrap();
    assert_eq!(complete.json()["code"], "code-1");
    assert_eq!(complete.json()["origin"], server.state.base_url());
    assert!(complete.json().get("attestation").is_none());
}

#[tokio::test]
async fn callback_is_idempotent_for_the_same_code_and_key() {
    let fake = FakeHttp::start().await;
    let server = TestServer::builder().services_url(fake.url()).build().await;
    let tenant = server.tenant().await;
    let started = start_link(&server, &tenant, None).await;
    let state = approval_state(&started.approve_url);
    fake.enqueue(complete_response("tl_test", false, tenant.owner.as_str()));
    fake.enqueue(complete_response("tl_test", false, tenant.owner.as_str()));

    complete_callback(&server, &state, "code-1").await;
    complete_callback(&server, &state, "code-1").await;

    let link = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.link_id, "tl_test");
    assert_eq!(link.status, TenantServiceLinkStatus::Active);
}

#[tokio::test]
async fn callback_refuses_an_approval_by_someone_other_than_the_requester() {
    let fake = FakeHttp::start().await;
    let server = TestServer::builder().services_url(fake.url()).build().await;
    let tenant = server.tenant().await;
    let started = start_link(&server, &tenant, Some(&format!("/t/{}", tenant.id))).await;
    fake.enqueue(complete_response(
        "tl_test",
        false,
        "someone-else@example.test",
    ));

    let location =
        complete_callback(&server, &approval_state(&started.approve_url), "code-1").await;

    assert!(
        location.ends_with("link_error=approver_mismatch"),
        "{location}"
    );
    assert!(
        server
            .depot()
            .tenant_service_link_get(&tenant.id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn callback_with_a_forged_state_is_rejected() {
    let server = TestServer::builder()
        .services_url("http://services.invalid")
        .build()
        .await;

    server
        .get("/services/link/callback?code=code-1&state=forged")
        .send()
        .await
        .assert_status(StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn unlink_revokes_at_services_and_removes_the_link() {
    let fake = FakeHttp::start().await;
    let server = TestServer::builder().services_url(fake.url()).build().await;
    let (tenant, _) = linked_tenant(&server, &fake).await;
    fake.enqueue(FakeResponse::status(StatusCode::OK));

    server
        .delete_as(
            format!("/api/v1/tenants/{}/services", tenant.id),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK);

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
async fn heartbeat_records_billing_and_runs_once_per_lease() {
    let fake = FakeHttp::start().await;
    let server = TestServer::builder().services_url(fake.url()).build().await;
    let (tenant, _) = linked_tenant(&server, &fake).await;
    fake.enqueue(FakeResponse::json(
        StatusCode::OK,
        &json!({ "billing_status": "lapsed", "billing_url": "https://mattrax.app/billing" }),
    ));

    mttx_api_backend::services::run_once(&server.state).await;
    mttx_api_backend::services::run_once(&server.state).await;

    let beats = fake
        .requests()
        .into_iter()
        .filter(|r| r.path.ends_with("/tenant-links/me/heartbeat"))
        .count();
    assert_eq!(beats, 1);
    let link = server
        .depot()
        .tenant_service_link_get(&tenant.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(link.billing_status.as_deref(), Some("lapsed"));
    assert_eq!(
        link.billing_url.as_deref(),
        Some("https://mattrax.app/billing")
    );
}

#[tokio::test]
async fn apns_signing_is_synchronous_and_stores_nothing_when_unlinked() {
    let server = TestServer::builder()
        .services_url("http://services.invalid")
        .build()
        .await;
    let tenant = server.tenant().await;

    server
        .post_as(
            format!("/api/v1/tenants/{}/apple/apns/requests", tenant.id),
            &tenant.token,
        )
        .json(json!({ "apple_id": "it@example.test" }))
        .send()
        .await
        .assert_error(StatusCode::CONFLICT, "services-not-linked");
    assert!(
        server
            .depot()
            .apple_apns_request_list(&tenant.id)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn apns_signing_stores_the_signed_request_with_its_plist() {
    let fake = FakeHttp::start().await;
    let server = TestServer::builder().services_url(fake.url()).build().await;
    let (tenant, _) = linked_tenant(&server, &fake).await;
    fake.enqueue(FakeResponse::json(
        StatusCode::OK,
        &json!({ "plist": "<plist/>" }),
    ));

    let started: StartAppleApnsResponse = server
        .post_as(
            format!("/api/v1/tenants/{}/apple/apns/requests", tenant.id),
            &tenant.token,
        )
        .json(json!({ "apple_id": "it@example.test" }))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json();

    assert!(!started.csr_fingerprint.is_empty());
    let records = server
        .depot()
        .apple_apns_request_list(&tenant.id)
        .await
        .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].id, started.id);
    assert_eq!(records[0].state, "signed");
}

#[tokio::test]
async fn apns_signing_reports_billing_required_without_storing_a_request() {
    let fake = FakeHttp::start().await;
    let server = TestServer::builder().services_url(fake.url()).build().await;
    let (tenant, _) = linked_tenant(&server, &fake).await;
    fake.enqueue(
        FakeResponse::json(StatusCode::PAYMENT_REQUIRED, &json!({ "code": "billing-required", "message": "pay", "billing_url": "https://mattrax.app/billing" })),
    );

    server
        .post_as(
            format!("/api/v1/tenants/{}/apple/apns/requests", tenant.id),
            &tenant.token,
        )
        .json(json!({ "apple_id": "it@example.test" }))
        .send()
        .await
        .assert_error(StatusCode::PAYMENT_REQUIRED, "billing-required");
    assert!(
        server
            .depot()
            .apple_apns_request_list(&tenant.id)
            .await
            .unwrap()
            .is_empty()
    );
}
