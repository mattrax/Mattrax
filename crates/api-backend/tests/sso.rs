#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]

use http::StatusCode;
use mttx_config_schema::ResolvedConfig;
use mttx_domain::TenantId;
use mttx_testkit::{PUBLIC_URL, TestResponseExt, TestServer, new_id, unique_email};
use serde_json::{Value, json};

fn compile_codes(server: &TestServer, config: &ResolvedConfig) -> Result<(), Vec<String>> {
    server
        .state
        .compile_access(config, &Default::default())
        .map(|_| ())
        .map_err(|issues| issues.iter().map(|issue| issue.code.to_string()).collect())
}

fn tenant_config(tenant: &TenantId, providers: Value, owner: &str) -> ResolvedConfig {
    serde_json::from_value(json!({
        "tenant": {
            "id": tenant.as_str(),
            "name": "Acme",
            "providers": providers,
            "roles": { "helpdesk": ["devices:read"] },
            "access": [
                { "provider": "mattrax", "email": owner, "role": "administrator" },
            ],
        },
    }))
    .expect("configuration")
}

async fn begin(
    server: &TestServer,
    tenant: &TenantId,
    provider: &str,
    return_to: &str,
) -> mttx_testkit::TestResponse {
    server
        .post("/internal/auth/sso/start")
        .header("origin", PUBLIC_URL)
        .json(json!({ "provider": provider, "tenant": tenant, "return_to": return_to }))
        .send()
        .await
}

#[tokio::test]
async fn the_service_provider_metadata_names_this_server_as_the_endpoints() {
    let server = TestServer::builder().build().await;
    let response = server
        .get("/auth/sso/metadata")
        .send()
        .await
        .assert_status(StatusCode::OK);
    assert_eq!(
        response.header("content-type"),
        Some("application/samlmetadata+xml")
    );
    let xml = response.text();
    assert!(
        xml.contains(&format!("{PUBLIC_URL}/auth/sso/metadata")),
        "{xml}"
    );
    assert!(xml.contains(&format!("{PUBLIC_URL}/auth/sso/acs")), "{xml}");
}

#[tokio::test]
async fn sign_in_return_paths_must_stay_on_this_server() {
    let server = TestServer::builder().build().await;
    let tenant = server.tenant().await;
    for return_to in [
        "https://evil.example/",
        "//evil.example/path",
        "/\\evil.example",
    ] {
        let response = server
            .post("/internal/auth/sso/start")
            .header("origin", PUBLIC_URL)
            .json(json!({ "provider": "mattrax", "tenant": tenant.id, "return_to": return_to }))
            .send()
            .await;
        response.assert_error(StatusCode::BAD_REQUEST, "invalid-return-to");
    }
}

#[tokio::test]
async fn form_posted_sign_ins_are_checked_like_json_ones() {
    let server = TestServer::builder().build().await;
    let tenant = server.tenant().await;
    let form = |provider: String, return_to: &'static str| {
        let server = &server;
        let tenant = tenant.id.to_string();
        async move {
            server
                .post("/internal/auth/sso/start")
                .header("origin", PUBLIC_URL)
                .form(&[
                    ("provider", provider.as_str()),
                    ("tenant", tenant.as_str()),
                    ("return_to", return_to),
                ])
                .send()
                .await
        }
    };
    form("mattrax".into(), "https://evil.example/")
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-return-to");
    form("undeclared".into(), "/")
        .await
        .assert_error(StatusCode::NOT_FOUND, "provider-not-found");
    server
        .post("/internal/auth/sso/start")
        .header("origin", PUBLIC_URL)
        .form(&[("provider", "tenant-provider"), ("return_to", "/")])
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "tenant-required");
}

#[tokio::test]
async fn sign_in_starts_for_a_provider_the_tenant_declares_only() {
    let server = TestServer::builder().build().await;
    let tenant = server.tenant().await;
    begin(&server, &tenant.id, "undeclared", "/")
        .await
        .assert_error(StatusCode::NOT_FOUND, "provider-not-found");
}

#[tokio::test]
async fn identity_providers_on_private_addresses_are_refused_without_a_request() {
    let server = TestServer::builder().build().await;
    let tenant = server.tenant().await;
    let owner = tenant.owner.to_string();
    let config = tenant_config(
        &tenant.id,
        json!([
            { "id": "saml-private", "name": "A", "saml": { "metadata_url": "https://10.0.0.5/metadata.xml" } },
            { "id": "saml-loopback", "name": "B", "saml": { "metadata_url": "https://127.0.0.1:9/metadata.xml" } },
            { "id": "oidc-loopback", "name": "C", "oidc": { "issuer": "https://[::1]:9", "client_id": "client" } },
        ]),
        &owner,
    );
    server.activate_config(&tenant.id, &config).await;
    for provider in ["saml-private", "saml-loopback", "oidc-loopback"] {
        begin(&server, &tenant.id, provider, "/")
            .await
            .assert_error(StatusCode::BAD_GATEWAY, "idp-unavailable");
    }
}

#[tokio::test]
async fn provider_identities_must_be_distinct_and_not_mattrax_sso() {
    let server = TestServer::builder()
        .services_url("https://idp.test")
        .build()
        .await;
    let tenant = new_id::<TenantId>();
    let owner = unique_email("owner").to_string();
    let key_id = server.server_key_id().await;

    let copy = tenant_config(
        &tenant,
        json!([{ "id": "copy", "name": "Copy", "oidc": { "issuer": "https://idp.test", "client_id": key_id } }]),
        &owner,
    );
    let issues = compile_codes(&server, &copy).expect_err("Mattrax SSO");
    assert!(
        issues.contains(&"provider-is-mattrax".to_owned()),
        "{issues:?}"
    );

    let duplicated = tenant_config(
        &tenant,
        json!([
            { "id": "one", "name": "One", "oidc": { "issuer": "https://idp.acme.test", "client_id": "same" } },
            { "id": "two", "name": "Two", "oidc": { "issuer": "https://idp.acme.test", "client_id": "same" } },
        ]),
        &owner,
    );
    assert!(
        compile_codes(&server, &duplicated).is_err(),
        "two providers with one identity were accepted"
    );
}

#[tokio::test]
async fn a_tenant_offers_mattrax_only_when_an_access_entry_names_it() {
    let fake = mttx_testkit::OidcIssuer::start().await;
    let server = TestServer::builder()
        .services_url(fake.issuer())
        .build()
        .await;
    let start = |tenant: TenantId| {
        let server = &server;
        async move {
            server
                .post("/internal/auth/sso/start")
                .header("origin", PUBLIC_URL)
                .json(json!({ "provider": "mattrax", "tenant": tenant, "return_to": "/" }))
                .send()
                .await
        }
    };

    let offering = server.tenant().await;
    start(offering.id.clone())
        .await
        .assert_status(StatusCode::SEE_OTHER);

    let entra_only = server.tenant().await;
    let owner = unique_email("owner");
    let config: ResolvedConfig = serde_json::from_value(json!({
        "tenant": {
            "id": entra_only.id.as_str(),
            "name": "Acme",
            "providers": [{ "id": "entra", "name": "Entra", "oidc": { "issuer": "https://login.acme.test", "client_id": "acme-app" } }],
            "access": [{ "provider": "entra", "email": owner.as_str(), "role": "administrator" }],
        },
    }))
    .unwrap();
    server.activate_config(&entra_only.id, &config).await;
    start(entra_only.id.clone())
        .await
        .assert_error(StatusCode::FORBIDDEN, "provider-not-offered");
    let offered = server
        .get(format!("/api/v1/auth/providers?tenant={}", entra_only.id))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    let ids: Vec<&str> = offered["providers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|provider| provider["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["entra"]);
}

#[tokio::test]
async fn provider_mattrax_needs_cloud_services() {
    let server = TestServer::builder().services_off().build().await;
    let tenant = new_id::<TenantId>();
    let owner = unique_email("owner").to_string();
    let issues = compile_codes(&server, &tenant_config(&tenant, json!([]), &owner))
        .expect_err("mattrax with services off");
    assert!(
        issues.contains(&"mattrax-unavailable".to_owned()),
        "{issues:?}"
    );
}
