mod common;

use http::StatusCode;
use mttx_api::Registration;
use mttx_domain::SecretName;
use serde_json::{Value, json};

use common::*;

async fn create_tenant(app: &TestApp, token: &str) -> String {
    let (status, _, body) = post_json(
        app,
        "/api/v1/tenants",
        &[("authorization", &format!("Bearer {token}"))],
        json!({ "name": "Secret Tenant", "owner_email": null }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    json(&body)["tenant"]["id"]
        .as_str()
        .expect("tenant id")
        .to_owned()
}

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
    let tenant_text = create_tenant(&app, &alice).await;
    let tenant = mttx_domain::TenantId::parse(&tenant_text).unwrap();
    let alice_auth = format!("Bearer {alice}");
    let bob_auth = format!("Bearer {bob}");

    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/secrets"),
        &[("authorization", &alice_auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body), json!({ "items": [] }));

    // Values are encrypted at rest and never echoed back.
    let (status, _, body) = send(
        &app,
        "PUT",
        &format!("/api/v1/tenants/{tenant_text}/secrets/db-password"),
        &[
            ("authorization", &alice_auth),
            ("content-type", "application/json"),
        ],
        Some(json!({ "value": "first-secret" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let first = json(&body);
    assert_eq!(first["name"], "db-password");
    assert_eq!(first["version"], 1);
    assert_eq!(first["created_at"], fixed_time().to_string());
    assert!(!body.contains("first-secret"));

    app.clock.advance_seconds(30);
    let (status, _, body) = send(
        &app,
        "PUT",
        &format!("/api/v1/tenants/{tenant_text}/secrets/db-password"),
        &[
            ("authorization", &alice_auth),
            ("content-type", "application/json"),
        ],
        Some(json!({ "value": "second-secret" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(json(&body)["version"], 2);

    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/secrets"),
        &[("authorization", &alice_auth)],
    )
    .await;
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
        let (status, _, body) = send(
            &app,
            "PUT",
            &format!("/api/v1/tenants/{tenant_text}/secrets/bad-value"),
            &[
                ("authorization", &alice_auth),
                ("content-type", "application/json"),
            ],
            Some(json!({ "value": value }).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{label}: {body}");
        assert_eq!(json(&body)["code"], "invalid-secret", "{label}: {body}");
    }
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/secrets"),
        &[("authorization", &alice_auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["items"].as_array().unwrap().len(), 1);

    // Another tenant owner cannot read or write Alice's secrets.
    for (method, path, body) in [
        (
            "GET",
            format!("/api/v1/tenants/{tenant_text}/secrets"),
            None,
        ),
        (
            "PUT",
            format!("/api/v1/tenants/{tenant_text}/secrets/db-password"),
            Some(json!({ "value": "stolen" }).to_string()),
        ),
        (
            "DELETE",
            format!("/api/v1/tenants/{tenant_text}/secrets/db-password"),
            None,
        ),
    ] {
        let mut headers = vec![("authorization", bob_auth.as_str())];
        if body.is_some() {
            headers.push(("content-type", "application/json"));
        }
        let (status, _, response) = send(&app, method, &path, &headers, body).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}: {response}");
        assert_eq!(json(&response)["code"], "tenant-not-found");
    }

    // Deleting unreferenced versions removes them permanently.
    let (status, _, body) = send(
        &app,
        "DELETE",
        &format!("/api/v1/tenants/{tenant_text}/secrets/db-password"),
        &[("authorization", &alice_auth)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert!(body.is_empty());
    let (status, _, body) = send(
        &app,
        "DELETE",
        &format!("/api/v1/tenants/{tenant_text}/secrets/db-password"),
        &[("authorization", &alice_auth)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(json(&body)["code"], "secret-not-found");

    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/secrets"),
        &[("authorization", &alice_auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(json(&body)["items"].as_array().unwrap().is_empty());
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/secrets?all=true"),
        &[("authorization", &alice_auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let history = json(&body);
    assert!(
        history["items"].as_array().unwrap().is_empty(),
        "unreferenced deleted versions are purged: {history}"
    );

    // A new secret starts from version 1 after all versions were purged.
    let (status, _, body) = send(
        &app,
        "PUT",
        &format!("/api/v1/tenants/{tenant_text}/secrets/db-password"),
        &[
            ("authorization", &alice_auth),
            ("content-type", "application/json"),
        ],
        Some(json!({ "value": "third-secret" }).to_string()),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(json(&body)["version"], 1);
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/secrets"),
        &[("authorization", &alice_auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["items"][0]["latest_version"], 1);
    assert_eq!(json(&body)["items"][0]["deleted_at"], Value::Null);
}
