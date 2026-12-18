//! Creating, listing, deleting, restoring and purging tenants.

#![allow(clippy::unwrap_used)]

use mttx_api::Registration;
use mttx_domain::{Tenant, Timestamp};
use mttx_testkit::{StatusCode as Code, TestResponse, TestServer, TestTenant};
use serde_json::{Value, json};

const ADMIN_TOKEN: &str = "admin-token-for-tests";

async fn admin_server() -> TestServer {
    TestServer::builder()
        .admin_token(ADMIN_TOKEN)
        .registration(Registration::Admin)
        .build()
        .await
}

async fn open_server() -> TestServer {
    TestServer::builder()
        .registration(Registration::Open)
        .build()
        .await
}

async fn create_tenant(s: &TestServer, token: &str, body: Value) -> TestResponse {
    s.post("/api/v1/tenants")
        .bearer(token)
        .json(&body)
        .send()
        .await
}

async fn list_ids(s: &TestServer, t: &TestTenant, deleted: bool) -> Vec<String> {
    let p = format!("/api/v1/tenants?include_deleted={deleted}");
    let list = t.get(s, p).value_status(Code::OK).await;
    list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap().to_owned())
        .collect()
}

async fn stored_keys(s: &TestServer, t: &TestTenant) -> Vec<String> {
    let keys = s
        .state
        .storage
        .list(&format!("tenants/{}/", t.id))
        .await
        .unwrap();
    keys.into_iter().map(|f| f.key).collect()
}

#[tokio::test]
async fn admin_token_creates_tenant_and_grants_owner_tokens_that_work() {
    let s = admin_server().await;
    let body = json!({ "name": "  Acme  ", "owner_email": "Owner@Example.test" });
    let created = create_tenant(&s, ADMIN_TOKEN, body)
        .await
        .created()
        .json_value();
    assert_eq!(created["tenant"]["name"], "Acme");
    let id = created["tenant"]["id"].as_str().unwrap();
    let grant = &created["owner_grant"];
    assert_eq!(grant["token_type"], "Bearer");
    let access = grant["access_token"].as_str().unwrap();
    let refresh = grant["refresh_token"].as_str().unwrap();

    s.get(format!("/api/v1/tenants/{id}"))
        .bearer(access)
        .status(Code::OK)
        .await;
    let me = s
        .get("/api/v1/me")
        .bearer(access)
        .value_status(Code::OK)
        .await;
    assert_eq!(me["account"]["email"], "owner@example.test");

    let fields = [
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh),
        ("client_id", "mttx-cli"),
    ];
    let refreshed = s
        .post("/oauth/token")
        .form(&fields)
        .value_status(Code::OK)
        .await;
    let token = refreshed["access_token"].as_str().unwrap();
    s.get(format!("/api/v1/tenants/{id}"))
        .bearer(token)
        .status(Code::OK)
        .await;
}

#[tokio::test]
async fn admin_registration_requires_owner_email() {
    let s = admin_server().await;
    let problem = create_tenant(&s, ADMIN_TOKEN, json!({ "name": "Acme" }))
        .await
        .assert_error(Code::UNPROCESSABLE_ENTITY, "invalid-tenant")
        .json_value();
    assert_eq!(problem["issues"][0]["pointer"], "/owner_email");
}

#[tokio::test]
async fn admin_registration_rejects_other_tokens() {
    let s = admin_server().await;
    let account = s.tenant().await;
    let body = json!({ "name": "Acme", "owner_email": "owner@example.test" });
    let short = &ADMIN_TOKEN[..ADMIN_TOKEN.len() - 1];
    let extended = format!("{ADMIN_TOKEN}x");
    for token in ["wrong-admin-token", short, &extended, &account.token] {
        create_tenant(&s, token, body.clone())
            .await
            .assert_status(Code::UNAUTHORIZED);
    }
    s.post("/api/v1/tenants")
        .json(&body)
        .status(Code::UNAUTHORIZED)
        .await;
}

#[tokio::test]
async fn disabled_registration_rejects_every_caller() {
    let s = TestServer::builder()
        .admin_token(ADMIN_TOKEN)
        .registration(Registration::Disabled)
        .build()
        .await;
    let account = s.tenant().await;
    for token in [ADMIN_TOKEN, account.token.as_str()] {
        let body = json!({ "name": "Acme", "owner_email": "owner@example.test" });
        create_tenant(&s, token, body)
            .await
            .assert_error(Code::FORBIDDEN, "registration-disabled");
    }
}

#[tokio::test]
async fn open_registration_makes_the_caller_owner_without_a_grant() {
    let s = open_server().await;
    let caller = s.tenant().await;
    let body = json!({ "name": "Globex", "owner_email": "someone-else@example.test" });
    let created = create_tenant(&s, &caller.token, body)
        .await
        .created()
        .json_value();
    assert!(created["owner_grant"].is_null());
    let id = created["tenant"]["id"].as_str().unwrap();
    s.get(format!("/api/v1/tenants/{id}"))
        .bearer(&caller.token)
        .status(Code::OK)
        .await;
}

#[tokio::test]
async fn open_registration_requires_tenants_write_scope() {
    let s = open_server().await;
    let caller = s.tenant().await;
    let read_only = s.token_for(&caller.owner, "tenants:read").await;
    create_tenant(&s, &read_only, json!({ "name": "Globex" }))
        .await
        .assert_status(Code::FORBIDDEN);
    s.post("/api/v1/tenants")
        .json(&json!({ "name": "Globex" }))
        .status(Code::UNAUTHORIZED)
        .await;
}

#[tokio::test]
async fn tenant_name_must_be_between_1_and_200_characters() {
    let s = open_server().await;
    let caller = s.tenant().await;
    for name in [String::new(), " \t ".to_owned(), "a".repeat(201)] {
        let body = json!({ "name": name });
        create_tenant(&s, &caller.token, body)
            .await
            .assert_error(Code::UNPROCESSABLE_ENTITY, "invalid-tenant");
    }
    // The limit counts characters, not UTF-8 bytes.
    for name in ["a".repeat(200), "é".repeat(200), "x".to_owned()] {
        let body = json!({ "name": name });
        let created = create_tenant(&s, &caller.token, body)
            .await
            .created()
            .json_value();
        assert_eq!(created["tenant"]["name"], name.as_str());
    }
}

#[tokio::test]
async fn account_can_own_at_most_five_active_tenants() {
    let s = open_server().await;
    let first = s.tenant().await;
    for i in 2..=5 {
        let body = json!({ "name": format!("Tenant {i}") });
        create_tenant(&s, &first.token, body).await.created();
    }
    let body = json!({ "name": "Tenant 6" });
    create_tenant(&s, &first.token, body.clone())
        .await
        .assert_error(Code::FORBIDDEN, "tenant-limit-reached");
    // Deleted tenants do not count towards the limit.
    first.delete(&s, first.path("")).status(Code::OK).await;
    create_tenant(&s, &first.token, body).await.created();
}

#[tokio::test]
async fn admin_created_tenants_count_towards_the_owners_limit() {
    let s = admin_server().await;
    let body = json!({ "name": "Acme", "owner_email": "busy@example.test" });
    for _ in 0..5 {
        create_tenant(&s, ADMIN_TOKEN, body.clone()).await.created();
    }
    create_tenant(&s, ADMIN_TOKEN, body)
        .await
        .assert_error(Code::FORBIDDEN, "tenant-limit-reached");
}

#[tokio::test]
async fn list_tenants_shows_only_the_callers_tenants() {
    let s = TestServer::new().await;
    let acme = s.tenant_named("Acme").await;
    let globex = s.tenant_named("Globex").await;
    let ids = list_ids(&s, &acme, false).await;
    assert_eq!(ids, [acme.id.as_str().to_owned()]);
    assert!(!ids.contains(&globex.id.as_str().to_owned()));
}

#[tokio::test]
async fn deleted_tenant_is_inaccessible_until_restored() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    let deleted: Tenant = t.delete(&s, t.path("")).json_status(Code::OK).await;
    let at = deleted.deleted_at.expect("deleted_at is set");
    assert_eq!(deleted.restore_by, Some(at.add_days(30)));
    for suffix in ["", "/secrets", "/deployments", "/devices"] {
        t.get(&s, t.path(suffix)).status(Code::NOT_FOUND).await;
    }
    t.put(&s, t.path("/secrets/db"))
        .json(&json!({ "value": "x" }))
        .status(Code::NOT_FOUND)
        .await;
    assert!(list_ids(&s, &t, false).await.is_empty());
    assert_eq!(list_ids(&s, &t, true).await, [t.id.as_str().to_owned()]);
    let restored: Tenant = t.post(&s, t.path("/restore")).json_status(Code::OK).await;
    assert_eq!((restored.deleted_at, restored.restore_by), (None, None));
    t.get(&s, t.path("")).status(Code::OK).await;
}

#[tokio::test]
async fn delete_and_restore_need_ownership_and_scope() {
    let s = TestServer::new().await;
    let acme = s.tenant_named("Acme").await;
    let globex = s.tenant_named("Globex").await;
    let read_only = s.token_for(&acme.owner, "tenants:read").await;
    // Restoring an active tenant fails.
    acme.post(&s, acme.path("/restore"))
        .error(Code::CONFLICT, "not-deleted")
        .await;
    // Another tenant's account cannot delete it.
    globex
        .delete(&s, acme.path(""))
        .status(Code::NOT_FOUND)
        .await;
    // The owner needs tenants:write.
    s.delete(acme.path(""))
        .bearer(&read_only)
        .status(Code::FORBIDDEN)
        .await;
    acme.delete(&s, acme.path("")).status(Code::OK).await;
    // Deleting twice fails and another tenant still cannot restore it.
    acme.delete(&s, acme.path("")).status(Code::NOT_FOUND).await;
    globex
        .post(&s, acme.path("/restore"))
        .status(Code::NOT_FOUND)
        .await;
    s.post(acme.path("/restore"))
        .bearer(&read_only)
        .status(Code::FORBIDDEN)
        .await;
}

#[tokio::test]
async fn purge_removes_tenants_whose_restore_window_has_passed() {
    let s = TestServer::new().await;
    let kept = s.tenant_named("Kept").await;
    let purged = s.tenant_named("Purged").await;
    for t in [&kept, &purged] {
        s.put_secret(t, "db", "hunter2").await;
        s.upload_file(t, t.id.as_str().as_bytes()).await;
    }
    purged.delete(&s, purged.path("")).status(Code::OK).await;

    // Still inside the 30 day restore window: nothing happens.
    let now = Timestamp::now();
    mttx_api_backend::purge::purge_due(&s.state, now.add_days(29)).await;
    assert!(!stored_keys(&s, &purged).await.is_empty());
    mttx_api_backend::purge::purge_due(&s.state, now.add_days(31)).await;
    assert!(stored_keys(&s, &purged).await.is_empty());
    assert!(list_ids(&s, &purged, true).await.is_empty());
    purged
        .post(&s, purged.path("/restore"))
        .status(Code::NOT_FOUND)
        .await;

    // Other tenants are untouched.
    assert!(!stored_keys(&s, &kept).await.is_empty());
    let secrets: Value = kept
        .get(&s, kept.path("/secrets"))
        .json_status(Code::OK)
        .await;
    assert_eq!(secrets["items"].as_array().unwrap().len(), 1);
}
