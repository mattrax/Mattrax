#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! Secret versioning, soft deletion and how deployments reference secrets.

#![allow(clippy::unwrap_used)]

use mttx_api_backend::identity::config_cache::load_secret_map;
use mttx_domain::{
    DeploymentDetail, DeploymentId, SecretInfo, SecretName, SecretRef, SecretVersion,
};
use mttx_testkit::{
    StatusCode, TestResponse, TestResponseExt as _, TestServer, TestTenant, minimal_config,
    secret_ref,
};
use serde_json::{Value, json};

fn secret_path(tenant: &TestTenant, name: &str) -> String {
    format!("/api/v1/tenants/{}/secrets/{name}", tenant.id)
}

fn name(value: &str) -> SecretName {
    SecretName::parse(value).unwrap()
}

fn base_config(tenant: &TestTenant) -> Value {
    serde_json::to_value(minimal_config(&tenant.id, &tenant.owner)).expect("configuration JSON")
}

async fn list_secrets(server: &TestServer, tenant: &TestTenant, state: &str) -> Vec<SecretInfo> {
    let list = server
        .get_as(
            format!("/api/v1/tenants/{}/secrets?state={state}", tenant.id),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    serde_json::from_value(list["items"].clone()).unwrap()
}

async fn delete_secret(server: &TestServer, tenant: &TestTenant, name: &str) -> TestResponse {
    server
        .delete_as(secret_path(tenant, name), &tenant.token)
        .send()
        .await
}

/// A configuration that references `reference` as the support email.
fn config_with_secret(tenant: &TestTenant, reference: Value) -> Value {
    let mut config = base_config(tenant);
    config["tenant"]["support"] = json!({ "name": "Help", "email": reference });
    config
}

async fn get_deployment(
    server: &TestServer,
    tenant: &TestTenant,
    deployment: &DeploymentId,
) -> DeploymentDetail {
    server
        .get_as(
            format!("/api/v1/tenants/{}/deployments/{deployment}", tenant.id),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json()
}

#[tokio::test]
async fn each_put_appends_the_next_version() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;

    let versions: Vec<u32> = [
        server.create_secret_version(&tenant, "db", "one").await,
        server.create_secret_version(&tenant, "db", "two").await,
        server.create_secret_version(&tenant, "db", "two").await,
    ]
    .iter()
    .map(|info| info.version.get())
    .collect();
    assert_eq!(versions, [1, 2, 3]);

    let secrets = list_secrets(&server, &tenant, "active").await;
    assert_eq!(secrets.len(), 1);
    assert_eq!(secrets[0].name, name("db"));
    assert_eq!(secrets[0].latest_version.get(), 3);
    assert!(secrets[0].updated_at >= secrets[0].created_at);
    assert_eq!(secrets[0].deleted_at, None);
}

#[tokio::test]
async fn list_never_returns_secret_values() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    server
        .create_secret_version(&tenant, "db", "very-secret-value")
        .await;

    for state in ["active", "deleted", "all"] {
        let body = server
            .get_as(
                format!("/api/v1/tenants/{}/secrets?state={state}", tenant.id),
                &tenant.token,
            )
            .send()
            .await
            .assert_status(StatusCode::OK)
            .text();
        assert!(!body.contains("very-secret-value"), "{body}");
    }
}

#[tokio::test]
async fn secret_values_are_limited_to_64_kib_of_text_without_nul() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;

    let largest = "a".repeat(64 * 1024);
    server
        .create_secret_version(&tenant, "large", &largest)
        .await;
    for value in ["a".repeat(64 * 1024 + 1), "before\0after".to_owned()] {
        server
            .post_as(
                format!("{}/versions", secret_path(&tenant, "rejected")),
                &tenant.token,
            )
            .json(json!({ "value": value }))
            .send()
            .await
            .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-secret");
    }
    assert_eq!(list_secrets(&server, &tenant, "all").await.len(), 1);
}

#[tokio::test]
async fn secret_names_must_be_lowercase_slugs() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;

    for valid in ["a", "0db", "wifi_password-2", &"a".repeat(63)] {
        server.create_secret_version(&tenant, valid, "x").await;
    }
    for invalid in [
        "Upper",
        "-leading",
        "_leading",
        "has.dot",
        "%2E%2E",
        &"a".repeat(64),
    ] {
        let response = server
            .post_as(
                format!("{}/versions", secret_path(&tenant, invalid)),
                &tenant.token,
            )
            .json(json!({ "value": "x" }))
            .send()
            .await;
        assert!(
            response.status.is_client_error(),
            "PUT secret '{invalid}' returned {}: {}",
            response.status,
            response.text()
        );
    }
    assert_eq!(list_secrets(&server, &tenant, "all").await.len(), 4);
}

#[tokio::test]
async fn secrets_with_the_same_name_are_separate_per_tenant() {
    let server = TestServer::new().await;
    let acme = server.tenant_named("Acme").await;
    let globex = server.tenant_named("Globex").await;

    server.create_secret_version(&acme, "db", "acme-1").await;
    server.create_secret_version(&acme, "db", "acme-2").await;
    assert_eq!(
        server
            .create_secret_version(&globex, "db", "globex-1")
            .await
            .version
            .get(),
        1
    );

    delete_secret(&server, &globex, "db")
        .await
        .assert_status(StatusCode::NO_CONTENT);
    let acme_secrets = list_secrets(&server, &acme, "active").await;
    assert_eq!(acme_secrets.len(), 1);
    assert_eq!(acme_secrets[0].latest_version.get(), 2);

    server
        .post_as(
            format!("/api/v1/tenants/{}/deployments", globex.id),
            &globex.token,
        )
        .json(json!({ "config": config_with_secret(&globex, secret_ref(&name("db"), 2)) }))
        .send()
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-secrets");
}

#[tokio::test]
async fn deleted_secret_is_hidden_unless_requested() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    server.create_secret_version(&tenant, "db", "one").await;
    server.create_secret_version(&tenant, "db", "two").await;
    server
        .create_deployment(
            &tenant,
            &config_with_secret(&tenant, secret_ref(&name("db"), 2)),
        )
        .await;

    delete_secret(&server, &tenant, "db")
        .await
        .assert_status(StatusCode::NO_CONTENT);

    assert!(list_secrets(&server, &tenant, "active").await.is_empty());
    let deleted = list_secrets(&server, &tenant, "deleted").await;
    assert_eq!(deleted.len(), 1);
    assert_eq!(deleted[0].latest_version.get(), 2);
    assert!(deleted[0].deleted_at.is_some());

    delete_secret(&server, &tenant, "db")
        .await
        .assert_error(StatusCode::NOT_FOUND, "secret-not-found");
    delete_secret(&server, &tenant, "never-existed")
        .await
        .assert_error(StatusCode::NOT_FOUND, "secret-not-found");
}

#[tokio::test]
async fn deployments_must_reference_the_latest_live_version() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    server
        .create_secret_version(&tenant, "support-email", "old@acme.example")
        .await;
    let latest = server
        .create_secret_version(&tenant, "support-email", "help@acme.example")
        .await;

    for stale in [1, 3] {
        let problem = server
            .post_as(
                format!("/api/v1/tenants/{}/deployments", tenant.id),
                &tenant.token,
            )
            .json(json!({ "config": config_with_secret(&tenant, secret_ref(&latest.name, stale)) }))
            .send()
            .await
            .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-secrets")
            .json_value();
        assert_eq!(problem["issues"][0]["code"], "stale-secret");
        assert_eq!(problem["issues"][0]["pointer"], "/tenant/support/email");
    }

    let deployment = server
        .create_deployment(
            &tenant,
            &config_with_secret(&tenant, secret_ref(&latest.name, 2)),
        )
        .await;
    let detail = get_deployment(&server, &tenant, &deployment.id).await;
    assert_eq!(detail.secrets, [latest.reference()]);
}

#[tokio::test]
async fn secret_detail_lists_each_version_with_the_deployments_that_use_it() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let first = server
        .create_secret_version(&tenant, "support-email", "old@acme.example")
        .await;
    let deployment = server
        .create_deployment(
            &tenant,
            &config_with_secret(
                &tenant,
                secret_ref(&name("support-email"), first.version.get()),
            ),
        )
        .await;
    let second = server
        .create_secret_version(&tenant, "support-email", "help@acme.example")
        .await;

    let detail = server
        .get_as(secret_path(&tenant, "support-email"), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(detail["name"], "support-email");
    assert_eq!(detail["latest_version"], second.version.get());
    assert_eq!(detail["versions"][0]["version"], first.version.get());
    assert_eq!(detail["versions"][0]["deployments"], json!([deployment.id]));
    assert_eq!(detail["versions"][1]["deployments"], json!([]));
    assert!(!detail.to_string().contains("acme.example"));

    server
        .get_as(secret_path(&tenant, "missing"), &tenant.token)
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "secret-not-found");
}

#[tokio::test]
async fn secret_version_zero_is_rejected_with_the_request() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    server
        .create_secret_version(&tenant, "support-email", "help@acme.example")
        .await;

    let problem = server
        .post_as(
            format!("/api/v1/tenants/{}/deployments", tenant.id),
            &tenant.token,
        )
        .json(
            json!({ "config": config_with_secret(&tenant, secret_ref(&name("support-email"), 0)) }),
        )
        .send()
        .await
        .assert_status(StatusCode::BAD_REQUEST)
        .json_value();
    assert_eq!(problem["location"], "body");
}

#[tokio::test]
async fn deleted_secret_cannot_be_referenced_by_new_deployments() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let secret = server
        .create_secret_version(&tenant, "support-email", "help@acme.example")
        .await;
    delete_secret(&server, &tenant, "support-email")
        .await
        .assert_status(StatusCode::NO_CONTENT);

    let problem = server
        .post_as(
            format!("/api/v1/tenants/{}/deployments", tenant.id),
            &tenant.token,
        )
        .json(json!({ "config": config_with_secret(&tenant, secret_ref(&secret.name, 1)) }))
        .send()
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-secrets")
        .json_value();
    assert_eq!(problem["issues"][0]["code"], "missing-secret");
}

#[tokio::test]
async fn deleting_a_secret_keeps_versions_that_deployments_reference() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let used = server
        .create_secret_version(&tenant, "support-email", "help@acme.example")
        .await;
    let deployment = server
        .deploy(
            &tenant,
            &config_with_secret(&tenant, secret_ref(&used.name, 1)),
        )
        .await;

    delete_secret(&server, &tenant, "support-email")
        .await
        .assert_status(StatusCode::NO_CONTENT);

    let detail = get_deployment(&server, &tenant, &deployment.id).await;
    assert_eq!(detail.secrets, [used.reference()]);
    let values = load_secret_map(
        &server.state.store.depot,
        &server.state.secrets.crypto,
        &tenant.id,
        &deployment.id,
    )
    .await
    .unwrap();
    assert_eq!(
        values
            .get(&SecretRef {
                name: name("support-email"),
                version: SecretVersion::new(1).expect("version")
            })
            .map(String::as_str),
        Some("help@acme.example")
    );

    assert_eq!(
        server
            .create_secret_version(&tenant, "support-email", "new.example")
            .await
            .version
            .get(),
        2
    );
    let live = list_secrets(&server, &tenant, "active").await;
    assert_eq!(live[0].latest_version.get(), 2);
    assert_eq!(live[0].deleted_at, None);
}

#[tokio::test]
async fn deployment_secrets_decrypt_to_the_referenced_version() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    server
        .create_secret_version(&tenant, "support-email", "first.example")
        .await;
    let first = server
        .deploy(
            &tenant,
            &config_with_secret(&tenant, secret_ref(&name("support-email"), 1)),
        )
        .await;
    server
        .create_secret_version(&tenant, "support-email", "second.example")
        .await;
    let second = server
        .deploy(
            &tenant,
            &config_with_secret(&tenant, secret_ref(&name("support-email"), 2)),
        )
        .await;

    for (deployment, version, value) in [(first, 1, "first.example"), (second, 2, "second.example")]
    {
        let values = load_secret_map(
            &server.state.store.depot,
            &server.state.secrets.crypto,
            &tenant.id,
            &deployment.id,
        )
        .await
        .unwrap();
        assert_eq!(values.len(), 1);
        assert_eq!(
            values
                .get(&SecretRef {
                    name: name("support-email"),
                    version: SecretVersion::new(version).expect("version"),
                })
                .map(String::as_str),
            Some(value)
        );
    }
}

#[tokio::test]
async fn recreating_a_deleted_secret_never_reuses_a_version_number() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    server
        .create_secret_version(&tenant, "support-email", "one.example")
        .await;
    server
        .create_secret_version(&tenant, "support-email", "two.example")
        .await;
    delete_secret(&server, &tenant, "support-email")
        .await
        .assert_status(StatusCode::NO_CONTENT);

    let recreated = server
        .create_secret_version(&tenant, "support-email", "three.example")
        .await;
    assert_eq!(recreated.version.get(), 3);

    server
        .post_as(
            format!("/api/v1/tenants/{}/deployments", tenant.id),
            &tenant.token,
        )
        .json(
            json!({ "config": config_with_secret(&tenant, secret_ref(&name("support-email"), 2)) }),
        )
        .send()
        .await
        .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-secrets");
    let deployment = server
        .deploy(
            &tenant,
            &config_with_secret(&tenant, secret_ref(&name("support-email"), 3)),
        )
        .await;
    let values = load_secret_map(
        &server.state.store.depot,
        &server.state.secrets.crypto,
        &tenant.id,
        &deployment.id,
    )
    .await
    .unwrap();
    assert_eq!(
        values
            .get(&SecretRef {
                name: name("support-email"),
                version: SecretVersion::new(3).expect("version")
            })
            .map(String::as_str),
        Some("three.example")
    );
}
