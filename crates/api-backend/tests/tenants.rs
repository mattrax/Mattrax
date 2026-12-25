#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! Creating, listing, deleting, restoring and purging tenants.

use mttx_domain::{Actor, DeploymentVersion, Email, Sha256, Tenant, TenantId};
use mttx_testkit::{
    StatusCode, TestCreatorKey, TestResponse, TestResponseExt as _, TestServer, TestTenant,
    minimal_config, new_id, unique_email,
};
use serde_json::{Value, json};

async fn server_with(creators: &str) -> TestServer {
    TestServer::builder()
        .fake_oidc()
        .tenant_creators(creators)
        .build()
        .await
}

async fn server() -> TestServer {
    TestServer::new().await
}

async fn create_tenant(server: &TestServer, body: Value) -> TestResponse {
    server.post("/api/v1/tenants").json(&body).send().await
}

fn key_body(server: &TestServer, key: &TestCreatorKey, tenant: &TenantId, owner: &Email) -> Value {
    json!({
        "tenant_id": tenant,
        "name": "Acme",
        "grant": key.grant(server.public_url(), tenant),
        "config": minimal_config(tenant, owner),
    })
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
async fn a_key_grant_creates_the_tenant_its_genesis_configuration_describes() {
    let key = TestCreatorKey::generate();
    let server = server_with(&key.creators_value()).await;
    let owner = unique_email("owner");
    let tenant_id = new_id::<TenantId>();
    let mut body = key_body(&server, &key, &tenant_id, &owner);
    body["name"] = json!("  Acme  ");

    let created = create_tenant(&server, body)
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();
    assert_eq!(created["tenant"]["id"], tenant_id.as_str());
    assert_eq!(created["tenant"]["name"], "Acme");
    assert_eq!(created["tenant"]["active_deployment"], 1);

    let creator = server
        .depot()
        .tenant_created_by(&tenant_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(creator.provider, "creator-key");
    assert_eq!(creator.subject, key.id());

    let credential = server.session_for(&owner).await;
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
async fn a_services_grant_creates_a_tenant_its_mattrax_account_administers() {
    let server = server_with("services").await;
    let owner = unique_email("owner");
    let tenant_id = new_id::<TenantId>();
    let grant = server.mattrax_idp().services_grant(
        server.public_url(),
        &server.server_key_id().await,
        &tenant_id,
        owner.as_str(),
        owner.as_str(),
    );

    create_tenant(
        &server,
        json!({ "tenant_id": tenant_id, "name": "Acme", "grant": grant }),
    )
    .await
    .assert_status(StatusCode::CREATED);

    let creator = server
        .depot()
        .tenant_created_by(&tenant_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(creator.provider, server.mattrax_identity());
    assert_eq!(creator.subject, owner.as_str());
    let credential = server.session_for(&owner).await;
    server
        .get_as(format!("/api/v1/tenants/{tenant_id}"), &credential)
        .send()
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn retrying_a_creation_returns_the_same_tenant() {
    let key = TestCreatorKey::generate();
    let server = server_with(&key.creators_value()).await;
    let owner = unique_email("owner");
    let tenant_id = new_id::<TenantId>();

    let first = create_tenant(&server, key_body(&server, &key, &tenant_id, &owner))
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();
    let retried = create_tenant(&server, key_body(&server, &key, &tenant_id, &owner))
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();
    assert_eq!(first, retried);
}

#[tokio::test]
async fn a_retry_stores_the_genesis_compilation_a_stopped_creation_left_out() {
    let key = TestCreatorKey::generate();
    let server = server_with(&key.creators_value()).await;
    let owner = unique_email("owner");
    let tenant_id = new_id::<TenantId>();
    let config = minimal_config(&tenant_id, &owner);
    let access = server
        .state
        .compile_access(&config, &Default::default())
        .unwrap();
    let bytes = serde_json::to_vec(&config).unwrap();
    let sha = Sha256::from_bytes(&bytes);
    server
        .state
        .storage
        .put(
            &mttx_api_backend::state::config_key(&tenant_id, &sha),
            &bytes,
        )
        .await
        .unwrap();
    server
        .depot()
        .tenant_create(
            mttx_depot::NewTenant {
                id: tenant_id.clone(),
                name: "Acme".to_owned(),
                enrollment_token: "token".to_owned(),
                created_at: mttx_testkit::now(),
            },
            mttx_depot::NewDeployment {
                config: sha,
                message: Some("genesis".to_owned()),
                secrets: Vec::new(),
                files: Vec::new(),
                warnings: Vec::new(),
            },
            &Actor {
                provider: "creator-key".to_owned(),
                subject: key.id(),
                email: None,
            },
            &access.index_rows(),
        )
        .await
        .unwrap();
    let genesis = DeploymentVersion::new(1).unwrap();
    assert_eq!(
        server
            .depot()
            .deployment_manifest_get(&tenant_id, genesis)
            .await
            .unwrap(),
        None
    );

    create_tenant(&server, key_body(&server, &key, &tenant_id, &owner))
        .await
        .assert_status(StatusCode::CREATED);

    assert!(
        server
            .depot()
            .deployment_manifest_get(&tenant_id, genesis)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn another_creator_cannot_claim_an_existing_tenant_id() {
    let first = TestCreatorKey::generate();
    let second = TestCreatorKey::generate();
    let server = server_with(&format!(
        "{},{}",
        first.creators_value(),
        second.creators_value()
    ))
    .await;
    let owner = unique_email("owner");
    let tenant_id = new_id::<TenantId>();

    create_tenant(&server, key_body(&server, &first, &tenant_id, &owner))
        .await
        .assert_status(StatusCode::CREATED);
    create_tenant(&server, key_body(&server, &second, &tenant_id, &owner))
        .await
        .assert_error(StatusCode::CONFLICT, "tenant-id-taken");
}

fn services_grant_body(
    server_key: &str,
    server: &TestServer,
    subject: &str,
    email: &str,
) -> (TenantId, Value) {
    let tenant_id = new_id::<TenantId>();
    let grant = server.mattrax_idp().services_grant(
        server.public_url(),
        server_key,
        &tenant_id,
        subject,
        email,
    );
    let body = json!({ "tenant_id": tenant_id, "name": "Acme", "grant": grant });
    (tenant_id, body)
}

#[tokio::test]
async fn a_services_grant_needs_a_named_account_or_tenants_write_here() {
    let key = TestCreatorKey::generate();
    let named = unique_email("named");
    let server = server_with(&format!(
        "{},mattrax:email={}",
        key.creators_value(),
        named.as_str().to_ascii_uppercase()
    ))
    .await;
    let server_key = server.server_key_id().await;

    let (_, stranger) =
        services_grant_body(&server_key, &server, "user-1", "stranger@example.test");
    create_tenant(&server, stranger)
        .await
        .assert_error(StatusCode::FORBIDDEN, "creator-not-allowed");

    let (_, allowed) = services_grant_body(&server_key, &server, "user-2", named.as_str());
    create_tenant(&server, allowed)
        .await
        .assert_status(StatusCode::CREATED);

    let existing = server.tenant().await;
    let (_, administrator) =
        services_grant_body(&server_key, &server, "user-3", existing.owner.as_str());
    create_tenant(&server, administrator)
        .await
        .assert_status(StatusCode::CREATED);

    let health = server
        .get("/api/v1/health")
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(
        health["tenant_creation"],
        json!({ "services": true, "any_account": false, "keys": [key.id()] })
    );
}

#[tokio::test]
async fn tenant_creation_is_off_with_none() {
    let key = TestCreatorKey::generate();
    let server = server_with("none").await;
    let tenant_id = new_id::<TenantId>();
    create_tenant(
        &server,
        key_body(&server, &key, &tenant_id, &unique_email("owner")),
    )
    .await
    .assert_error(StatusCode::FORBIDDEN, "tenant-creation-off");
    let health = server
        .get("/api/v1/health")
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(
        health["tenant_creation"],
        json!({ "services": false, "any_account": false, "keys": [] })
    );
}

#[tokio::test]
async fn health_lists_who_may_create_tenants() {
    let key = TestCreatorKey::generate();
    let server = server_with(&format!("services,{}", key.creators_value())).await;
    let health = server
        .get("/api/v1/health")
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(
        health["tenant_creation"],
        json!({ "services": true, "any_account": true, "keys": [key.id()] })
    );
}

#[tokio::test]
async fn only_a_grant_from_a_trusted_creator_for_this_tenant_creates_it() {
    let key = TestCreatorKey::generate();
    let stranger = TestCreatorKey::generate();
    let server = server_with(&key.creators_value()).await;
    let owner = unique_email("owner");
    let tenant_id = new_id::<TenantId>();
    let config = minimal_config(&tenant_id, &owner);

    let refused = [
        stranger.grant(server.public_url(), &tenant_id),
        key.grant(server.public_url(), &new_id::<TenantId>()),
        key.grant("https://another.example.test", &tenant_id),
        server
            .mattrax_idp()
            .id_token(server.public_url(), "user-1", owner.as_str()),
        "not-a-jwt".to_owned(),
    ];
    for grant in refused {
        create_tenant(
            &server,
            json!({ "tenant_id": tenant_id, "name": "Acme", "grant": grant, "config": config }),
        )
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "invalid-grant");
    }
    assert!(
        server
            .depot()
            .tenant_get_any(&tenant_id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_services_grant_bound_to_another_server_key_is_refused() {
    let server = server_with("services").await;
    let tenant_id = new_id::<TenantId>();
    let grant = server.mattrax_idp().services_grant(
        server.public_url(),
        "sha256:0000000000000000000000000000000000000000000000000000000000000000",
        &tenant_id,
        "user-1",
        "user@example.test",
    );
    create_tenant(
        &server,
        json!({ "tenant_id": tenant_id, "name": "Acme", "grant": grant }),
    )
    .await
    .assert_error(StatusCode::UNAUTHORIZED, "invalid-grant");
}

#[tokio::test]
async fn an_id_token_is_never_a_services_grant() {
    let server = server_with("services").await;
    let tenant_id = new_id::<TenantId>();
    let id_token =
        server
            .mattrax_idp()
            .id_token(server.public_url(), "user-1", "user@example.test");
    create_tenant(
        &server,
        json!({ "tenant_id": tenant_id, "name": "Acme", "grant": id_token }),
    )
    .await
    .assert_error(StatusCode::UNAUTHORIZED, "invalid-grant");
}

#[tokio::test]
async fn a_key_grant_needs_a_genesis_configuration() {
    let key = TestCreatorKey::generate();
    let server = server_with(&key.creators_value()).await;
    let tenant_id = new_id::<TenantId>();
    create_tenant(
        &server,
        json!({
            "tenant_id": tenant_id,
            "name": "Acme",
            "grant": key.grant(server.public_url(), &tenant_id),
        }),
    )
    .await
    .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "config-required");
}

#[tokio::test]
async fn a_genesis_configuration_is_validated_like_a_deployment() {
    let key = TestCreatorKey::generate();
    let server = server_with(&key.creators_value()).await;
    let owner = unique_email("owner");
    let tenant_id = new_id::<TenantId>();

    let other_tenant = serde_json::to_value(minimal_config(&new_id::<TenantId>(), &owner)).unwrap();
    let no_administrator = json!({ "tenant": { "id": tenant_id, "name": "Acme", "access": [] } });
    let mut with_secret = serde_json::to_value(minimal_config(&tenant_id, &owner)).unwrap();
    with_secret["tenant"]["providers"] = json!([{
        "id": "entra",
        "oidc": {
            "issuer": "https://login.example.test",
            "client_id": "client",
            "client_secret": { "$secret": "entra-secret", "version": 1 },
        },
    }]);
    for (config, code) in [
        (other_tenant, "tenant-mismatch"),
        (no_administrator, "sign-in-admin-required"),
        (with_secret, "genesis-secret"),
    ] {
        let problem = create_tenant(
            &server,
            json!({
                "tenant_id": tenant_id,
                "name": "Acme",
                "grant": key.grant(server.public_url(), &tenant_id),
                "config": config,
            }),
        )
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-config")
        .json_value();
        let codes: Vec<&str> = problem["issues"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|issue| issue["code"].as_str())
            .collect();
        assert!(codes.contains(&code), "{code} not in {codes:?}");
    }
    assert!(
        server
            .depot()
            .tenant_get_any(&tenant_id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn tenant_name_must_be_between_1_and_200_characters() {
    let key = TestCreatorKey::generate();
    let server = server_with(&key.creators_value()).await;
    let owner = unique_email("owner");

    for name in [String::new(), " \t ".to_owned(), "a".repeat(201)] {
        let tenant_id = new_id::<TenantId>();
        let mut body = key_body(&server, &key, &tenant_id, &owner);
        body["name"] = json!(name);
        create_tenant(&server, body)
            .await
            .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-tenant");
    }
    for name in ["a".repeat(200), "é".repeat(200), "x".to_owned()] {
        let tenant_id = new_id::<TenantId>();
        let mut body = key_body(&server, &key, &tenant_id, &owner);
        body["name"] = json!(name);
        let created = create_tenant(&server, body)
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
            "provider": "mattrax",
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
            "provider": "mattrax",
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
