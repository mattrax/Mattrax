#![allow(clippy::unwrap_used)]

mod common;

use http::StatusCode;
use mttx_api::Registration;
use mttx_domain::SecretName;
use serde_json::{Value, json};

use common::*;

#[tokio::test]
async fn secrets_are_versioned_encrypted_soft_deleted_and_tenant_scoped() {
    let app = setup(Registration::Open, None, false, fixed_time()).await;
    let alice = insert_access_token(
        &app,
        "alice@example.com",
        "secrets:read secrets:write tenants:read tenants:write",
    )
    .await;
    let bob = insert_access_token(
        &app,
        "bob@example.com",
        "secrets:read secrets:write tenants:read tenants:write",
    )
    .await;
    let tenant_text = create_tenant_with_token(&app, &alice, "Secret Tenant").await;
    let tenant = mttx_domain::TenantId::parse(&tenant_text).unwrap();
    let secrets_path = tenant_path(&tenant_text, "/secrets");
    let secret_path = tenant_path(&tenant_text, "/secrets/db-password");

    let (status, _, body) = get_auth(&app, &secrets_path, &alice).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body), json!({ "items": [] }));

    // Values are encrypted at rest and never echoed back.
    let (status, _, body) = put_auth_json(
        &app,
        &secret_path,
        &alice,
        json!({ "value": "first-secret" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let first = json(&body);
    assert_eq!(first["name"], "db-password");
    assert_eq!(first["version"], 1);
    assert_eq!(first["created_at"], fixed_time().to_string());
    assert!(!body.contains("first-secret"));

    app.clock.advance_seconds(30);
    let (status, _, body) = put_auth_json(
        &app,
        &secret_path,
        &alice,
        json!({ "value": "second-secret" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(json(&body)["version"], 2);

    let (status, _, body) = get_auth(&app, &secrets_path, &alice).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let list = json(&body);
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["name"], "db-password");
    assert_eq!(list["items"][0]["latest_version"], 2);
    assert_eq!(
        list["items"][0]["updated_at"],
        fixed_time().add_seconds(30).to_string()
    );
    assert_eq!(list["items"][0]["deleted_at"], Value::Null);
    assert!(!body.contains("first-secret") && !body.contains("second-secret"));

    // Both immutable versions decrypt to their own plaintext in the depot.
    let name = SecretName::parse("db-password").unwrap();
    for (version, expected) in [(1, "first-secret"), (2, "second-secret")] {
        let envelope = app
            .state
            .depot
            .secret_version_get(&tenant, &name, version)
            .await
            .unwrap()
            .expect("secret version row");
        let encrypted = serde_json::to_string(&envelope).unwrap();
        assert!(
            !encrypted.contains(expected),
            "secret must be encrypted at rest"
        );
        assert_eq!(
            app.state.crypto.decrypt(&tenant, &name, &envelope).unwrap(),
            expected
        );
    }

    // Validation errors do not create versions.
    let too_large = "x".repeat(64 * 1024 + 1);
    for (label, value) in [
        ("too large", too_large),
        ("contains NUL", "has\0nul".to_owned()),
    ] {
        let (status, _, body) = put_auth_json(
            &app,
            &tenant_path(&tenant_text, "/secrets/bad-value"),
            &alice,
            json!({ "value": value }),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{label}: {body}");
        assert_eq!(json(&body)["code"], "invalid-secret", "{label}: {body}");
    }
    let (status, _, body) = get_auth(&app, &secrets_path, &alice).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["items"].as_array().unwrap().len(), 1);

    // Another tenant owner cannot read or write Alice's secrets.
    for (method, path, body) in [
        ("GET", secrets_path.clone(), None),
        (
            "PUT",
            secret_path.clone(),
            Some(json!({ "value": "stolen" })),
        ),
        ("DELETE", secret_path.clone(), None),
    ] {
        let (status, _, response) = send_auth_json(&app, method, &path, &bob, body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}: {response}");
        assert_eq!(json(&response)["code"], "tenant-not-found");
    }

    // Deleting unreferenced versions removes them permanently.
    let (status, _, body) = delete_auth(&app, &secret_path, &alice).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(body.is_empty());
    let (status, _, body) = delete_auth(&app, &secret_path, &alice).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(json(&body)["code"], "secret-not-found");

    let (status, _, body) = get_auth(&app, &secrets_path, &alice).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(json(&body)["items"].as_array().unwrap().is_empty());
    let (status, _, body) = get_auth(
        &app,
        &format!("{secrets_path}?include_deleted=true"),
        &alice,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let history = json(&body);
    assert!(
        history["items"].as_array().unwrap().is_empty(),
        "unreferenced deleted versions are purged: {history}"
    );

    // Version numbers are never reused after all version rows are purged.
    let (status, _, body) = put_auth_json(
        &app,
        &secret_path,
        &alice,
        json!({ "value": "third-secret" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(json(&body)["version"], 3);
    let (status, _, body) = get_auth(&app, &secrets_path, &alice).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["items"][0]["latest_version"], 3);
    assert_eq!(json(&body)["items"][0]["deleted_at"], Value::Null);
}
