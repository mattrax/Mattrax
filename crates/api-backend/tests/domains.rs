#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! The TLS ask endpoint: which hostnames this server serves, for a reverse proxy's
//! on-demand certificates.

use mttx_testkit::{
    StatusCode, TestResponse, TestResponseExt, TestServer, TestTenant, minimal_config,
};
use serde_json::json;

const TEMPLATE: &str = "https://{tenant}.manage.mattrax.test";

async fn server() -> TestServer {
    TestServer::builder()
        .fake_oidc()
        .management_url(TEMPLATE)
        .trusted_domains(&["acme.example"])
        .build()
        .await
}

async fn ask(server: &TestServer, domain: &str) -> TestResponse {
    server
        .get(format!("/.well-known/mattrax-tls?domain={domain}"))
        .send()
        .await
}

/// A tenant's default management host.
fn default_host(tenant: &TestTenant) -> String {
    let label = tenant
        .id
        .as_str()
        .trim_start_matches("tnt_")
        .to_ascii_lowercase();
    format!("{label}.manage.mattrax.test")
}

/// Deploy a configuration that claims `domain` and, when given, `management_host`.
async fn claim(
    server: &TestServer,
    tenant: &TestTenant,
    domain: &str,
    management_host: Option<&str>,
) {
    let mut config = serde_json::to_value(minimal_config(&tenant.id, &tenant.owner)).unwrap();
    config["tenant"]["domain"] = json!(domain);
    if let Some(host) = management_host {
        config["tenant"]["management_host"] = json!(host);
    }
    server.deploy(tenant, &config).await;
}

#[tokio::test]
async fn the_public_host_is_served() {
    let server = server().await;
    ask(&server, "mattrax.test")
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn an_unknown_host_is_not_served() {
    let server = server().await;
    ask(&server, "unknown.example")
        .await
        .assert_status(StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_missing_or_invalid_domain_is_refused() {
    let server = server().await;
    server
        .get("/.well-known/mattrax-tls")
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-domain");
    ask(&server, "not%20a%20host")
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-domain");
}

#[tokio::test]
async fn a_tenants_default_host_is_served_and_a_deleted_tenants_is_not() {
    let server = server().await;
    let tenant = server.tenant().await;
    let response = ask(&server, &default_host(&tenant))
        .await
        .assert_status(StatusCode::OK);
    assert_eq!(response.header("cache-control"), Some("no-store"));

    server
        .delete_as(format!("/api/v1/tenants/{}", tenant.id), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
    ask(&server, &default_host(&tenant))
        .await
        .assert_status(StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn enterprise_enrollment_of_the_active_domain_is_served() {
    let server = server().await;
    let tenant = server.tenant().await;
    claim(&server, &tenant, "acme.example", None).await;
    ask(&server, "enterpriseenrollment.acme.example")
        .await
        .assert_status(StatusCode::OK);
    ask(&server, "enterpriseenrollment.globex.example")
        .await
        .assert_status(StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_tenants_management_host_is_served() {
    let server = server().await;
    let tenant = server.tenant().await;
    claim(&server, &tenant, "acme.example", Some("mdm.acme.example")).await;
    ask(&server, "mdm.acme.example")
        .await
        .assert_status(StatusCode::OK);
}
