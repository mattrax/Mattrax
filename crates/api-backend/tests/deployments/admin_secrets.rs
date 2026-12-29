#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! Secret versions are encrypted at rest, soft deleted and scoped to their tenant.

use std::sync::{Arc, Mutex};

use mttx_authz::{CallerIdentity, Identity, SecretsRead, Tenant, testing::mint};
use mttx_domain::audit::Credential;
use mttx_domain::{Actor, Clock, SecretName, Timestamp};
use mttx_testkit::{StatusCode, TestResponseExt as _, TestServer, now, unique_email};
use serde_json::{Value, json};

struct ManualClock(Mutex<Timestamp>);

impl ManualClock {
    fn advance_seconds(&self, seconds: i64) {
        let mut current = self.0.lock().unwrap();
        *current = current.add_seconds(seconds);
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Timestamp {
        *self.0.lock().unwrap()
    }
}

#[tokio::test]
async fn secrets_are_versioned_encrypted_soft_deleted_and_tenant_scoped() {
    let clock = Arc::new(ManualClock(Mutex::new(now())));
    let server = TestServer::builder().clock(clock.clone()).build().await;
    let tenant = server.tenant().await;
    let bob = server.session_for(&unique_email("bob")).await;
    let secrets_path = format!("/api/v1/tenants/{}/secrets", tenant.id);
    let secret_path = format!("{secrets_path}/db-password");

    let list: Value = server
        .get_as(secrets_path.clone(), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(list, json!({ "items": [] }));

    let first: Value = server
        .post_as(format!("{secret_path}/versions"), &tenant.token)
        .json(json!({ "value": "first-secret" }))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();
    assert_eq!(first["name"], "db-password");
    assert_eq!(first["version"], 1);
    assert_eq!(first["created_at"], clock.now().to_string());
    assert!(!first.to_string().contains("first-secret"));

    clock.advance_seconds(30);
    let second: Value = server
        .post_as(format!("{secret_path}/versions"), &tenant.token)
        .json(json!({ "value": "second-secret" }))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();
    assert_eq!(second["version"], 2);

    let list: Value = server
        .get_as(secrets_path.clone(), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["name"], "db-password");
    assert_eq!(list["items"][0]["latest_version"], 2);
    assert_eq!(list["items"][0]["updated_at"], clock.now().to_string());
    assert_eq!(list["items"][0]["deleted_at"], Value::Null);
    let listed = list.to_string();
    assert!(!listed.contains("first-secret") && !listed.contains("second-secret"));

    let name = SecretName::parse("db-password").unwrap();
    let reader = mint::<SecretsRead, Tenant, Identity>(
        Identity::new(
            CallerIdentity {
                actor: Actor {
                    provider: "mattrax".to_owned(),
                    subject: "reader".to_owned(),
                    email: None,
                },
                claims: Default::default(),
            },
            Credential::Cookie,
            None,
            None,
            None,
        ),
        Tenant {
            id: tenant.id.clone(),
        },
    );
    for (version, expected) in [(1, "first-secret"), (2, "second-secret")] {
        let envelope = server
            .depot()
            .secret_version_get(&reader, &name, version)
            .await
            .unwrap()
            .expect("secret version row");
        let encrypted = serde_json::to_string(&envelope).unwrap();
        assert!(
            !encrypted.contains(expected),
            "secret must be encrypted at rest"
        );
        assert_eq!(
            server
                .state
                .secrets
                .crypto
                .decrypt(&tenant.id, &name, &envelope)
                .unwrap(),
            expected
        );
    }

    for value in ["x".repeat(64 * 1024 + 1), "has\0nul".to_owned()] {
        server
            .post_as(format!("{secrets_path}/bad-value/versions"), &tenant.token)
            .json(json!({ "value": value }))
            .send()
            .await
            .assert_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid-secret");
    }
    let list: Value = server
        .get_as(secrets_path.clone(), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(list["items"].as_array().unwrap().len(), 1);

    server
        .get_as(secrets_path.clone(), &bob)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");
    server
        .post_as(format!("{secret_path}/versions"), &bob)
        .json(json!({ "value": "stolen" }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");
    server
        .delete_as(secret_path.clone(), &bob)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");

    let deleted = server
        .delete_as(secret_path.clone(), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::NO_CONTENT);
    assert!(deleted.body.is_empty());
    server
        .delete_as(secret_path.clone(), &tenant.token)
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "secret-not-found");

    let list: Value = server
        .get_as(secrets_path.clone(), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert!(list["items"].as_array().unwrap().is_empty());
    let history: Value = server
        .get_as(format!("{secrets_path}?state=all"), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    let history = history["items"].as_array().unwrap();
    assert_eq!(history.len(), 1, "deleted secret stays in history");
    assert_eq!(history[0]["latest_version"], 2);
    assert!(history[0]["deleted_at"].is_string());

    let third: Value = server
        .post_as(format!("{secret_path}/versions"), &tenant.token)
        .json(json!({ "value": "third-secret" }))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json_value();
    assert_eq!(third["version"], 3);
    let list: Value = server
        .get_as(secrets_path, &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(list["items"][0]["latest_version"], 3);
    assert_eq!(list["items"][0]["deleted_at"], Value::Null);
}
