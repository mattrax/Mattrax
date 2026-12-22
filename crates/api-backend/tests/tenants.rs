#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! Creating, listing, deleting, restoring and purging tenants.

#![allow(clippy::unwrap_used)]

use mttx_api::Registration;
use mttx_domain::Tenant;
use mttx_testkit::{StatusCode, TestResponseExt as _, TestServer, TestTenant, all_scopes};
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

async fn create_tenant(
    server: &TestServer,
    token: &str,
    body: Value,
) -> mttx_testkit::TestResponse {
    server
        .post("/api/v1/tenants")
        .bearer(token)
        .json(&body)
        .send()
        .await
}

fn tenant_path(tenant: &TestTenant) -> String {
    format!("/api/v1/tenants/{}", tenant.id)
}

#[tokio::test]
async fn admin_token_creates_tenant_and_grants_owner_tokens_that_work() {
    let server = admin_server().await;

    let created = create_tenant(
        &server,
        ADMIN_TOKEN,
        json!({ "name": "  Acme  ", "owner_email": "Owner@Example.test" }),
    )
    .await
    .assert_status(StatusCode::CREATED)
    .json_value();

    assert_eq!(created["tenant"]["name"], "Acme");
    let tenant_id = created["tenant"]["id"].as_str().unwrap();
    let grant = &created["owner_grant"];
    assert_eq!(grant["token_type"], "Bearer");
    let access = grant["access_token"].as_str().unwrap();
    let refresh = grant["refresh_token"].as_str().unwrap();

    server
        .get(format!("/api/v1/tenants/{tenant_id}"))
        .bearer(access)
        .send()
        .await
        .assert_status(StatusCode::OK);
    let me = server
        .get("/api/v1/me")
        .bearer(access)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(me["account"]["email"], "owner@example.test");

    let refreshed = server
        .post("/oauth/token")
        .form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
            ("client_id", "mttx-cli"),
        ])
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    server
        .get(format!("/api/v1/tenants/{tenant_id}"))
        .bearer(refreshed["access_token"].as_str().unwrap())
        .send()
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn admin_registration_requires_owner_email() {
    let server = admin_server().await;

    let problem = create_tenant(&server, ADMIN_TOKEN, json!({ "name": "Acme" }))
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-tenant")
        .json_value();
    assert_eq!(problem["issues"][0]["pointer"], "/owner_email");
}

#[tokio::test]
async fn admin_registration_rejects_other_tokens() {
    let server = admin_server().await;
    let account = server.tenant().await;
    let body = json!({ "name": "Acme", "owner_email": "owner@example.test" });

    for token in [
        "wrong-admin-token",
        &ADMIN_TOKEN[..ADMIN_TOKEN.len() - 1],
        &format!("{ADMIN_TOKEN}x"),
        &account.token,
    ] {
        create_tenant(&server, token, body.clone())
            .await
            .assert_status(StatusCode::UNAUTHORIZED);
    }
    server
        .post("/api/v1/tenants")
        .json(&body)
        .send()
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn disabled_registration_rejects_every_caller() {
    let server = TestServer::builder()
        .admin_token(ADMIN_TOKEN)
        .registration(Registration::Disabled)
        .build()
        .await;
    let account = server.tenant().await;

    for token in [ADMIN_TOKEN, account.token.as_str()] {
        create_tenant(
            &server,
            token,
            json!({ "name": "Acme", "owner_email": "owner@example.test" }),
        )
        .await
        .assert_error(StatusCode::FORBIDDEN, "registration-disabled");
    }
}

#[tokio::test]
async fn open_registration_makes_the_caller_owner_without_a_grant() {
    let server = open_server().await;
    let caller = server.tenant().await;

    let created = create_tenant(
        &server,
        &caller.token,
        json!({ "name": "Globex", "owner_email": "someone-else@example.test" }),
    )
    .await
    .assert_status(StatusCode::CREATED)
    .json_value();

    assert!(created["owner_grant"].is_null());
    let tenant_id = created["tenant"]["id"].as_str().unwrap();
    server
        .get(format!("/api/v1/tenants/{tenant_id}"))
        .bearer(&caller.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn open_registration_requires_tenants_write_scope() {
    let server = open_server().await;
    let caller = server.tenant().await;
    let read_only = server.token_for(&caller.owner, "tenants:read").await;

    create_tenant(&server, &read_only, json!({ "name": "Globex" }))
        .await
        .assert_status(StatusCode::FORBIDDEN);
    server
        .post("/api/v1/tenants")
        .json(json!({ "name": "Globex" }))
        .send()
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn tenant_name_must_be_between_1_and_200_characters() {
    let server = open_server().await;
    let caller = server.tenant().await;

    for name in [String::new(), " \t ".to_owned(), "a".repeat(201)] {
        create_tenant(&server, &caller.token, json!({ "name": name }))
            .await
            .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-tenant");
    }
    // The limit counts characters, not UTF-8 bytes.
    for name in ["a".repeat(200), "é".repeat(200), "x".to_owned()] {
        let created = create_tenant(&server, &caller.token, json!({ "name": name }))
            .await
            .assert_status(StatusCode::CREATED)
            .json_value();
        assert_eq!(created["tenant"]["name"], name.as_str());
    }
}

#[tokio::test]
async fn account_can_own_at_most_five_active_tenants() {
    let server = open_server().await;
    let first = server.tenant().await;

    for index in 2..=5 {
        create_tenant(
            &server,
            &first.token,
            json!({ "name": format!("Tenant {index}") }),
        )
        .await
        .assert_status(StatusCode::CREATED);
    }
    create_tenant(&server, &first.token, json!({ "name": "Tenant 6" }))
        .await
        .assert_error(StatusCode::FORBIDDEN, "tenant-limit-reached");

    server
        .delete(tenant_path(&first))
        .bearer(&first.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
    create_tenant(&server, &first.token, json!({ "name": "Tenant 6" }))
        .await
        .assert_status(StatusCode::CREATED);
}

#[tokio::test]
async fn admin_created_tenants_count_towards_the_owners_limit() {
    let server = admin_server().await;
    let body = json!({ "name": "Acme", "owner_email": "busy@example.test" });

    for _ in 0..5 {
        create_tenant(&server, ADMIN_TOKEN, body.clone())
            .await
            .assert_status(StatusCode::CREATED);
    }
    create_tenant(&server, ADMIN_TOKEN, body)
        .await
        .assert_error(StatusCode::FORBIDDEN, "tenant-limit-reached");
}

#[tokio::test]
async fn list_tenants_shows_only_the_callers_tenants() {
    let server = TestServer::new().await;
    let acme = server.tenant_named("Acme").await;
    let globex = server.tenant_named("Globex").await;

    let list = server
        .get("/api/v1/tenants")
        .bearer(&acme.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    let ids: Vec<&str> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tenant| tenant["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [acme.id.as_str()]);
    assert!(!ids.contains(&globex.id.as_str()));
}

#[tokio::test]
async fn deleted_tenant_is_inaccessible_until_restored() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;

    let deleted: Tenant = server
        .delete(tenant_path(&tenant))
        .bearer(&tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json();
    let deleted_at = deleted.deleted_at.expect("deleted_at is set");
    assert_eq!(deleted.restore_by, Some(deleted_at.add_days(30)));

    for path in [
        tenant_path(&tenant),
        format!("{}/secrets", tenant_path(&tenant)),
        format!("{}/deployments", tenant_path(&tenant)),
        format!("{}/devices", tenant_path(&tenant)),
    ] {
        server
            .get(&path)
            .bearer(&tenant.token)
            .send()
            .await
            .assert_status(StatusCode::NOT_FOUND);
    }
    server
        .put(format!("{}/secrets/db", tenant_path(&tenant)))
        .bearer(&tenant.token)
        .json(json!({ "value": "x" }))
        .send()
        .await
        .assert_status(StatusCode::NOT_FOUND);

    let active = list_tenant_ids(&server, &tenant, false).await;
    assert!(active.is_empty());
    let all = list_tenant_ids(&server, &tenant, true).await;
    assert_eq!(all, [tenant.id.as_str()]);

    let restored: Tenant = server
        .post(format!("{}/restore", tenant_path(&tenant)))
        .bearer(&tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json();
    assert_eq!(restored.deleted_at, None);
    assert_eq!(restored.restore_by, None);
    server
        .get(tenant_path(&tenant))
        .bearer(&tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn tenant_sso_tokens_cannot_list_or_restore_the_accounts_tenants() {
    let server = TestServer::new().await;
    let acme = server.tenant_named("Acme").await;
    let globex = server.tenant_named("Globex").await;
    server
        .delete(tenant_path(&acme))
        .bearer(&acme.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
    let forged = server
        .sso_token_for(&acme.owner, &all_scopes(), &format!("{}~okta", globex.id))
        .await;

    for include_deleted in ["false", "true"] {
        server
            .get(format!("/api/v1/tenants?include_deleted={include_deleted}"))
            .bearer(&forged)
            .send()
            .await
            .assert_error(StatusCode::FORBIDDEN, "global-identity-required");
    }
    server
        .post(format!("{}/restore", tenant_path(&acme)))
        .bearer(&forged)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "global-identity-required");
    assert!(list_tenant_ids(&server, &acme, false).await.is_empty());
}

#[tokio::test]
async fn tenant_sso_tokens_cannot_create_tenants_with_open_registration() {
    let server = open_server().await;
    let globex = server.tenant_named("Globex").await;
    let victim = mttx_testkit::unique_email("victim");
    let forged = server
        .sso_token_for(&victim, &all_scopes(), &format!("{}~okta", globex.id))
        .await;

    create_tenant(&server, &forged, json!({ "name": "Owned by victim" }))
        .await
        .assert_error(StatusCode::FORBIDDEN, "global-identity-required");
    assert!(
        server
            .depot()
            .tenant_list_for(&victim, true)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn server_wide_sso_tokens_can_list_tenants() {
    let server = TestServer::new().await;
    let acme = server.tenant().await;
    let token = server
        .sso_token_for(&acme.owner, &all_scopes(), "env~oidc")
        .await;

    let list = server
        .get("/api/v1/tenants")
        .bearer(&token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(list["items"][0]["id"], acme.id.as_str());
}

#[tokio::test]
async fn tenant_sso_tokens_can_read_their_own_account() {
    let server = TestServer::new().await;
    let acme = server.tenant().await;
    let token = server
        .sso_token_for(&acme.owner, &all_scopes(), &format!("{}~okta", acme.id))
        .await;

    let me = server
        .get("/api/v1/me")
        .bearer(&token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(me["account"]["email"], acme.owner.as_str());
}

async fn list_tenant_ids(
    server: &TestServer,
    tenant: &TestTenant,
    include_deleted: bool,
) -> Vec<String> {
    let list = server
        .get(format!("/api/v1/tenants?include_deleted={include_deleted}"))
        .bearer(&tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tenant| tenant["id"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn deleting_twice_or_restoring_an_active_tenant_fails() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;

    server
        .post(format!("{}/restore", tenant_path(&tenant)))
        .bearer(&tenant.token)
        .send()
        .await
        .assert_error(StatusCode::CONFLICT, "not-deleted");
    server
        .delete(tenant_path(&tenant))
        .bearer(&tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .delete(tenant_path(&tenant))
        .bearer(&tenant.token)
        .send()
        .await
        .assert_status(StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn only_the_tenants_accounts_can_delete_or_restore_it() {
    let server = TestServer::new().await;
    let acme = server.tenant_named("Acme").await;
    let globex = server.tenant_named("Globex").await;

    server
        .delete(tenant_path(&acme))
        .bearer(&globex.token)
        .send()
        .await
        .assert_status(StatusCode::NOT_FOUND);
    server
        .delete(tenant_path(&acme))
        .bearer(&acme.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .post(format!("{}/restore", tenant_path(&acme)))
        .bearer(&globex.token)
        .send()
        .await
        .assert_status(StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn delete_and_restore_require_tenants_write_scope() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let read_only = server.token_for(&tenant.owner, "tenants:read").await;

    server
        .delete(tenant_path(&tenant))
        .bearer(&read_only)
        .send()
        .await
        .assert_status(StatusCode::FORBIDDEN);
    server
        .delete(tenant_path(&tenant))
        .bearer(&tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .post(format!("{}/restore", tenant_path(&tenant)))
        .bearer(&read_only)
        .send()
        .await
        .assert_status(StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn purge_removes_tenants_whose_restore_window_has_passed() {
    let server = TestServer::new().await;
    let kept = server.tenant_named("Kept").await;
    let purged = server.tenant_named("Purged").await;
    for tenant in [&kept, &purged] {
        server.put_secret(tenant, "db", "hunter2").await;
        server
            .upload_file(tenant, tenant.id.as_str().as_bytes())
            .await;
    }
    server
        .delete(tenant_path(&purged))
        .bearer(&purged.token)
        .send()
        .await
        .assert_status(StatusCode::OK);

    // Still inside the 30 day restore window: nothing happens.
    let now = mttx_testkit::now();
    mttx_api_backend::purge::purge_due(&server.state, now.add_days(29)).await;
    assert!(!stored_keys(&server, &purged).await.is_empty());

    mttx_api_backend::purge::purge_due(&server.state, now.add_days(31)).await;
    assert!(stored_keys(&server, &purged).await.is_empty());
    assert_eq!(
        list_tenant_ids(&server, &purged, true).await,
        Vec::<String>::new()
    );
    server
        .post(format!("{}/restore", tenant_path(&purged)))
        .bearer(&purged.token)
        .send()
        .await
        .assert_status(StatusCode::NOT_FOUND);

    assert!(!stored_keys(&server, &kept).await.is_empty());
    let secrets = server
        .get(format!("{}/secrets", tenant_path(&kept)))
        .bearer(&kept.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(secrets["items"].as_array().unwrap().len(), 1);
}

async fn stored_keys(server: &TestServer, tenant: &TestTenant) -> Vec<String> {
    server
        .state
        .storage
        .list(&format!("tenants/{}/", tenant.id))
        .await
        .unwrap()
        .into_iter()
        .map(|file| file.key)
        .collect()
}
