mod common;

use http::StatusCode;
use mttx_api::Registration;
use mttx_api_backend::state::file_key;
use mttx_config_schema::ResolvedConfig;
use mttx_domain::{Sha256, TenantId};
use serde_json::{Value, json};

use common::*;

const SCOPES: &str = "tenants:read tenants:write deployments:read deployments:write deployments:approve deployments:promote secrets:read secrets:write files:read files:write";

async fn create_tenant(app: &TestApp, token: &str) -> String {
    let (status, _, body) = post_json(
        app,
        "/api/v1/tenants",
        &[("authorization", &format!("Bearer {token}"))],
        json!({ "name": "Deploy Tenant", "owner_email": null }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    json(&body)["tenant"]["id"]
        .as_str()
        .expect("tenant id")
        .to_owned()
}

fn base_config(tenant: &str, name: &str) -> Value {
    json!({
        "tenant": {
            "id": tenant,
            "name": name,
            "server": "http://mattrax.test"
        },
        "accounts": [],
        "policies": []
    })
}

async fn create_deployment(
    app: &TestApp,
    token: &str,
    tenant: &str,
    config: Value,
    message: Option<&str>,
) -> (StatusCode, Value) {
    let (status, _, body) = post_json(
        app,
        &format!("/api/v1/tenants/{tenant}/deployments"),
        &[("authorization", &format!("Bearer {token}"))],
        json!({ "config": config, "message": message }),
    )
    .await;
    (status, json(&body))
}

#[tokio::test]
async fn deployment_lifecycle_validates_configs_and_snapshots_ownership() {
    let app = setup(Registration::Open, None, false, fixed_time()).await;
    let alice = insert_access_token(&app, "alice@example.com", SCOPES).await;
    let bob = insert_access_token(&app, "bob@example.com", SCOPES).await;
    let tenant_text = create_tenant(&app, &alice).await;
    let tenant = TenantId::parse(&tenant_text).unwrap();
    let auth = format!("Bearer {alice}");
    let bob_auth = format!("Bearer {bob}");

    // Tenant identity and display name are validated before storage writes.
    let mut wrong_tenant = base_config(&tenant_text, "Acme");
    wrong_tenant["tenant"]["id"] = json!(TenantId::generate().to_string());
    let (status, body) =
        create_deployment(&app, &alice, &tenant_text, wrong_tenant, Some("bad tenant")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "invalid-config");
    assert!(
        body["issues"].as_array().unwrap().iter().any(|issue| {
            issue["code"] == "tenant-mismatch" && issue["pointer"] == "/tenant/id"
        })
    );

    let mut empty_name = base_config(&tenant_text, "   ");
    empty_name["tenant"]["name"] = json!(" ");
    let (status, body) = create_deployment(&app, &alice, &tenant_text, empty_name, None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(
        body["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|issue| { issue["code"] == "missing-name" && issue["pointer"] == "/tenant/name" })
    );

    let mut bad_account = base_config(&tenant_text, "Acme");
    bad_account["accounts"] = json!([{ "email": "not-an-email" }]);
    let (status, body) = create_deployment(&app, &alice, &tenant_text, bad_account, None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body["issues"].as_array().unwrap().iter().any(|issue| {
        issue["code"] == "invalid-account" && issue["pointer"] == "/accounts/0/email"
    }));

    // Create two versions of a secret and require references to the latest live one.
    for value in ["one", "two"] {
        let (status, _, body) = send(
            &app,
            "PUT",
            &format!("/api/v1/tenants/{tenant_text}/secrets/sso-secret"),
            &[
                ("authorization", &auth),
                ("content-type", "application/json"),
            ],
            Some(json!({ "value": value }).to_string()),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let with_secret = |version: u32, name: &str| {
        let mut config = base_config(&tenant_text, name);
        config["tenant"]["support"] = json!({
            "name": { "$secret": "sso-secret", "version": version },
            "email": { "$secret": "sso-secret", "version": version }
        });
        config
    };
    let (status, body) =
        create_deployment(&app, &alice, &tenant_text, with_secret(1, "Stale"), None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "invalid-secrets");
    assert!(body["issues"].as_array().unwrap().iter().any(|issue| {
        issue["code"] == "stale-secret" && issue["message"].as_str().unwrap().contains("sso-secret")
    }));
    let mut missing_secret = with_secret(2, "Missing");
    missing_secret["tenant"]["support"]["name"]["$secret"] = json!("missing-secret");
    missing_secret["tenant"]["support"]["email"]["$secret"] = json!("missing-secret");
    let (status, body) = create_deployment(&app, &alice, &tenant_text, missing_secret, None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "invalid-secrets");
    assert!(body["issues"].as_array().unwrap().iter().any(|issue| {
        issue["code"] == "missing-secret"
            && issue["message"]
                .as_str()
                .unwrap()
                .contains("missing-secret")
    }));

    // A referenced file missing from storage blocks deployment creation...
    let file_bytes = b"icon-bytes".to_vec();
    let file_sha = Sha256::from_bytes(&file_bytes);
    let mut valid = with_secret(2, "Acme");
    valid["tenant"]["domain"] = json!("acme.example");
    valid["tenant"]["icon"] = json!({
        "$file": { "sha256": file_sha.as_hex(), "size": file_bytes.len(), "name": "icon.png" }
    });
    valid["accounts"] = json!([
        { "email": "alice@example.com" },
        { "email": "bob@example.com" },
        { "email": "bob@example.com" }
    ]);
    let (status, body) = create_deployment(&app, &alice, &tenant_text, valid.clone(), None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "missing-files");
    assert!(body["issues"].as_array().unwrap().iter().any(|issue| {
        issue["code"] == "missing-file"
            && issue["message"]
                .as_str()
                .unwrap()
                .contains(file_sha.as_hex())
    }));

    // Storing the bytes directly still gets discovered and recorded on create.
    app.state
        .storage
        .put(&file_key(&tenant, &file_sha), &file_bytes)
        .await
        .unwrap();
    let (status, created) = create_deployment(
        &app,
        &alice,
        &tenant_text,
        valid.clone(),
        Some("first deployment"),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["version"], 1);
    assert_eq!(created["status"], "pending");
    assert_eq!(created["active"], false);
    assert_eq!(created["base"], Value::Null);
    assert_eq!(created["message"], "first deployment");
    assert_eq!(created["created_at"], fixed_time().to_string());
    assert_eq!(
        created["created_by"],
        json!({ "kind": "Account", "email": "alice@example.com" })
    );
    assert_eq!(created["approved_at"], Value::Null);
    assert_eq!(created["approved_by"], Value::Null);

    // Detail and resolved configuration round-trip the secret, file and config.
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/deployments/1"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let detail = json(&body);
    assert_eq!(detail["version"], 1);
    assert_eq!(detail["status"], "pending");
    assert_eq!(detail["secrets"].as_array().unwrap().len(), 1);
    assert_eq!(detail["secrets"], json!(["sso-secret@2"]));
    assert_eq!(
        detail["files"],
        json!([{
            "sha256": file_sha.as_hex(),
            "size": file_bytes.len()
        }])
    );
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/deployments/1/config"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let stored: ResolvedConfig = serde_json::from_str(&body).expect("stored config");
    let expected: ResolvedConfig = serde_json::from_value(valid.clone()).expect("expected config");
    assert_eq!(stored, expected);
    for path in [
        format!("/api/v1/tenants/{tenant_text}/deployments/99"),
        format!("/api/v1/tenants/{tenant_text}/deployments/99/config"),
    ] {
        let (status, _, body) = get_headers(&app, &path, &[("authorization", &auth)]).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
        assert_eq!(json(&body)["code"], "deployment-not-found");
    }

    // Accounts only gain access once a deployment naming them is active.
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}"),
        &[("authorization", &bob_auth)],
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/deployments/1/approve"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let approved = json(&body);
    assert_eq!(approved["status"], "approved");
    assert_eq!(approved["active"], true);
    assert_eq!(approved["approved_at"], fixed_time().to_string());
    assert_eq!(
        approved["approved_by"],
        json!({ "kind": "Account", "email": "alice@example.com" })
    );
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["active_deployment"], 1);
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}"),
        &[("authorization", &bob_auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["name"], "Deploy Tenant");
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/deployments"),
        &[("authorization", &bob_auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["items"][0]["version"], 1);

    // Approving or promoting invalid states returns explicit conflicts.
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/deployments/1/approve"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(json(&body)["code"], "not-pending");
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/deployments/1/promote"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["active"], true);
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/deployments/99/promote"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

    // Deleting a secret keeps the version referenced by a deployment.
    let (status, _, body) = send(
        &app,
        "DELETE",
        &format!("/api/v1/tenants/{tenant_text}/secrets/sso-secret"),
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/secrets?all=true"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let history = json(&body);
    assert_eq!(history["items"].as_array().unwrap().len(), 1);
    assert_eq!(history["items"][0]["latest_version"], 2);
    assert!(history["items"][0]["deleted_at"].is_string());
    let (status, body) = create_deployment(
        &app,
        &alice,
        &tenant_text,
        with_secret(2, "After delete"),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["code"], "invalid-secrets");
    assert!(body["issues"].as_array().unwrap().iter().any(|issue| {
        issue["code"] == "missing-secret"
            && issue["message"].as_str().unwrap().contains("sso-secret")
    }));

    // Create two deployments from the same base to exercise stale-base approval.
    let mut v2_config = base_config(&tenant_text, "Acme v2");
    v2_config["tenant"]["domain"] = json!("acme.example");
    v2_config["accounts"] = json!([
        { "email": "alice@example.com" },
        { "email": "bob@example.com" }
    ]);
    let (status, v2) = create_deployment(
        &app,
        &alice,
        &tenant_text,
        v2_config.clone(),
        Some("second"),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{v2}");
    assert_eq!(v2["version"], 2);
    assert_eq!(v2["base"], 1);
    let mut v3_config = base_config(&tenant_text, "Acme v3");
    v3_config["tenant"]["domain"] = json!("acme.example");
    v3_config["accounts"] = json!([
        { "email": "alice@example.com" },
        { "email": "bob@example.com" }
    ]);
    let (status, v3) =
        create_deployment(&app, &alice, &tenant_text, v3_config, Some("third")).await;
    assert_eq!(status, StatusCode::CREATED, "{v3}");
    assert_eq!(v3["version"], 3);

    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/deployments/2/approve"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["active"], true);
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/deployments/3/approve"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let stale = json(&body);
    assert_eq!(stale["code"], "stale-base");
    assert!(
        stale["detail"]
            .as_str()
            .unwrap()
            .contains("base 1, active 2"),
        "{stale}"
    );
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/deployments/3/approve"),
        &[("authorization", &auth)],
        json!({ "force": true }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["active"], true);

    // Promoting an earlier approved deployment rolls back.
    for (version, expected_active) in [(1, 1), (2, 2), (3, 3)] {
        let (status, _, body) = post_json(
            &app,
            &format!("/api/v1/tenants/{tenant_text}/deployments/{version}/promote"),
            &[("authorization", &auth)],
            json!({}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(json(&body)["active"], true);
        let (status, _, body) = get_headers(
            &app,
            &format!("/api/v1/tenants/{tenant_text}"),
            &[("authorization", &auth)],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(json(&body)["active_deployment"], expected_active);
    }

    // A pending deployment cannot be promoted until it is approved.
    let (status, v4) = create_deployment(
        &app,
        &alice,
        &tenant_text,
        base_config(&tenant_text, "Acme v4"),
        Some("fourth"),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{v4}");
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/deployments/4/promote"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(json(&body)["code"], "not-approved");

    // Listing is newest-first and paginates with version cursors.
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/deployments?limit=2"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let page1 = json(&body);
    assert_eq!(
        page1["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["version"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        vec![4, 3]
    );
    assert_eq!(page1["active"], 3);
    assert_eq!(page1["next_cursor"], 3);
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/deployments?limit=2&cursor=3"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let page2 = json(&body);
    assert_eq!(
        page2["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["version"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        vec![2, 1]
    );
    assert_eq!(page2["next_cursor"], Value::Null);
}

#[tokio::test]
async fn activating_a_deployment_replaces_tenant_accounts() {
    let app = setup(Registration::Open, None, false, fixed_time()).await;
    let alice = insert_access_token(&app, "alice@example.com", SCOPES).await;
    let bob = insert_access_token(&app, "bob@example.com", SCOPES).await;
    let charlie = insert_access_token(&app, "charlie@example.com", SCOPES).await;
    let tenant_text = create_tenant(&app, &alice).await;
    let auth = format!("Bearer {alice}");

    let mut first = base_config(&tenant_text, "Accounts");
    first["accounts"] = json!([
        { "email": "alice@example.com" },
        { "email": "bob@example.com" }
    ]);
    let (status, created) = create_deployment(&app, &alice, &tenant_text, first, None).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/deployments/1/approve"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for token in [&alice, &bob] {
        let (status, _, body) = get_headers(
            &app,
            &format!("/api/v1/tenants/{tenant_text}"),
            &[("authorization", &format!("Bearer {token}"))],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    // Removing an account from the active configuration revokes access.
    let mut second = base_config(&tenant_text, "Without Bob");
    second["accounts"] = json!([{ "email": "alice@example.com" }]);
    let (status, created) = create_deployment(&app, &alice, &tenant_text, second, None).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/deployments/2/approve"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}"),
        &[("authorization", &format!("Bearer {bob}"))],
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, _, body) = get_headers(
        &app,
        "/api/v1/tenants",
        &[("authorization", &format!("Bearer {bob}"))],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(json(&body)["items"].as_array().unwrap().is_empty());

    // Replacing the owner in the config also revokes the old owner's access.
    let mut third = base_config(&tenant_text, "Charlie owns it");
    third["accounts"] = json!([{ "email": "charlie@example.com" }]);
    let (status, created) = create_deployment(&app, &alice, &tenant_text, third, None).await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let (status, _, body) = post_json(
        &app,
        &format!("/api/v1/tenants/{tenant_text}/deployments/3/approve"),
        &[("authorization", &auth)],
        json!({}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}"),
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_text}"),
        &[("authorization", &format!("Bearer {charlie}"))],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}
