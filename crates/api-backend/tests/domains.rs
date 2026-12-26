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
    StatusCode, TestResponse, TestResponseExt, TestServer, TestTenant, minimal_config, unique_email,
};
use serde_json::{Value, json};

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

fn domains_path(tenant: &TestTenant) -> String {
    format!("/api/v1/tenants/{}/domains", tenant.id)
}

/// The record name, purpose and status of each record a domain status lists.
fn summary(status: &Value) -> Vec<(String, String, String)> {
    status["records"]
        .as_array()
        .expect("records")
        .iter()
        .map(|record| {
            let field = |key: &str| record[key].as_str().expect(key).to_owned();
            (field("name"), field("purpose"), field("status"))
        })
        .collect()
}

fn record(name: &str, purpose: &str, status: &str) -> (String, String, String) {
    (name.to_owned(), purpose.to_owned(), status.to_owned())
}

#[tokio::test]
async fn reading_domains_needs_deployments_read() {
    let server = server().await;
    let tenant = server.tenant().await;
    let reader = unique_email("reader");
    let writer = unique_email("writer");
    let mut config = serde_json::to_value(minimal_config(&tenant.id, &tenant.owner)).unwrap();
    config["tenant"]["roles"] = json!({
        "reader": ["deployments:read"],
        "writer": ["deployments:write"],
    });
    config["tenant"]["access"].as_array_mut().unwrap().extend([
        json!({ "provider": "mattrax", "email": reader.as_str(), "role": "reader" }),
        json!({ "provider": "mattrax", "email": writer.as_str(), "role": "writer" }),
    ]);
    server.deploy(&tenant, &config).await;
    let reader_token = server.session_for(&reader).await;
    let writer_token = server.session_for(&writer).await;

    server
        .get_as(domains_path(&tenant), &reader_token)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .get_as(domains_path(&tenant), &writer_token)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
}

#[tokio::test]
async fn a_tenant_without_a_domain_reports_only_its_management_url() {
    let server = server().await;
    let tenant = server.tenant().await;
    let view: Value = server
        .get_as(domains_path(&tenant), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json();
    assert_eq!(view["domain"], Value::Null);
    assert_eq!(
        view["management_url"],
        format!("https://{}", default_host(&tenant))
    );
    assert_eq!(view["default_management_url"], view["management_url"]);
    assert_eq!(view["target"], "mattrax.test");
}

#[tokio::test]
async fn a_domain_reports_each_record_with_its_live_status() {
    let server = server().await;
    let tenant = server.tenant().await;
    server.web.txt(
        "_mattrax.globex.example",
        &format!("mattrax-tenant={}", tenant.id),
    );
    server
        .web
        .cname("enterpriseenrollment.globex.example", "mattrax.test.");
    server
        .web
        .cname("androidenrollment.globex.example", "elsewhere.example.");

    let status: Value = server
        .get_as(
            format!(
                "{}/globex.example?management_host=mdm.globex.example",
                domains_path(&tenant)
            ),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json();
    assert_eq!(status["domain"], "globex.example");
    assert_eq!(status["verified"], false);
    assert_eq!(status["trusted"], false);
    assert_eq!(
        summary(&status),
        vec![
            record("_mattrax.globex.example", "verification", "ok"),
            record(
                "enterpriseenrollment.globex.example",
                "windows-discovery",
                "ok"
            ),
            record(
                "androidenrollment.globex.example",
                "android-discovery",
                "mismatch"
            ),
            record("mdm.globex.example", "management", "missing"),
        ]
    );
    assert_eq!(status["records"][2]["found"], json!(["elsewhere.example"]));
    assert_eq!(status["records"][0]["record_type"], "TXT");
    assert_eq!(status["records"][1]["record_type"], "CNAME");
}

#[tokio::test]
async fn a_trusted_domain_needs_no_verification_record() {
    let server = server().await;
    let tenant = server.tenant().await;
    let status: Value = server
        .get_as(
            format!("{}/acme.example", domains_path(&tenant)),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json();
    assert_eq!(status["trusted"], true);
    assert_eq!(
        summary(&status),
        vec![
            record(
                "enterpriseenrollment.acme.example",
                "windows-discovery",
                "missing"
            ),
            record(
                "androidenrollment.acme.example",
                "android-discovery",
                "missing"
            ),
        ]
    );
}

#[tokio::test]
async fn a_claimed_domain_is_verified_and_its_custom_host_is_the_management_url() {
    let server = server().await;
    let tenant = server.tenant().await;
    server.web.txt(
        "_mattrax.globex.example",
        &format!("mattrax-tenant={}", tenant.id),
    );
    server
        .web
        .cname("enterpriseenrollment.globex.example", "mattrax.test.");
    server.web.cname("mdm.globex.example", "mattrax.test.");
    claim(
        &server,
        &tenant,
        "globex.example",
        Some("mdm.globex.example"),
    )
    .await;

    let view: Value = server
        .get_as(domains_path(&tenant), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json();
    assert_eq!(view["management_url"], "https://mdm.globex.example");
    assert_eq!(
        view["default_management_url"],
        format!("https://{}", default_host(&tenant))
    );
    assert_eq!(view["domain"]["verified"], true);
    assert_eq!(
        summary(&view["domain"]),
        vec![
            record("_mattrax.globex.example", "verification", "ok"),
            record(
                "enterpriseenrollment.globex.example",
                "windows-discovery",
                "ok"
            ),
            record(
                "androidenrollment.globex.example",
                "android-discovery",
                "missing"
            ),
            record("mdm.globex.example", "management", "ok"),
        ]
    );
    assert_eq!(view["domain"]["records"][2]["value"], "mdm.globex.example");
}

#[tokio::test]
async fn a_management_host_outside_the_domain_is_refused() {
    let server = server().await;
    let tenant = server.tenant().await;
    server
        .get_as(
            format!(
                "{}/globex.example?management_host=mdm.other.example",
                domains_path(&tenant)
            ),
            &tenant.token,
        )
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-domain");
    server
        .get_as(
            format!("{}/not%20a%20host", domains_path(&tenant)),
            &tenant.token,
        )
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-domain");
}

#[tokio::test]
async fn domain_connect_offers_the_apply_url_when_the_provider_supports_the_template() {
    let server = server().await;
    let tenant = server.tenant().await;
    server
        .web
        .txt("_domainconnect.globex.example", "api.dc.test");
    server.web.page(
        "https://api.dc.test/v2/globex.example/settings",
        StatusCode::OK,
        &json!({
            "providerName": "dc",
            "providerDisplayName": "Example DNS",
            "urlSyncUX": "https://sync.dc.test",
            "urlAPI": "https://api.dc.test",
        }),
    );
    server.web.page(
        "https://api.dc.test/v2/domainTemplates/providers/mattrax.app/services/tenant",
        StatusCode::OK,
        &json!({}),
    );

    let status: Value = server
        .get_as(
            format!("{}/globex.example", domains_path(&tenant)),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json();
    assert_eq!(status["domain_connect"]["provider_name"], "Example DNS");
    let apply_url = status["domain_connect"]["apply_url"]
        .as_str()
        .expect("an apply URL");
    assert_eq!(
        apply_url,
        format!(
            "https://sync.dc.test/v2/domainTemplates/providers/mattrax.app/services/tenant/apply?domain=globex.example&tenant={}&target=mattrax.test&management={}",
            tenant.id,
            default_host(&tenant)
        )
    );
}

#[tokio::test]
async fn domain_connect_is_absent_when_the_provider_lacks_the_template() {
    let server = server().await;
    let tenant = server.tenant().await;
    server
        .web
        .txt("_domainconnect.globex.example", "api.dc.test");
    server.web.page(
        "https://api.dc.test/v2/globex.example/settings",
        StatusCode::OK,
        &json!({
            "providerName": "dc",
            "urlSyncUX": "https://sync.dc.test",
            "urlAPI": "https://api.dc.test",
        }),
    );
    server.web.page(
        "https://api.dc.test/v2/domainTemplates/providers/mattrax.app/services/tenant",
        StatusCode::NOT_FOUND,
        &json!({}),
    );
    let status: Value = server
        .get_as(
            format!("{}/globex.example", domains_path(&tenant)),
            &tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json();
    assert_eq!(status["domain_connect"], Value::Null);
}
