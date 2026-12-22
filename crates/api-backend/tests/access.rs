#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! Tenant isolation and scope enforcement across the admin API.

use mttx_testkit::{StatusCode, TestServer};

#[tokio::test]
async fn account_cannot_read_another_tenants_resources() {
    let server = TestServer::new().await;
    let acme = server.tenant_named("Acme").await;
    let globex = server.tenant_named("Globex").await;

    for path in [
        format!("/api/v1/tenants/{}", globex.id),
        format!("/api/v1/tenants/{}/devices", globex.id),
        format!("/api/v1/tenants/{}/secrets", globex.id),
        format!("/api/v1/tenants/{}/deployments", globex.id),
    ] {
        let response = server.get(&path).bearer(&acme.token).send().await;
        assert!(
            matches!(
                response.status,
                StatusCode::FORBIDDEN | StatusCode::NOT_FOUND
            ),
            "GET {path} as another tenant's owner returned {}: {}",
            response.status,
            response.text()
        );
    }

    server
        .get(format!("/api/v1/tenants/{}", acme.id))
        .bearer(&acme.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn token_without_scope_is_rejected() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let read_only = server.token_for(&tenant.owner, "secrets:read").await;

    server
        .get(format!("/api/v1/tenants/{}/secrets", tenant.id))
        .bearer(&read_only)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .put(format!("/api/v1/tenants/{}/secrets/db-password", tenant.id))
        .bearer(&read_only)
        .json(serde_json::json!({ "value": "hunter2" }))
        .send()
        .await
        .assert_status(StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn missing_or_malformed_bearer_token_is_unauthorized() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let path = format!("/api/v1/tenants/{}/devices", tenant.id);

    server
        .get(&path)
        .send()
        .await
        .assert_status(StatusCode::UNAUTHORIZED);
    for token in [
        "",
        "garbage",
        "mttx_at_notreal",
        &format!("{}x", tenant.token),
    ] {
        server
            .get(&path)
            .bearer(token)
            .send()
            .await
            .assert_status(StatusCode::UNAUTHORIZED);
    }
}
