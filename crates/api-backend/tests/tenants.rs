#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! Creating, listing, deleting, restoring and purging tenants.

use mttx_domain::{Email, Tenant, TenantId};
use mttx_testkit::{
    Credential, DpopKey, StatusCode, TestResponse, TestResponseExt as _, TestServer, TestTenant,
    minimal_config, new_id, unique_email,
};
use serde_json::{Value, json};

async fn server() -> TestServer {
    TestServer::builder()
        .services_url("off")
        .server_oidc("https://sso.example.test", "mattrax")
        .login_claim("email_domain=example.test")
        .build()
        .await
}

async fn create_tenant(server: &TestServer, credential: &Credential, body: Value) -> TestResponse {
    server
        .post_as("/api/v1/tenants", credential)
        .json(&body)
        .send()
        .await
}

fn tenant_path(tenant: &TestTenant) -> String {
    format!("/api/v1/tenants/{}", tenant.id)
}

async fn list_tenant_ids(server: &TestServer, tenant: &TestTenant, deleted: bool) -> Vec<String> {
    let list = server
        .get_as(format!("/api/v1/tenants?deleted={deleted}"), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["tenant"]["id"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn created_tenant_is_active_and_readable_by_its_creator() {
    let server = server().await;
    let credential = server.session_for(&unique_email("owner")).await;
    let tenant_id = new_id::<TenantId>();

    let created = create_tenant(
        &server,
        &credential,
        json!({ "tenant_id": tenant_id, "name": "  Acme  " }),
    )
    .await
    .assert_status(StatusCode::CREATED)
    .json_value();

    assert_eq!(created["status"], "created");
    assert_eq!(created["tenant"]["id"], tenant_id.as_str());
    assert_eq!(created["tenant"]["name"], "Acme");
    assert_eq!(created["tenant"]["active_deployment"], 1);

    let view = server
        .get_as(format!("/api/v1/tenants/{tenant_id}"), &credential)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert!(
        view["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|permission| permission == "deployments:approve")
    );
    assert!(
        view["enrollment_url"]
            .as_str()
            .unwrap()
            .contains("/enroll/")
    );
    assert_eq!(view["warnings"], json!([]));
}

#[tokio::test]
async fn retrying_a_creation_returns_the_same_tenant() {
    let server = server().await;
    let credential = server.session_for(&unique_email("owner")).await;
    let tenant_id = new_id::<TenantId>();
    let body = json!({ "tenant_id": tenant_id, "name": "Acme" });

    let first = create_tenant(&server, &credential, body.clone())
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();
    let retried = create_tenant(&server, &credential, body)
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();

    assert_eq!(first, retried);
    let list = server
        .get_as("/api/v1/tenants", &credential)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn another_requester_cannot_claim_an_existing_tenant_id() {
    let server = server().await;
    let owner = server.session_for(&unique_email("owner")).await;
    let other = server.session_for(&unique_email("other")).await;
    let tenant_id = new_id::<TenantId>();
    let body = json!({ "tenant_id": tenant_id, "name": "Acme" });

    create_tenant(&server, &owner, body.clone())
        .await
        .assert_status(StatusCode::CREATED);
    create_tenant(&server, &other, body)
        .await
        .assert_error(StatusCode::CONFLICT, "tenant-id-taken");
}

#[tokio::test]
async fn tenant_creation_requires_a_session() {
    let server = server().await;
    let body = json!({ "tenant_id": new_id::<TenantId>(), "name": "Acme" });

    server
        .post("/api/v1/tenants")
        .json(&body)
        .send()
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    server
        .post("/api/v1/tenants")
        .header("authorization", "Bearer not-a-session")
        .json(&body)
        .send()
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    let unknown = Credential {
        secret: "not-a-session".to_owned(),
        key: DpopKey::generate(),
    };
    create_tenant(&server, &unknown, body)
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn login_claim_decides_who_can_create_tenants() {
    let server = TestServer::builder()
        .services_url("off")
        .server_oidc("https://sso.example.test", "mattrax")
        .login_claim("email=admin@example.test")
        .build()
        .await;
    let stranger = server.session_for(&unique_email("stranger")).await;
    let admin = server
        .session_for(&Email::parse("admin@example.test").unwrap())
        .await;
    let body = json!({ "tenant_id": new_id::<TenantId>(), "name": "Acme" });

    create_tenant(&server, &stranger, body.clone())
        .await
        .assert_error(StatusCode::FORBIDDEN, "tenant-creation-denied");
    create_tenant(&server, &admin, body)
        .await
        .assert_status(StatusCode::CREATED);
}

#[tokio::test]
async fn tenant_name_must_be_between_1_and_200_characters() {
    let server = server().await;
    let credential = server.session_for(&unique_email("owner")).await;

    for name in [String::new(), " \t ".to_owned(), "a".repeat(201)] {
        create_tenant(
            &server,
            &credential,
            json!({ "tenant_id": new_id::<TenantId>(), "name": name }),
        )
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-tenant");
    }
    for name in ["a".repeat(200), "é".repeat(200), "x".to_owned()] {
        let created = create_tenant(
            &server,
            &credential,
            json!({ "tenant_id": new_id::<TenantId>(), "name": name }),
        )
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();
        assert_eq!(created["tenant"]["name"], name.as_str());
    }
}

#[tokio::test]
async fn list_tenants_shows_only_the_callers_tenants_with_their_permissions() {
    let server = server().await;
    let acme = server.tenant_named("Acme").await;
    let globex = server.tenant_named("Globex").await;

    let ids = list_tenant_ids(&server, &acme, false).await;
    assert_eq!(ids, [acme.id.to_string()]);
    assert!(!ids.contains(&globex.id.to_string()));

    let list = server
        .get_as("/api/v1/tenants", &acme.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert!(
        !list["items"][0]["permissions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn deleted_tenant_is_inaccessible_until_restored() {
    let server = server().await;
    let tenant = server.tenant().await;

    let deleted: Tenant = server
        .delete_as(tenant_path(&tenant), &tenant.token)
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
            .get_as(&path, &tenant.token)
            .send()
            .await
            .assert_status(StatusCode::NOT_FOUND);
    }
    server
        .put_as(
            format!("{}/secrets/db", tenant_path(&tenant)),
            &tenant.token,
        )
        .json(json!({ "value": "x" }))
        .send()
        .await
        .assert_status(StatusCode::NOT_FOUND);

    assert!(list_tenant_ids(&server, &tenant, false).await.is_empty());
    assert_eq!(
        list_tenant_ids(&server, &tenant, true).await,
        [tenant.id.to_string()]
    );

    let restored: Tenant = server
        .post_as(format!("{}/restore", tenant_path(&tenant)), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json();
    assert_eq!(restored.deleted_at, None);
    assert_eq!(restored.restore_by, None);
    server
        .get_as(tenant_path(&tenant), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn deleting_twice_or_restoring_an_active_tenant_fails() {
    let server = server().await;
    let tenant = server.tenant().await;

    server
        .post_as(format!("{}/restore", tenant_path(&tenant)), &tenant.token)
        .send()
        .await
        .assert_error(StatusCode::CONFLICT, "not-deleted");
    server
        .delete_as(tenant_path(&tenant), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .delete_as(tenant_path(&tenant), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn only_the_tenants_administrators_can_delete_or_restore_it() {
    let server = server().await;
    let acme = server.tenant_named("Acme").await;
    let globex = server.tenant_named("Globex").await;

    server
        .delete_as(tenant_path(&acme), &globex.token)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");
    server
        .delete_as(tenant_path(&acme), &acme.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .post_as(format!("{}/restore", tenant_path(&acme)), &globex.token)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");
}

#[tokio::test]
async fn enrollment_url_is_shown_only_to_callers_who_manage_devices() {
    let server = server().await;
    let tenant = server.tenant().await;
    let viewer = unique_email("viewer");
    let viewer_credential = server.session_for(&viewer).await;

    let mut config = minimal_config(&tenant.id, &tenant.owner);
    config
        .tenant
        .roles
        .insert("viewer".to_owned(), vec!["deployments:read".to_owned()]);
    config.tenant.access.push(
        serde_json::from_value(json!({
            "provider": "server",
            "email": viewer.as_str(),
            "role": "viewer",
        }))
        .unwrap(),
    );
    server.activate_config(&tenant.id, &config).await;

    let view = server
        .get_as(tenant_path(&tenant), &viewer_credential)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert!(view["enrollment_url"].is_null());
    assert_eq!(view["actor"]["email"], viewer.as_str());
}

#[tokio::test]
async fn delete_and_restore_require_the_tenants_write_permission() {
    let server = server().await;
    let tenant = server.tenant().await;
    let viewer = unique_email("viewer");
    let viewer_credential = server.session_for(&viewer).await;

    let mut config = minimal_config(&tenant.id, &tenant.owner);
    config
        .tenant
        .roles
        .insert("viewer".to_owned(), vec!["deployments:read".to_owned()]);
    config.tenant.access.push(
        serde_json::from_value(json!({
            "provider": "server",
            "email": viewer.as_str(),
            "role": "viewer",
        }))
        .unwrap(),
    );
    server.activate_config(&tenant.id, &config).await;

    server
        .delete_as(tenant_path(&tenant), &viewer_credential)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
    server
        .delete_as(tenant_path(&tenant), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .post_as(
            format!("{}/restore", tenant_path(&tenant)),
            &viewer_credential,
        )
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
    server
        .post_as(format!("{}/restore", tenant_path(&tenant)), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn purge_removes_tenants_whose_restore_window_has_passed() {
    let server = server().await;
    let kept = server.tenant_named("Kept").await;
    let purged = server.tenant_named("Purged").await;
    for tenant in [&kept, &purged] {
        server.put_secret(tenant, "db", "hunter2").await;
        server
            .upload_file(tenant, tenant.id.as_str().as_bytes())
            .await;
    }
    server
        .delete_as(tenant_path(&purged), &purged.token)
        .send()
        .await
        .assert_status(StatusCode::OK);

    let now = mttx_testkit::now();
    mttx_api_backend::purge::purge_due(&server.state, now.add_days(29)).await;
    assert!(!stored_keys(&server, &purged).await.is_empty());

    mttx_api_backend::purge::purge_due(&server.state, now.add_days(31)).await;
    assert!(stored_keys(&server, &purged).await.is_empty());
    assert!(list_tenant_ids(&server, &purged, true).await.is_empty());
    server
        .post_as(format!("{}/restore", tenant_path(&purged)), &purged.token)
        .send()
        .await
        .assert_status(StatusCode::NOT_FOUND);

    assert!(!stored_keys(&server, &kept).await.is_empty());
    let secrets = server
        .get_as(format!("{}/secrets", tenant_path(&kept)), &kept.token)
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
