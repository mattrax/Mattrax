mod common;

use http::StatusCode;
use mttx_api::Registration;
use serde_json::{Value, json};

use common::*;

const ALL_API_SCOPES: &str = "account:read tenants:read tenants:write deployments:read deployments:write deployments:approve deployments:promote secrets:read secrets:write files:read files:write devices:read devices:manage enrollments:create";

pub(crate) async fn create_tenant_with_token(app: &TestApp, token: &str, name: &str) -> String {
    let (status, _, body) = post_json(
        app,
        "/api/v1/tenants",
        &[("authorization", &format!("Bearer {token}"))],
        json!({ "name": name, "owner_email": null }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    json(&body)["tenant"]["id"]
        .as_str()
        .expect("tenant id")
        .to_owned()
}

fn fill_path(template: &str, tenant: &str) -> String {
    template
        .split('/')
        .map(|segment| match segment {
            ":tenant" => tenant,
            ":device" => "device-missing",
            ":version" => "1",
            ":name" => "secret-name",
            ":upload_id" => "upload-missing",
            ":id" => "request-missing",
            ":token" => "token-missing",
            other => other,
        })
        .collect::<Vec<_>>()
        .join("/")
}

#[tokio::test]
async fn health_and_oauth_metadata_are_public_and_reflect_dependencies() {
    let app = setup(Registration::Open, None, true, fixed_time()).await;
    let (status, _, body) = get(&app, "/api/v1/health").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let health = json(&body);
    assert_eq!(health["storage"], "ok");
    assert_eq!(health["depot"], "ok");
    assert_eq!(health["registration"], "open");
    assert_eq!(health["login"], "email");
    let version = health["version"].as_str().expect("version string");
    assert_eq!(version.split('.').count(), 3, "{version}");

    let (status, _, body) = get(&app, "/.well-known/oauth-authorization-server").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let metadata = json(&body);
    assert_eq!(metadata["issuer"], "http://mattrax.test");
    assert_eq!(
        metadata["authorization_endpoint"],
        "http://mattrax.test/oauth/authorize"
    );
    assert_eq!(
        metadata["protected_resource"],
        Value::Null,
        "authorization server metadata must not invent protected resource fields"
    );

    let (status, _, body) = get(&app, "/.well-known/oauth-protected-resource").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let resource = json(&body);
    assert_eq!(resource["resource"], "http://mattrax.test/api/v1");
    assert_eq!(
        resource["authorization_servers"],
        json!(["http://mattrax.test"])
    );
    assert_eq!(resource["bearer_methods_supported"], json!(["header"]));
    assert!(
        resource["scopes_supported"]
            .as_array()
            .expect("scopes")
            .iter()
            .any(|scope| scope == "devices:manage")
    );

    // Removing the storage directory makes health report the dependency failure.
    let storage = app.path().join("storage");
    std::fs::remove_dir_all(&storage).expect("remove storage directory");
    let (status, _, body) = get(&app, "/api/v1/health").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    let unhealthy = json(&body);
    assert_eq!(unhealthy["storage"], "unavailable");
    assert_eq!(unhealthy["depot"], "ok");
    assert!(
        unhealthy["error"]
            .as_str()
            .expect("error")
            .contains("storage:")
    );
}

#[tokio::test]
async fn bearer_tokens_enforce_authentication_expiry_and_scopes() {
    let app = setup(Registration::Open, None, false, fixed_time()).await;
    let owner = insert_access_token(&app, "owner@example.com", ALL_API_SCOPES).await;
    let tenant = create_tenant_with_token(&app, &owner, "Acme").await;

    // Missing and malformed credentials get an OAuth discovery challenge.
    for (label, headers) in [
        ("missing", vec![]),
        ("wrong scheme", vec![("authorization", "Basic abc")]),
        (
            "malformed token",
            vec![("authorization", "Bearer not-a-token")],
        ),
    ] {
        let (status, response_headers, body) = get_headers(&app, "/api/v1/me", &headers).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{label}: {body}");
        let challenge = header(&response_headers, "www-authenticate").expect("challenge");
        assert!(challenge.starts_with("Bearer"), "{label}: {challenge}");
        assert!(
            challenge.contains(
                "resource_metadata=\"http://mattrax.test/.well-known/oauth-protected-resource\""
            ),
            "{label}: {challenge}"
        );
        assert_eq!(json(&body)["code"], "unauthorized", "{label}: {body}");
    }

    // Refresh tokens are never accepted as bearer credentials.
    let refresh = format!(
        "mttx_rt_{}_{}",
        mttx_domain::TokenId::generate(),
        crypto_secret()
    );
    let (status, _, body) = get_headers(
        &app,
        "/api/v1/me",
        &[("authorization", &format!("Bearer {refresh}"))],
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert!(
        body.contains("refresh tokens are not accepted here"),
        "{body}"
    );

    // Non-mttx bearer credentials follow the GitHub OIDC path and reject
    // malformed tokens without granting tenant access.
    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant}"),
        &[("authorization", "Bearer not-a-token")],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(json(&body)["code"], "github-not-allowed", "{body}");

    // A valid token sees its session scopes and client identity.
    let (status, _, body) = get_headers(
        &app,
        "/api/v1/me",
        &[("authorization", &format!("Bearer {owner}"))],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let me = json(&body);
    assert_eq!(me["account"]["email"], "owner@example.com");
    assert_eq!(me["client_id"], "mttx-cli");
    assert_eq!(me["scopes"].as_array().expect("scopes").len(), 14);

    // The wrong scope is rejected with 403 and a Bearer challenge, even if the
    // account owns the tenant.
    let read_only = insert_access_token(&app, "owner@example.com", "account:read").await;
    let (status, response_headers, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant}/secrets"),
        &[("authorization", &format!("Bearer {read_only}"))],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(json(&body)["code"], "insufficient-scope", "{body}");
    assert_eq!(
        header(&response_headers, "www-authenticate"),
        Some("Bearer")
    );

    // Tokens expire with the injected clock.
    let expiring = insert_access_token(&app, "owner@example.com", ALL_API_SCOPES).await;
    let (status, _, body) = get_headers(
        &app,
        "/api/v1/me",
        &[("authorization", &format!("Bearer {expiring}"))],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    app.clock.advance_seconds(16 * 60);
    let (status, _, body) = get_headers(
        &app,
        "/api/v1/me",
        &[("authorization", &format!("Bearer {expiring}"))],
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert!(body.contains("invalid or expired token"), "{body}");

    // A tampered secret in an otherwise valid token also fails.
    let mut tampered = owner.clone();
    let replacement = if tampered.ends_with('a') { 'b' } else { 'a' };
    tampered.pop();
    tampered.push(replacement);
    let (status, _, body) = get_headers(
        &app,
        "/api/v1/me",
        &[("authorization", &format!("Bearer {tampered}"))],
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}

fn crypto_secret() -> String {
    mttx_api_backend::crypto::generate_secret()
}

#[tokio::test]
async fn every_protected_api_route_requires_auth_scope_and_tenant_access() {
    let app = setup(Registration::Open, None, false, fixed_time()).await;
    let owner = insert_access_token(&app, "owner@example.com", ALL_API_SCOPES).await;
    let tenant = create_tenant_with_token(&app, &owner, "Acme").await;
    let no_scopes = insert_access_token(&app, "owner@example.com", "").await;
    let other = insert_access_token(&app, "other@example.com", ALL_API_SCOPES).await;

    let protected: Vec<_> = app
        .router
        .endpoints()
        .iter()
        .filter(|endpoint| endpoint.path().starts_with("/api/v1/"))
        .filter(|endpoint| endpoint.scopes().next().is_some())
        .collect();
    assert!(
        protected.len() >= 25,
        "expected the protected API route inventory, found {}",
        protected.len()
    );

    for endpoint in &protected {
        let method = endpoint.method().as_str();
        let path = fill_path(endpoint.path(), &tenant);
        let body =
            (method == "POST" || method == "PUT" || method == "PATCH").then(|| "{}".to_owned());
        let json_headers = [("content-type", "application/json")];

        // Unauthenticated callers always get 401 before handler decoding.
        let (status, headers, response) = send(
            &app,
            method,
            &path,
            if body.is_some() { &json_headers } else { &[] },
            body.clone(),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "{method} {path} without credentials: {response}"
        );
        assert!(
            header(&headers, "www-authenticate").is_some(),
            "{method} {path} is missing a Bearer challenge"
        );

        // A caller with no scopes gets 403 even when the tenant is theirs.
        let auth = format!("Bearer {no_scopes}");
        let mut headers = vec![("authorization", auth.as_str())];
        if body.is_some() {
            headers.push(("content-type", "application/json"));
        }
        let (status, response_headers, response) =
            send(&app, method, &path, &headers, body.clone()).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "{method} {path} without scope: {response}"
        );
        assert_eq!(
            json(&response)["code"],
            "insufficient-scope",
            "{method} {path}: {response}"
        );
        assert_eq!(
            header(&response_headers, "www-authenticate"),
            Some("Bearer"),
            "{method} {path}"
        );

        // Tenant-scoped routes hide tenants the caller does not own as 404.
        if endpoint
            .middleware()
            .any(|name| name.contains("::TenantScope<"))
        {
            let auth = format!("Bearer {other}");
            let mut headers = vec![("authorization", auth.as_str())];
            if body.is_some() {
                headers.push(("content-type", "application/json"));
            }
            let (status, _, response) = send(&app, method, &path, &headers, body).await;
            assert_eq!(
                status,
                StatusCode::NOT_FOUND,
                "{method} {path} cross-tenant: {response}"
            );
            assert_eq!(
                json(&response)["code"],
                "tenant-not-found",
                "{method} {path}: {response}"
            );
        }
    }
}

#[tokio::test]
async fn tenant_lifecycle_enforces_delete_restore_limits_and_ownership() {
    let app = setup(Registration::Open, None, false, fixed_time()).await;
    let alice = insert_access_token(
        &app,
        "alice@example.com",
        "account:read tenants:read tenants:write",
    )
    .await;
    let bob = insert_access_token(
        &app,
        "bob@example.com",
        "account:read tenants:read tenants:write",
    )
    .await;
    let auth = format!("Bearer {alice}");

    let mut tenants = Vec::new();
    for index in 0..5 {
        tenants.push(create_tenant_with_token(&app, &alice, &format!("Tenant {index}")).await);
    }
    let (status, _, body) = post_json(
        &app,
        "/api/v1/tenants",
        &[("authorization", &auth)],
        json!({ "name": "Too many", "owner_email": null }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(json(&body)["code"], "tenant-limit-reached", "{body}");

    // A deleted tenant frees up the owner's quota.
    let deleted_id = tenants[0].clone();
    let (status, _, body) = send(
        &app,
        "DELETE",
        &format!("/api/v1/tenants/{deleted_id}"),
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let deleted = json(&body);
    assert_eq!(deleted["deleted_at"], fixed_time().to_string());
    assert_eq!(deleted["restore_by"], fixed_time().add_days(30).to_string());

    // Lists hide deleted tenants by default and show them on request.
    let (status, _, body) = get_headers(&app, "/api/v1/tenants", &[("authorization", &auth)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let active = json(&body);
    assert_eq!(active["items"].as_array().unwrap().len(), 4);
    assert!(
        active["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|tenant| tenant["id"] != deleted_id)
    );
    let (status, _, body) = get_headers(
        &app,
        "/api/v1/tenants?include_deleted=true",
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let all = json(&body);
    assert_eq!(all["items"].as_array().unwrap().len(), 5);
    assert!(
        all["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tenant| tenant["id"] == deleted_id && tenant["deleted_at"].is_string())
    );

    // Deleted tenants are inaccessible and another account cannot restore them.
    for path in [
        format!("/api/v1/tenants/{deleted_id}"),
        format!("/api/v1/tenants/{deleted_id}/restore"),
    ] {
        let method = if path.ends_with("/restore") {
            "POST"
        } else {
            "GET"
        };
        let (status, _, body) = send(
            &app,
            method,
            &path,
            &[("authorization", &format!("Bearer {bob}"))],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
    }

    // The owner restores it once, after which restore conflicts.
    let (status, _, body) = send(
        &app,
        "POST",
        &format!("/api/v1/tenants/{deleted_id}/restore"),
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["deleted_at"], Value::Null);
    let (status, _, body) = send(
        &app,
        "POST",
        &format!("/api/v1/tenants/{deleted_id}/restore"),
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(json(&body)["code"], "not-deleted", "{body}");

    // The quota is enforced again on creation and missing/invalid ids are clear.
    let (status, _, body) = post_json(
        &app,
        "/api/v1/tenants",
        &[("authorization", &auth)],
        json!({ "name": "Still limited", "owner_email": null }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    let missing = mttx_domain::TenantId::generate();
    let (status, _, body) = send(
        &app,
        "DELETE",
        &format!("/api/v1/tenants/{missing}"),
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, _, body) = send(
        &app,
        "POST",
        &format!("/api/v1/tenants/{missing}/restore"),
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let (status, _, body) = get_headers(
        &app,
        "/api/v1/tenants/not-a-tenant",
        &[("authorization", &auth)],
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(json(&body)["code"], "invalid-tenant", "{body}");

    // After the 30-day window an expired tenant cannot be restored.
    let expiring_id = tenants[1].clone();
    let (status, _, body) = send(
        &app,
        "DELETE",
        &format!("/api/v1/tenants/{expiring_id}"),
        &[("authorization", &auth)],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    app.clock.advance_seconds(30 * 24 * 60 * 60 + 1);
    let refreshed = insert_access_token(
        &app,
        "alice@example.com",
        "account:read tenants:read tenants:write",
    )
    .await;
    let (status, _, body) = send(
        &app,
        "POST",
        &format!("/api/v1/tenants/{expiring_id}/restore"),
        &[("authorization", &format!("Bearer {refreshed}"))],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::GONE, "{body}");
    assert_eq!(json(&body)["code"], "tenant-expired", "{body}");
}
