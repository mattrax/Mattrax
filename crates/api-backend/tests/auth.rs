#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! Bearer token authentication on the admin API: token lifetime, revocation
//! and identity provider restrictions.

#![allow(clippy::unwrap_used)]

use mttx_api_backend::crypto::{TokenPrefix, format_token, hash_secret};
use mttx_depot::{NewSession, NewTenant};
use mttx_domain::{Email, SessionId, SessionKind, SessionPrincipal, TenantId, Timestamp, TokenId};
use mttx_testkit::{StatusCode, TestResponseExt as _, TestServer, all_scopes, config_json};
use serde_json::json;

/// An access token on a session created directly in the depot.
struct TokenSpec<'a> {
    email: &'a Email,
    idp: Option<&'a str>,
    access_expires_at: Timestamp,
    session_expires_at: Timestamp,
}

impl<'a> TokenSpec<'a> {
    fn new(email: &'a Email) -> Self {
        let now = mttx_testkit::now();
        Self {
            email,
            idp: None,
            access_expires_at: now.add_minutes(15),
            session_expires_at: now.add_days(1),
        }
    }

    async fn create(self, server: &TestServer) -> (String, SessionId) {
        let token_id = mttx_testkit::new_id::<TokenId>();
        let session_id = mttx_testkit::new_id::<SessionId>();
        server
            .depot()
            .session_create(NewSession {
                email: self.email.clone(),
                session_id: session_id.clone(),
                kind: SessionKind::OAuth,
                principal: SessionPrincipal::Account,
                client_id: "mttx-cli".to_owned(),
                scopes: all_scopes(),
                idp: self.idp.map(str::to_owned),
                refresh_id: None,
                refresh_secret_sha256: None,
                access_id: Some(token_id.clone()),
                access_secret_sha256: Some(hash_secret("secret")),
                created_at: mttx_testkit::now().add_minutes(-30),
                session_expires_at: self.session_expires_at,
                access_expires_at: Some(self.access_expires_at),
            })
            .await
            .unwrap();
        (
            format_token(TokenPrefix::Access, &token_id, "secret"),
            session_id,
        )
    }
}

async fn me(server: &TestServer, authorization: &str) -> StatusCode {
    server
        .get("/api/v1/me")
        .header("authorization", authorization)
        .send()
        .await
        .status
}

#[tokio::test]
async fn bearer_scheme_is_case_insensitive() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let token = &tenant.token;

    for header in [
        format!("Bearer {token}"),
        format!("bearer {token}"),
        format!("BEARER  {token} "),
    ] {
        assert_eq!(me(&server, &header).await, StatusCode::OK, "{header}");
    }
    for header in [
        format!("Basic {token}"),
        format!("Bearer{token}"),
        token.clone(),
        "Bearer".to_owned(),
    ] {
        assert_eq!(
            me(&server, &header).await,
            StatusCode::UNAUTHORIZED,
            "{header}"
        );
    }
}

#[tokio::test]
async fn unauthorized_responses_point_to_the_protected_resource_metadata() {
    let server = TestServer::new().await;
    let response = server
        .get("/api/v1/me")
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "unauthorized");
    assert_eq!(
        response.header("www-authenticate"),
        Some(
            "Bearer resource_metadata=\"http://mattrax.test/.well-known/oauth-protected-resource\""
        )
    );

    let metadata = server
        .get("/.well-known/oauth-protected-resource")
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(metadata["resource"], "http://mattrax.test/api/v1");
    assert_eq!(
        metadata["authorization_servers"],
        json!(["http://mattrax.test"])
    );
}

#[tokio::test]
async fn expired_access_token_is_unauthorized() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let (token, _) = TokenSpec {
        access_expires_at: mttx_testkit::now().add_seconds(-1),
        ..TokenSpec::new(&tenant.owner)
    }
    .create(&server)
    .await;

    assert_eq!(
        me(&server, &format!("Bearer {token}")).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn access_token_of_an_expired_session_is_unauthorized() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let (token, _) = TokenSpec {
        session_expires_at: mttx_testkit::now().add_seconds(-1),
        ..TokenSpec::new(&tenant.owner)
    }
    .create(&server)
    .await;

    assert_eq!(
        me(&server, &format!("Bearer {token}")).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn access_token_of_a_revoked_session_is_unauthorized() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let (token, session) = TokenSpec::new(&tenant.owner).create(&server).await;
    assert_eq!(
        me(&server, &format!("Bearer {token}")).await,
        StatusCode::OK
    );

    server
        .depot()
        .session_revoke_by_id(&session, mttx_testkit::now())
        .await
        .unwrap();
    assert_eq!(
        me(&server, &format!("Bearer {token}")).await,
        StatusCode::UNAUTHORIZED
    );
}

/// Adds a second tenant that `owner` administers, without SSO.
async fn second_tenant(server: &TestServer, owner: &Email) -> TenantId {
    let id = mttx_testkit::new_id::<TenantId>();
    server
        .depot()
        .tenant_create(
            NewTenant {
                id: id.clone(),
                name: "Globex".to_owned(),
                created_at: mttx_testkit::now(),
            },
            owner,
        )
        .await
        .unwrap();
    id
}

#[tokio::test]
async fn tenant_sso_tokens_only_reach_the_tenant_whose_provider_signed_them_in() {
    let server = TestServer::new().await;
    let acme = server.tenant().await;
    let globex = second_tenant(&server, &acme.owner).await;
    let mut config = config_json(&acme);
    config["tenant"]["sso"] = json!({
        "providers": [{
            "id": "okta",
            "protocol": "oidc",
            "oidc": { "issuer": "https://okta.example", "client_id": "mattrax" },
        }],
    });
    server.deploy(&acme, &config).await;

    let idp = format!("{}~okta", acme.id);
    let (token, _) = TokenSpec {
        idp: Some(&idp),
        ..TokenSpec::new(&acme.owner)
    }
    .create(&server)
    .await;

    server
        .get(format!("/api/v1/tenants/{}", acme.id))
        .bearer(&token)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .get(format!("/api/v1/tenants/{globex}"))
        .bearer(&token)
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "tenant-not-found");
    server
        .get(format!("/api/v1/tenants/{globex}"))
        .bearer(&acme.token)
        .send()
        .await
        .assert_status(StatusCode::OK);

    server.deploy(&acme, &config_json(&acme)).await;
    server
        .get(format!("/api/v1/tenants/{}", acme.id))
        .bearer(&token)
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "tenant-not-found");
}

#[tokio::test]
async fn a_provider_key_naming_another_tenant_is_not_accepted() {
    let server = TestServer::new().await;
    let acme = server.tenant().await;
    let globex = second_tenant(&server, &acme.owner).await;
    let mut config = config_json(&acme);
    config["tenant"]["sso"] = json!({
        "providers": [{
            "id": "okta",
            "protocol": "oidc",
            "oidc": { "issuer": "https://okta.example", "client_id": "mattrax" },
        }],
    });
    server.deploy(&acme, &config).await;

    // Same provider id, but claiming to be Globex's provider.
    let idp = format!("{globex}~okta");
    let (token, _) = TokenSpec {
        idp: Some(&idp),
        ..TokenSpec::new(&acme.owner)
    }
    .create(&server)
    .await;
    for tenant in [acme.id.as_str(), globex.as_str()] {
        server
            .get(format!("/api/v1/tenants/{tenant}"))
            .bearer(&token)
            .send()
            .await
            .assert_error(StatusCode::NOT_FOUND, "tenant-not-found");
    }
}
