//! Tenant SSO discovery and the sign-in endpoints that can be exercised
//! without a real identity provider.

#![allow(clippy::unwrap_used)]

use mttx_testkit::{
    FakeHttp, FakeResponse, StatusCode, TestResponseExt as _, TestServer, TestTenant, config_json,
    query_param,
};
use serde_json::{Value, json};

async fn deploy_sso(server: &TestServer, tenant: &TestTenant, providers: Value) {
    let mut config = config_json(tenant);
    config["tenant"]["sso"] = json!({ "providers": providers });
    server.deploy(tenant, &config).await;
}

fn oidc_provider(id: &str, issuer: &str, allowed_domains: &[&str]) -> Value {
    json!({
        "id": id,
        "name": format!("{id} sign-in"),
        "protocol": "oidc",
        "allowed_domains": allowed_domains,
        "oidc": { "issuer": issuer, "client_id": "mattrax-client" },
    })
}

async fn providers_for(server: &TestServer, email: &str) -> Vec<Value> {
    server
        .get(format!(
            "/auth/sso/providers?email={}",
            email.replace('+', "%2B")
        ))
        .header("x-forwarded-for", ulid::Ulid::generate().to_string())
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value()["providers"]
        .as_array()
        .unwrap()
        .clone()
}

fn unique_domain(tenant: &TestTenant) -> String {
    let id = tenant.id.as_str().trim_start_matches("tnt_");
    format!("{}.example", id.to_lowercase())
}

fn keys(providers: &[Value]) -> Vec<&str> {
    providers.iter().filter_map(|p| p["key"].as_str()).collect()
}

#[tokio::test]
async fn providers_are_discovered_by_email_domain_without_naming_the_tenant() {
    let server = TestServer::new().await;
    let acme = server.tenant().await;
    let domain = unique_domain(&acme);
    deploy_sso(
        &server,
        &acme,
        json!([
            oidc_provider("okta", "https://okta.example", &[&domain]),
            oidc_provider("anyone", "https://anyone.example", &[]),
        ]),
    )
    .await;
    let okta = format!("{}~okta", acme.id);

    for email in [
        format!("someone@{}", domain.to_uppercase()),
        format!("owner@{domain}"),
    ] {
        let providers = providers_for(&server, &email).await;
        assert_eq!(keys(&providers), [okta.as_str()], "{email}");
        assert_eq!(providers[0]["name"], "okta sign-in");
        assert!(providers[0].get("tenant_id").is_none());
        assert!(providers[0].get("tenant_name").is_none());
    }

    assert!(providers_for(&server, acme.owner.as_str()).await.is_empty());
    assert!(
        providers_for(&server, &format!("a@sub.{domain}"))
            .await
            .is_empty()
    );
    assert!(providers_for(&server, "not-an-email").await.is_empty());
}

#[tokio::test]
async fn providers_stop_being_discovered_when_removed_or_the_tenant_is_deleted() {
    let server = TestServer::new().await;
    let acme = server.tenant().await;
    let domain = unique_domain(&acme);
    let email = format!("someone@{domain}");
    deploy_sso(
        &server,
        &acme,
        json!([oidc_provider("okta", "https://okta.example", &[&domain])]),
    )
    .await;
    assert_eq!(providers_for(&server, &email).await.len(), 1);

    deploy_sso(&server, &acme, json!([])).await;
    assert!(providers_for(&server, &email).await.is_empty());

    deploy_sso(
        &server,
        &acme,
        json!([oidc_provider("okta", "https://okta.example", &[&domain])]),
    )
    .await;
    server
        .delete(format!("/api/v1/tenants/{}", acme.id))
        .bearer(&acme.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
    assert!(providers_for(&server, &email).await.is_empty());
}

#[tokio::test]
async fn provider_discovery_is_rate_limited_per_address() {
    let server = TestServer::new().await;
    let lookup = |ip: &'static str| {
        server
            .get("/auth/sso/providers?email=someone%40example.test")
            .header("x-forwarded-for", ip)
            .send()
    };
    for _ in 0..60 {
        lookup("203.0.113.7").await.assert_status(StatusCode::OK);
    }
    lookup("203.0.113.7")
        .await
        .assert_error(StatusCode::TOO_MANY_REQUESTS, "too-many-requests");
    lookup("203.0.113.8").await.assert_status(StatusCode::OK);
}

#[tokio::test]
async fn starting_sign_in_with_an_unknown_provider_shows_an_error_page() {
    let server = TestServer::new().await;
    let acme = server.tenant().await;
    for key in [
        format!("{}~nope", acme.id),
        "not-a-key".to_owned(),
        "bad~tenant".to_owned(),
        "env~nope".to_owned(),
    ] {
        let response = server
            .get(format!("/auth/sso/{key}/start"))
            .send()
            .await
            .assert_status(StatusCode::BAD_REQUEST);
        assert!(
            response
                .header("content-type")
                .unwrap()
                .starts_with("text/html"),
            "{key}"
        );
        assert!(response.text().contains("Sign-in failed"), "{key}");
    }
}

/// An OIDC issuer whose discovery document points at itself.
async fn fake_issuer() -> FakeHttp {
    let issuer = FakeHttp::start().await;
    let base = issuer.url().to_owned();
    issuer.set_fallback(FakeResponse::json(
        StatusCode::OK,
        &json!({
            "issuer": base,
            "authorization_endpoint": format!("{base}/authorize"),
            "token_endpoint": format!("{base}/token"),
            "jwks_uri": format!("{base}/jwks"),
        }),
    ));
    issuer
}

#[tokio::test]
async fn oidc_start_redirects_with_pkce_nonce_and_signed_state() {
    let server = TestServer::new().await;
    let acme = server.tenant().await;
    let issuer = fake_issuer().await;
    deploy_sso(
        &server,
        &acme,
        json!([oidc_provider("okta", issuer.url(), &[])]),
    )
    .await;
    let key = format!("{}~okta", acme.id);

    let response = server
        .get(format!("/auth/sso/{key}/start?next=%2F%5Cevil.example"))
        .send()
        .await
        .assert_status(StatusCode::FOUND);
    let location = response.header("location").unwrap();
    assert!(
        location.starts_with(&format!("{}/authorize?", issuer.url())),
        "{location}"
    );
    assert_eq!(
        query_param(location, "client_id").as_deref(),
        Some("mattrax-client")
    );
    assert_eq!(
        query_param(location, "redirect_uri"),
        Some(format!("http://mattrax.test/auth/sso/{key}/callback"))
    );
    assert_eq!(
        query_param(location, "code_challenge_method").as_deref(),
        Some("S256")
    );
    assert_eq!(
        query_param(location, "scope").as_deref(),
        Some("openid email profile")
    );
    assert!(query_param(location, "nonce").is_some_and(|nonce| !nonce.is_empty()));
    let state = query_param(location, "state").unwrap();
    let payload: Value = serde_json::from_slice(
        &base64::Engine::decode(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD,
            state.split('.').next().unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(payload["next"], "/", "a backslash path is not a safe next");

    let other = format!("{}~other", acme.id);
    let page = server
        .get(format!("/auth/sso/{other}/callback?code=x&state={state}"))
        .send()
        .await
        .assert_status(StatusCode::BAD_REQUEST)
        .text();
    assert!(page.contains("SSO state does not match provider"), "{page}");
}

#[tokio::test]
async fn oidc_callback_rejects_missing_or_forged_state() {
    let server = TestServer::new().await;
    let acme = server.tenant().await;
    let key = format!("{}~okta", acme.id);
    for (query, message) in [
        ("code=x".to_owned(), "missing OIDC state"),
        (
            "code=x&state=forged".to_owned(),
            "invalid or expired SSO state",
        ),
        (
            "code=x&state=e30.AAAA".to_owned(),
            "invalid or expired SSO state",
        ),
    ] {
        let page = server
            .get(format!("/auth/sso/{key}/callback?{query}"))
            .send()
            .await
            .assert_status(StatusCode::BAD_REQUEST)
            .text();
        assert!(page.contains(message), "{query}: {page}");
        assert!(page.contains("Sign-in failed"));
    }
}

#[tokio::test]
async fn identity_provider_errors_are_shown_escaped() {
    let server = TestServer::new().await;
    let page = server
        .get("/auth/sso/env~oidc/callback?error=%3Cscript%3Ealert(1)%3C%2Fscript%3E")
        .send()
        .await
        .assert_status(StatusCode::BAD_REQUEST)
        .text();
    assert!(!page.contains("<script>"), "{page}");
    assert!(page.contains("&lt;script&gt;"), "{page}");
}

#[tokio::test]
async fn saml_acs_rejects_missing_or_forged_relay_state() {
    let server = TestServer::new().await;
    let acme = server.tenant().await;
    let key = format!("{}~saml", acme.id);
    for (form, message) in [
        (vec![("SAMLResponse", "PHg+")], "missing SAML RelayState"),
        (
            vec![("SAMLResponse", "PHg+"), ("RelayState", "forged.sig")],
            "invalid or expired SSO state",
        ),
    ] {
        let page = server
            .post(format!("/auth/sso/{key}/acs"))
            .form(&form)
            .send()
            .await
            .assert_status(StatusCode::BAD_REQUEST)
            .text();
        assert!(page.contains(message), "{form:?}: {page}");
    }
}
