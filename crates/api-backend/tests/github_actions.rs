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
use mttx_testkit::{OidcIssuer, PUBLIC_URL, TestResponseExt, TestServer, new_id, unique_email};
use serde_json::{Value, json};

fn compile_codes(server: &TestServer, config: &ResolvedConfig) -> Result<(), Vec<&'static str>> {
    server
        .state
        .compile_access(config, &Default::default())
        .map(|_| ())
        .map_err(|issues| issues.iter().map(|issue| issue.code).collect())
}

fn ci_config(tenant: &TenantId, owner: &str, providers: Value, access: Value) -> ResolvedConfig {
    let mut entries =
        vec![json!({ "provider": "mattrax", "email": owner, "role": "administrator" })];
    entries.extend(access.as_array().cloned().unwrap_or_default());
    serde_json::from_value(json!({
        "tenant": {
            "id": tenant.as_str(),
            "name": "Acme",
            "providers": providers,
            "roles": { "ci": ["deployments:write", "secrets:read"] },
            "access": entries,
        },
    }))
    .expect("configuration")
}

fn github_provider(issuer: &str) -> Value {
    json!([{ "id": "github", "name": "GitHub", "oidc": { "issuer": issuer } }])
}

fn sign(issuer: &OidcIssuer, iss: &str, aud: &str, sub: &str) -> String {
    issuer.sign(&json!({
        "iss": iss,
        "aud": aud,
        "sub": sub,
        "iat": mttx_testkit::now().unix_timestamp(),
        "exp": mttx_testkit::now().unix_timestamp() + 300,
    }))
}

#[tokio::test]
async fn token_provider_entries_pin_a_subject_and_may_match_nested_claims() {
    let server = TestServer::builder().build().await;
    let tenant = new_id::<TenantId>();
    let owner = unique_email("owner").to_string();
    let providers = github_provider("https://token.actions.githubusercontent.com");

    let without_subject = ci_config(
        &tenant,
        &owner,
        providers.clone(),
        json!([{ "provider": "github", "claims": { "ref": "refs/heads/main" }, "role": "ci" }]),
    );
    let issues = compile_codes(&server, &without_subject).expect_err("no subject");
    assert!(
        issues.contains(&"token-provider-needs-subject"),
        "{issues:?}"
    );

    let nested = ci_config(
        &tenant,
        &owner,
        json!([{ "id": "aws", "name": "AWS", "oidc": { "issuer": "https://abc.tokens.sts.global.api.aws" } }]),
        json!([{
            "provider": "aws",
            "subject": "arn:aws:iam::123456789012:role/deploy",
            "claims": { "https://sts.amazonaws.com/": { "account": "123456789012" } },
            "role": "ci",
        }]),
    );
    assert_eq!(compile_codes(&server, &nested), Ok(()));
}

#[tokio::test]
async fn a_bearer_token_from_an_issuer_no_token_provider_declares_is_refused() {
    let server = TestServer::builder().build().await;
    let tenant = server.tenant().await;
    let issuer = OidcIssuer::start().await;
    let token = sign(
        &issuer,
        "https://other.test",
        PUBLIC_URL,
        "repo:acme/fleet:ref:refs/heads/main",
    );
    server
        .get(format!("/api/v1/tenants/{}/devices", tenant.id))
        .bearer(&token)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "unauthorized");
}

#[tokio::test]
async fn an_id_token_from_a_sign_in_provider_is_not_a_bearer_credential() {
    let server = TestServer::builder().build().await;
    let tenant = server.tenant().await;
    let issuer = OidcIssuer::start().await;
    let alice = unique_email("alice").to_string();
    let config: ResolvedConfig = serde_json::from_value(json!({
        "tenant": {
            "id": tenant.id.as_str(),
            "name": "Acme",
            "providers": [{ "id": "entra", "name": "Entra", "oidc": { "issuer": "https://login.acme.test", "client_id": "acme-app" } }],
            "roles": { "helpdesk": ["devices:read"] },
            "access": [
                { "provider": "mattrax", "email": tenant.owner.as_str(), "role": "administrator" },
                { "provider": "entra", "email": alice, "role": "helpdesk" },
            ],
        },
    }))
    .expect("configuration");
    server.activate_config(&tenant.id, &config).await;
    let id_token = sign(&issuer, "https://login.acme.test", "acme-app", &alice);
    server
        .get(format!("/api/v1/tenants/{}/devices", tenant.id))
        .bearer(&id_token)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "unauthorized");
}

#[tokio::test]
async fn a_token_provider_on_a_private_address_is_never_fetched() {
    let server = TestServer::builder().build().await;
    let tenant = server.tenant().await;
    let issuer = OidcIssuer::start().await;
    let owner = tenant.owner.to_string();
    let config = ci_config(
        &tenant.id,
        &owner,
        github_provider(issuer.issuer()),
        json!([{ "provider": "github", "subject": "repo:acme/fleet:ref:refs/heads/main", "role": "ci" }]),
    );
    server.activate_config(&tenant.id, &config).await;
    let token = sign(
        &issuer,
        issuer.issuer(),
        PUBLIC_URL,
        "repo:acme/fleet:ref:refs/heads/main",
    );
    server
        .post(format!("/api/v1/tenants/{}/deployments", tenant.id))
        .bearer(&token)
        .json(json!({}))
        .send()
        .await
        .assert_error(StatusCode::SERVICE_UNAVAILABLE, "idp-unavailable");
}

#[tokio::test]
async fn a_token_provider_on_the_sign_in_issuer_with_its_audience_is_refused() {
    let server = TestServer::builder()
        .services_url("https://idp.test")
        .build()
        .await;
    let tenant = new_id::<TenantId>();
    let owner = unique_email("owner").to_string();
    let key_id = server.server_key_id().await;
    let config = ci_config(
        &tenant,
        &owner,
        services_audience_provider("https://idp.test", &key_id),
        json!([{ "provider": "github", "subject": "repo:acme/fleet:ref:refs/heads/main", "role": "ci" }]),
    );
    let issues = compile_codes(&server, &config).expect_err("overlapping issuer and audience");
    assert!(
        issues.contains(&"token-provider-overlaps-sign-in"),
        "{issues:?}"
    );
    let origin = ci_config(
        &tenant,
        &owner,
        github_provider("https://idp.test"),
        json!([{ "provider": "github", "subject": "repo:acme/fleet:ref:refs/heads/main", "role": "ci" }]),
    );
    assert!(compile_codes(&server, &origin).is_ok());
}

fn services_audience_provider(issuer: &str, audience: &str) -> Value {
    json!([{ "id": "github", "name": "GitHub", "oidc": { "issuer": issuer, "audience": audience } }])
}

#[tokio::test]
async fn a_token_provider_on_the_services_issuer_with_a_trailing_slash_is_refused() {
    let server = TestServer::builder()
        .services_url("https://idp.test")
        .build()
        .await;
    let tenant = new_id::<TenantId>();
    let owner = unique_email("owner").to_string();
    let key_id = server.server_key_id().await;
    for issuer in ["https://idp.test/", " https://idp.test// "] {
        let config = ci_config(
            &tenant,
            &owner,
            services_audience_provider(issuer, &key_id),
            json!([{ "provider": "github", "subject": "repo:acme/fleet:ref:refs/heads/main", "role": "ci" }]),
        );
        let issues = compile_codes(&server, &config).expect_err("overlapping issuer and audience");
        assert!(
            issues.contains(&"token-provider-overlaps-sign-in"),
            "{issues:?}"
        );
    }
}

#[tokio::test]
async fn a_token_provider_with_a_secret_audience_on_the_services_issuer_is_refused() {
    let server = TestServer::builder()
        .services_url("https://idp.test")
        .build()
        .await;
    let tenant = new_id::<TenantId>();
    let owner = unique_email("owner").to_string();
    let config = ci_config(
        &tenant,
        &owner,
        json!([{ "id": "github", "name": "GitHub", "oidc": { "issuer": "https://idp.test", "audience": { "$secret": "audience", "version": 1 } } }]),
        json!([{ "provider": "github", "subject": "repo:acme/fleet:ref:refs/heads/main", "role": "ci" }]),
    );
    let issues = compile_codes(&server, &config).expect_err("audience could be the server");
    assert!(
        issues.contains(&"token-provider-overlaps-sign-in"),
        "{issues:?}"
    );
}

#[tokio::test]
async fn a_creation_grant_is_never_a_bearer_credential() {
    let server = TestServer::builder().fake_oidc().build().await;
    let tenant = server.tenant().await;
    let issuer = OidcIssuer::start().await;
    let config = ci_config(
        &tenant.id,
        tenant.owner.as_str(),
        github_provider(issuer.issuer()),
        json!([{ "provider": "github", "subject": "user-1", "role": "ci" }]),
    );
    server.activate_config(&tenant.id, &config).await;
    let grants = [
        server.mattrax_idp().services_grant(
            &server.server_key_id().await,
            &tenant.id,
            "user-1",
            "user@example.test",
        ),
        issuer.sign_es256(
            mttx_testkit::GRANT_TYPE,
            &json!({
                "iss": issuer.issuer(),
                "aud": PUBLIC_URL,
                "sub": "user-1",
                "tenant_id": tenant.id.as_str(),
                "iat": mttx_testkit::now().unix_timestamp(),
                "exp": mttx_testkit::now().unix_timestamp() + 300,
            }),
        ),
    ];
    for grant in grants {
        server
            .get(format!("/api/v1/tenants/{}/devices", tenant.id))
            .bearer(&grant)
            .send()
            .await
            .assert_error(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    assert_eq!(issuer.requests_to("/.well-known/openid-configuration"), 0);
}
