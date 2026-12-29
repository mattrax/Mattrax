#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]

use http::StatusCode;
use mttx_api_backend::identity::sessions;
use mttx_api_backend::identity::sign_in;
use mttx_api_backend::identity::sign_in::Origin;
use mttx_config_schema::ResolvedConfig;
use mttx_domain::Issue;
use mttx_domain::TenantId;
use mttx_testkit::{
    Credential, DpopKey, PUBLIC_URL, TestResponseExt, TestServer, new_id, unique_email,
};
use serde_json::{Value, json};

fn config(tenant: &TenantId, providers: Value, roles: Value, access: Value) -> ResolvedConfig {
    serde_json::from_value(json!({
        "tenant": { "id": tenant.as_str(), "name": "Acme", "providers": providers, "roles": roles, "access": access }
    }))
    .expect("configuration")
}

fn identity_key(config: &ResolvedConfig, provider: &str) -> String {
    config
        .tenant
        .providers
        .iter()
        .find(|candidate| candidate.id == provider)
        .and_then(|candidate| candidate.identity_key(Some(PUBLIC_URL)))
        .expect("provider identity")
}

async fn session_through(
    server: &TestServer,
    provider: &str,
    origin: &Origin,
    subject: &str,
    email: &str,
) -> Credential {
    let key = DpopKey::generate();
    let claims = json!({ "sub": subject, "email": email, "email_verified": true });
    let identity = sign_in::identity_from_claims(provider, subject, &claims);
    let secret = sessions::create(
        &server.state.env(),
        &sign_in::SignIn {
            identity,
            origin: origin.clone(),
            idp_refresh_token: None,
        },
        Some(key.thumbprint()),
    )
    .await
    .expect("session");
    Credential { secret, key }
}

fn compile(server: &TestServer, config: &ResolvedConfig) -> Result<(), Vec<String>> {
    server
        .state
        .compile_access(config, &Default::default())
        .map(|_| ())
        .map_err(|issues: Vec<Issue>| issues.iter().map(|issue| issue.code.to_string()).collect())
}

#[tokio::test]
async fn entries_grant_the_permissions_of_the_entries_that_match() {
    let server = TestServer::builder().build().await;
    let tenant = server.tenant().await;
    let alice = unique_email("alice");
    let bob = unique_email("bob");
    let mallory = unique_email("mallory");
    let config = config(
        &tenant.id,
        json!([{ "id": "entra", "name": "Acme Entra", "oidc": { "issuer": "https://login.acme.test", "client_id": "acme-app" } }]),
        json!({ "helpdesk": ["devices:read"], "auditor": ["deployments:read"] }),
        json!([
            { "provider": "mattrax", "email": tenant.owner.as_str(), "role": "administrator" },
            { "provider": "entra", "email": alice.as_str(), "role": "helpdesk" },
            { "provider": "entra", "subject": bob.as_str(), "role": "auditor" },
        ]),
    );
    server.activate_config(&tenant.id, &config).await;
    let entra = identity_key(&config, "entra");
    let origin = Origin::Tenant(tenant.id.clone(), "entra".to_owned());
    let alice_session =
        session_through(&server, &entra, &origin, alice.as_str(), alice.as_str()).await;
    let bob_session = session_through(&server, &entra, &origin, bob.as_str(), bob.as_str()).await;
    let mallory_session =
        session_through(&server, &entra, &origin, mallory.as_str(), mallory.as_str()).await;

    let devices = format!("/api/v1/tenants/{}/devices", tenant.id);
    let deployments = format!("/api/v1/tenants/{}/deployments", tenant.id);
    let secrets = format!("/api/v1/tenants/{}/secrets", tenant.id);

    server
        .get_as(devices.clone(), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .get_as(deployments.clone(), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .get_as(secrets.clone(), &tenant.token)
        .send()
        .await
        .assert_status(StatusCode::OK);

    server
        .get_as(devices.clone(), &alice_session)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .get_as(secrets.clone(), &alice_session)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");
    server
        .get_as(deployments.clone(), &alice_session)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");

    server
        .get_as(deployments.clone(), &bob_session)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .get_as(devices.clone(), &bob_session)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-permission");

    server
        .get_as(devices, &mallory_session)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "no-access");
}

#[tokio::test]
async fn a_session_whose_origin_provider_changed_is_refused() {
    let server = TestServer::builder().build().await;
    let tenant = server.tenant().await;
    let alice = unique_email("alice");
    let config = config(
        &tenant.id,
        json!([{ "id": "entra", "name": "Acme Entra", "oidc": { "issuer": "https://login.acme.test", "client_id": "acme-app" } }]),
        json!({ "helpdesk": ["devices:read"] }),
        json!([
            { "provider": "mattrax", "email": tenant.owner.as_str(), "role": "administrator" },
            { "provider": "entra", "email": alice.as_str(), "role": "helpdesk" },
        ]),
    );
    server.activate_config(&tenant.id, &config).await;
    let other_identity = "oidc:https://login.other.test#other-app";
    let session = session_through(
        &server,
        other_identity,
        &Origin::Tenant(tenant.id.clone(), "entra".to_owned()),
        alice.as_str(),
        alice.as_str(),
    )
    .await;

    server
        .get_as(format!("/api/v1/tenants/{}/devices", tenant.id), &session)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "session-expired");
}

#[tokio::test]
async fn required_narrowing_is_checked_when_access_compiles() {
    let server = TestServer::builder().build().await;
    let tenant = new_id::<TenantId>();
    let owner = unique_email("owner");
    let admin = json!({ "provider": "mattrax", "email": owner.as_str(), "role": "administrator" });
    let github = json!([{ "id": "github", "name": "GitHub", "oidc": { "issuer": "https://token.actions.githubusercontent.com" } }]);
    let cases = [
        (
            "a mattrax entry that narrows by nothing",
            json!([]),
            json!({ "viewer": ["devices:read"] }),
            json!([admin.clone(), { "provider": "mattrax", "role": "viewer" }]),
            "access-not-narrowed",
        ),
        (
            "a token provider entry without a subject",
            github.clone(),
            json!({ "ci": ["deployments:write"] }),
            json!([admin.clone(), { "provider": "github", "claims": { "repository": "acme/fleet" }, "role": "ci" }]),
            "token-provider-needs-subject",
        ),
        (
            "no administrator granted through a sign-in provider",
            json!([]),
            json!({ "viewer": ["devices:read"] }),
            json!([{ "provider": "mattrax", "email": owner.as_str(), "role": "self-enrollment" }]),
            "sign-in-admin-required",
        ),
    ];
    for (name, providers, roles, access, code) in cases {
        let config = config(&tenant, providers, roles, access);
        let issues = compile(&server, &config).expect_err(name);
        assert!(issues.contains(&code.to_owned()), "{name}: {issues:?}");
    }

    let valid = config(
        &tenant,
        github,
        json!({ "ci": ["deployments:write", "secrets:read"], "spare": ["apns:read"] }),
        json!([
            admin,
            { "provider": "mattrax", "email_domain": "acme.test", "claims": { "email_verified": true }, "role": "spare" },
            { "provider": "github", "subject": "repo:acme/fleet:ref:refs/heads/main", "role": "ci" },
        ]),
    );
    assert_eq!(compile(&server, &valid), Ok(()));
}

#[tokio::test]
async fn the_tenant_list_shows_exactly_the_tenants_whose_rules_grant_access() {
    let server = TestServer::builder().build().await;
    let first = server.tenant_named("First").await;
    let second = server.tenant_named("Second").await;
    let third = server.tenant_named("Third").await;
    let config = config(
        &third.id,
        json!([]),
        json!({ "viewer": ["devices:read"] }),
        json!([
            { "provider": "mattrax", "email": third.owner.as_str(), "role": "administrator" },
            { "provider": "mattrax", "email": first.owner.as_str(), "role": "viewer" },
        ]),
    );
    server.activate_config(&third.id, &config).await;

    let body = server
        .get_as("/api/v1/tenants", &first.token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    let mut listed: Vec<String> = body["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|entry| entry["id"].as_str().expect("id").to_owned())
        .collect();
    listed.sort();
    let mut expected = vec![first.id.to_string(), third.id.to_string()];
    expected.sort();
    assert_eq!(listed, expected);
    assert!(!listed.contains(&second.id.to_string()));
}
