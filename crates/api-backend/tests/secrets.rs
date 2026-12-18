//! Secret versioning, soft deletion and how deployments reference secrets.

#![allow(clippy::unwrap_used)]

use mttx_api_backend::deployment_secrets::load_secret_map;
use mttx_domain::{DeploymentDetail, DeploymentVersion, SecretInfo, SecretName, SecretRef};
use mttx_testkit::{
    StatusCode as Code, TestResponse, TestServer, TestTenant, config_json, secret_ref,
};
use serde_json::{Value, json};

fn path(t: &TestTenant, name: &str) -> String {
    t.path(format!("/secrets/{name}"))
}

fn name(value: &str) -> SecretName {
    SecretName::parse(value).unwrap()
}

async fn list_secrets(s: &TestServer, t: &TestTenant, include_deleted: bool) -> Vec<SecretInfo> {
    let p = t.path(format!("/secrets?include_deleted={include_deleted}"));
    let list = t.get(s, p).value_status(Code::OK).await;
    serde_json::from_value(list["items"].clone()).unwrap()
}

async fn delete_secret(s: &TestServer, t: &TestTenant, name: &str) -> TestResponse {
    t.delete(s, path(t, name)).send().await
}

fn with_secret(t: &TestTenant, reference: Value) -> Value {
    let mut config = config_json(t);
    config["tenant"]["domain"] = reference;
    config
}

async fn create_deployment(s: &TestServer, t: &TestTenant, reference: Value) -> TestResponse {
    let config = with_secret(t, reference);
    t.post(s, t.path("/deployments"))
        .json(&json!({ "config": config }))
        .send()
        .await
}

async fn get_deployment(s: &TestServer, t: &TestTenant, v: u32) -> DeploymentDetail {
    t.get(s, t.path(format!("/deployments/{v}")))
        .json_status(Code::OK)
        .await
}

async fn stored_values(
    s: &TestServer,
    t: &TestTenant,
    v: u32,
) -> std::collections::HashMap<SecretRef, String> {
    let version = DeploymentVersion::new(v).unwrap();
    load_secret_map(&s.state, &t.id, version).await.unwrap()
}

#[tokio::test]
async fn each_put_appends_the_next_version() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    let versions: Vec<u32> = [
        s.put_secret(&t, "db", "one").await,
        s.put_secret(&t, "db", "two").await,
        s.put_secret(&t, "db", "two").await,
    ]
    .iter()
    .map(|i| i.version)
    .collect();
    assert_eq!(versions, [1, 2, 3]);
    let secrets = list_secrets(&s, &t, false).await;
    assert_eq!(secrets.len(), 1);
    assert_eq!(secrets[0].name, name("db"));
    assert_eq!(secrets[0].latest_version, 3);
    assert!(secrets[0].updated_at >= secrets[0].created_at);
    assert_eq!(secrets[0].deleted_at, None);
}

#[tokio::test]
async fn list_never_returns_secret_values() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    s.put_secret(&t, "db", "very-secret-value").await;
    for deleted in [false, true] {
        let p = t.path(format!("/secrets?include_deleted={deleted}"));
        let body = t.get(&s, p).status(Code::OK).await.text();
        assert!(!body.contains("very-secret-value"), "{body}");
    }
}

#[tokio::test]
async fn secret_values_are_limited_to_64_kib_of_text_without_nul() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    s.put_secret(&t, "large", &"a".repeat(64 * 1024)).await;
    for value in ["a".repeat(64 * 1024 + 1), "before\0after".to_owned()] {
        t.put(&s, path(&t, "rejected"))
            .json(&json!({ "value": value }))
            .error(Code::UNPROCESSABLE_ENTITY, "invalid-secret")
            .await;
    }
    assert_eq!(list_secrets(&s, &t, true).await.len(), 1);
}

#[tokio::test]
async fn secret_names_must_be_lowercase_slugs() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    for valid in ["a", "0db", "wifi_password-2", &"a".repeat(63)] {
        s.put_secret(&t, valid, "x").await;
    }
    let invalid_names = [
        "Upper",
        "-leading",
        "_leading",
        "has.dot",
        "%2E%2E",
        &"a".repeat(64),
    ];
    for invalid in invalid_names {
        let r = t
            .put(&s, path(&t, invalid))
            .json(&json!({ "value": "x" }))
            .send()
            .await;
        assert!(
            r.status.is_client_error(),
            "PUT secret '{invalid}' returned {}: {}",
            r.status,
            r.text()
        );
    }
    assert_eq!(list_secrets(&s, &t, true).await.len(), 4);
}

#[tokio::test]
async fn secrets_with_the_same_name_are_separate_per_tenant() {
    let s = TestServer::new().await;
    let acme = s.tenant_named("Acme").await;
    let globex = s.tenant_named("Globex").await;
    s.put_secret(&acme, "db", "acme-1").await;
    s.put_secret(&acme, "db", "acme-2").await;
    assert_eq!(s.put_secret(&globex, "db", "globex-1").await.version, 1);
    delete_secret(&s, &globex, "db").await.no_content();
    let acme_secrets = list_secrets(&s, &acme, false).await;
    assert_eq!(acme_secrets.len(), 1);
    assert_eq!(acme_secrets[0].latest_version, 2);
    // Globex cannot reference Acme's secret.
    let deploy = create_deployment(&s, &globex, secret_ref(&name("db"), 2));
    deploy
        .await
        .assert_error(Code::UNPROCESSABLE_ENTITY, "invalid-secrets");
}

#[tokio::test]
async fn deleted_secret_is_hidden_unless_requested() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    s.put_secret(&t, "db", "one").await;
    s.put_secret(&t, "db", "two").await;
    // Only versions a deployment references outlive the deletion.
    s.deploy(&t, &with_secret(&t, secret_ref(&name("db"), 2)))
        .await;
    delete_secret(&s, &t, "db").await.no_content();
    assert!(list_secrets(&s, &t, false).await.is_empty());
    let deleted = list_secrets(&s, &t, true).await;
    assert_eq!(deleted.len(), 1);
    assert_eq!(deleted[0].latest_version, 2);
    assert!(deleted[0].deleted_at.is_some());
    for name in ["db", "never-existed"] {
        delete_secret(&s, &t, name)
            .await
            .assert_error(Code::NOT_FOUND, "secret-not-found");
    }
}

#[tokio::test]
async fn deployments_must_reference_the_latest_live_version() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    s.put_secret(&t, "domain", "old.example").await;
    let latest = s.put_secret(&t, "domain", "acme.example").await;
    for stale in [1, 3] {
        let problem = create_deployment(&s, &t, secret_ref(&latest.name, stale))
            .await
            .assert_error(Code::UNPROCESSABLE_ENTITY, "invalid-secrets")
            .json_value();
        assert_eq!(problem["issues"][0]["code"], "stale-secret");
        assert_eq!(problem["issues"][0]["pointer"], "/tenant/domain");
    }
    let zero = create_deployment(&s, &t, secret_ref(&latest.name, 0))
        .await
        .assert_error(Code::UNPROCESSABLE_ENTITY, "invalid-config")
        .json_value();
    assert_eq!(zero["issues"][0]["pointer"], "/tenant/domain/version");
    let deployment = s
        .create_deployment(&t, &with_secret(&t, secret_ref(&latest.name, 2)))
        .await;
    let detail = get_deployment(&s, &t, deployment.version.get()).await;
    assert_eq!(detail.secrets, [latest.reference()]);
}

#[tokio::test]
async fn deleted_secret_cannot_be_referenced_by_new_deployments() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    let secret = s.put_secret(&t, "domain", "acme.example").await;
    delete_secret(&s, &t, "domain").await.no_content();
    let problem = create_deployment(&s, &t, secret_ref(&secret.name, 1))
        .await
        .assert_error(Code::UNPROCESSABLE_ENTITY, "invalid-secrets")
        .json_value();
    assert_eq!(problem["issues"][0]["code"], "missing-secret");
}

#[tokio::test]
async fn deleting_a_secret_keeps_versions_that_deployments_reference() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    let used = s.put_secret(&t, "domain", "acme.example").await;
    let deployment = s
        .deploy(&t, &with_secret(&t, secret_ref(&used.name, 1)))
        .await;
    delete_secret(&s, &t, "domain").await.no_content();
    let detail = get_deployment(&s, &t, deployment.version.get()).await;
    assert_eq!(detail.secrets, [used.reference()]);
    let values = stored_values(&s, &t, deployment.version.get()).await;
    let r0 = values.get(&used.reference()).map(String::as_str);
    assert_eq!(r0, Some("acme.example"));

    // The kept version still counts, so the secret's next version is 2.
    assert_eq!(s.put_secret(&t, "domain", "new.example").await.version, 2);
    let live = list_secrets(&s, &t, false).await;
    assert_eq!(live[0].latest_version, 2);
    assert_eq!(live[0].deleted_at, None);
}

#[tokio::test]
async fn deployment_secrets_decrypt_to_the_referenced_version() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    s.put_secret(&t, "domain", "first.example").await;
    let first = s
        .deploy(&t, &with_secret(&t, secret_ref(&name("domain"), 1)))
        .await;
    s.put_secret(&t, "domain", "second.example").await;
    let second = s
        .deploy(&t, &with_secret(&t, secret_ref(&name("domain"), 2)))
        .await;
    for (deployment, version, value) in [(first, 1, "first.example"), (second, 2, "second.example")]
    {
        let values = stored_values(&s, &t, deployment.version.get()).await;
        assert_eq!(values.len(), 1);
        let reference = SecretRef {
            name: name("domain"),
            version,
        };
        assert_eq!(values.get(&reference).map(String::as_str), Some(value));
    }
}
