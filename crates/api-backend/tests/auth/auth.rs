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
use mttx_domain::{Email, TenantId};
use mttx_testkit::TestClock;
use mttx_testkit::{DpopKey, PUBLIC_URL, TestResponseExt, TestServer, unique_email};
use serde_json::json;

async fn cookie_session_through(
    server: &TestServer,
    provider: &str,
    origin: &Origin,
    subject: &str,
    email: &str,
) -> String {
    let claims = json!({ "sub": subject, "email": email, "email_verified": true });
    let identity = sign_in::identity_from_claims(provider, subject, &claims);
    sessions::create(
        &server.state.env(),
        &sign_in::SignIn {
            identity,
            origin: origin.clone(),
            idp_refresh_token: None,
        },
        None,
    )
    .await
    .expect("session")
}

fn cookie(secret: &str) -> String {
    format!("__Host-mattrax_session={secret}")
}

fn entra_config(
    tenant: &TenantId,
    owner: &Email,
    alice: &Email,
    max_session_age: Option<&str>,
) -> ResolvedConfig {
    let mut provider = json!({ "id": "entra", "name": "Acme Entra", "oidc": { "issuer": "https://login.acme.test", "client_id": "acme-app" } });
    if let Some(age) = max_session_age {
        provider["max_session_age"] = json!(age);
    }
    serde_json::from_value(json!({
        "tenant": {
            "id": tenant.as_str(),
            "name": "Acme",
            "providers": [provider],
            "roles": { "helpdesk": ["devices:read"] },
            "access": [
                { "provider": "mattrax", "email": owner.as_str(), "role": "administrator" },
                { "provider": "entra", "email": alice.as_str(), "role": "helpdesk" },
            ],
        },
    }))
    .expect("configuration")
}

fn entra_identity(config: &ResolvedConfig) -> String {
    config.tenant.providers[0]
        .identity_key(Some(PUBLIC_URL))
        .expect("identity")
}

#[tokio::test]
async fn session_reports_its_identity() {
    let server = TestServer::new().await;
    let alice = unique_email("alice");

    let session = server.session_for(&alice).await;
    let body = server
        .get_as("/api/v1/auth/session", &session)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(body["actor"]["provider"], json!(server.mattrax_identity()));
    assert_eq!(body["actor"]["subject"], json!(alice.as_str()));
    assert_eq!(body["actor"]["email"], json!(alice.as_str()));
}

#[tokio::test]
async fn dpop_sessions_need_a_proof_for_this_request_made_with_their_key() {
    let server = TestServer::builder().build().await;
    let alice = unique_email("alice");
    let session = server.session_for(&alice).await;
    let url = format!("{PUBLIC_URL}/api/v1/auth/session");
    let authorization = format!("DPoP {}", session.secret);

    server
        .get_as("/api/v1/auth/session", &session)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .get("/api/v1/auth/session")
        .header("authorization", &authorization)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "unauthorized");
    server
        .get("/api/v1/auth/session")
        .header("authorization", &authorization)
        .header(
            "dpop",
            session.key.proof(
                "GET",
                &format!("{PUBLIC_URL}/api/v1/tenants"),
                Some(&session.secret),
                server.state.now(),
            ),
        )
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "unauthorized");
    server
        .get("/api/v1/auth/session")
        .header("authorization", &authorization)
        .header(
            "dpop",
            DpopKey::generate().proof("GET", &url, Some(&session.secret), server.state.now()),
        )
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "unauthorized");
    server
        .get("/api/v1/auth/session")
        .header("authorization", &authorization)
        .header(
            "dpop",
            session
                .key
                .proof("POST", &url, Some(&session.secret), server.state.now()),
        )
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "unauthorized");

    let browser_secret = cookie_session_through(
        &server,
        &server.mattrax_identity(),
        &Origin::Mattrax,
        alice.as_str(),
        alice.as_str(),
    )
    .await;
    server
        .get("/api/v1/auth/session")
        .header("authorization", format!("DPoP {browser_secret}"))
        .header(
            "dpop",
            session
                .key
                .proof("GET", &url, Some(&browser_secret), server.state.now()),
        )
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "unauthorized");

    server
        .get("/api/v1/auth/session")
        .header("authorization", format!("dpop {}", session.secret))
        .header(
            "dpop",
            session
                .key
                .proof("GET", &url, Some(&session.secret), server.state.now()),
        )
        .send()
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn signing_out_revokes_the_session_for_every_later_request() {
    let server = TestServer::builder().build().await;
    let owner = server.tenant().await;
    server
        .delete_as("/api/v1/auth/session", &owner.token)
        .send()
        .await
        .assert_status(StatusCode::NO_CONTENT);
    server
        .get_as("/api/v1/auth/session", &owner.token)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "session-revoked");
    server
        .get_as(
            format!("/api/v1/tenants/{}/devices", owner.id),
            &owner.token,
        )
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "session-revoked");
}

#[tokio::test]
async fn an_oidc_session_without_a_refresh_token_ends_at_its_claims_recheck() {
    let clock = TestClock::start();
    let server = TestServer::builder().clock(clock.clone()).build().await;
    let alice = unique_email("alice");
    let secret = cookie_session_through(
        &server,
        &server.mattrax_identity(),
        &Origin::Mattrax,
        alice.as_str(),
        alice.as_str(),
    )
    .await;

    clock.advance(sessions::REFRESH_AFTER_SECONDS);
    server
        .get("/api/v1/auth/session")
        .header("cookie", cookie(&secret))
        .send()
        .await
        .assert_status(StatusCode::OK);
    clock.advance(1);
    let expired = server
        .get("/api/v1/auth/session")
        .header("cookie", cookie(&secret))
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "session-expired")
        .json_value();
    assert_eq!(expired.get("provider"), Some(&json!("mattrax")));
    assert_eq!(expired.get("tenant"), None);
}

#[tokio::test]
async fn each_tenant_enforces_its_own_provider_session_age() {
    let clock = TestClock::start();
    let server = TestServer::builder().clock(clock.clone()).build().await;
    let tenant = server.tenant().await;
    let alice = unique_email("alice");
    let config = entra_config(&tenant.id, &tenant.owner, &alice, Some("4m"));
    server.activate_config(&tenant.id, &config).await;
    let origin = Origin::Tenant(tenant.id.clone(), "entra".to_owned());
    let entra = cookie_session_through(
        &server,
        &entra_identity(&config),
        &origin,
        alice.as_str(),
        alice.as_str(),
    )
    .await;
    let devices = format!("/api/v1/tenants/{}/devices", tenant.id);

    clock.advance(240);
    server
        .get(devices.clone())
        .header("cookie", cookie(&entra))
        .send()
        .await
        .assert_status(StatusCode::OK);
    clock.advance(1);
    let expired = server
        .get(devices)
        .header("cookie", cookie(&entra))
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "session-expired")
        .json_value();
    assert_eq!(expired.get("provider"), Some(&json!("entra")));
    assert_eq!(expired.get("tenant"), Some(&json!(tenant.id.as_str())));

    let owner = cookie_session_through(
        &server,
        &server.mattrax_identity(),
        &Origin::Mattrax,
        tenant.owner.as_str(),
        tenant.owner.as_str(),
    )
    .await;
    server
        .get("/api/v1/auth/session")
        .header("cookie", cookie(&owner))
        .send()
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn a_tenant_names_its_own_matching_provider_when_its_session_age_runs_out() {
    let clock = TestClock::start();
    let server = TestServer::builder().clock(clock.clone()).build().await;
    let home = server.tenant().await;
    let other = server.tenant().await;
    let alice = unique_email("alice");
    let home_config = entra_config(&home.id, &home.owner, &alice, None);
    server.activate_config(&home.id, &home_config).await;
    let other_config = entra_config(&other.id, &other.owner, &alice, Some("4m"));
    server.activate_config(&other.id, &other_config).await;
    let entra = cookie_session_through(
        &server,
        &entra_identity(&home_config),
        &Origin::Tenant(home.id.clone(), "entra".to_owned()),
        alice.as_str(),
        alice.as_str(),
    )
    .await;

    clock.advance(241);
    server
        .get(format!("/api/v1/tenants/{}/devices", home.id))
        .header("cookie", cookie(&entra))
        .send()
        .await
        .assert_status(StatusCode::OK);
    let expired = server
        .get(format!("/api/v1/tenants/{}/devices", other.id))
        .header("cookie", cookie(&entra))
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "session-expired")
        .json_value();
    assert_eq!(expired.get("tenant"), Some(&json!(other.id.as_str())));
    assert_eq!(expired.get("provider"), Some(&json!("entra")));
}

#[tokio::test]
async fn removing_a_provider_ends_the_sessions_through_it() {
    let server = TestServer::builder().build().await;
    let tenant = server.tenant().await;
    let alice = unique_email("alice");
    let config = entra_config(&tenant.id, &tenant.owner, &alice, None);
    server.activate_config(&tenant.id, &config).await;
    let origin = Origin::Tenant(tenant.id.clone(), "entra".to_owned());
    let entra = cookie_session_through(
        &server,
        &entra_identity(&config),
        &origin,
        alice.as_str(),
        alice.as_str(),
    )
    .await;
    let devices = format!("/api/v1/tenants/{}/devices", tenant.id);
    server
        .get(devices.clone())
        .header("cookie", cookie(&entra))
        .send()
        .await
        .assert_status(StatusCode::OK);

    let without_entra: ResolvedConfig = serde_json::from_value(json!({
        "tenant": {
            "id": tenant.id.as_str(),
            "name": "Acme",
            "access": [{ "provider": "mattrax", "email": tenant.owner.as_str(), "role": "administrator" }],
        },
    }))
    .expect("configuration");
    server.activate_config(&tenant.id, &without_entra).await;

    let expired = server
        .get(devices)
        .header("cookie", cookie(&entra))
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "session-expired")
        .json_value();
    assert_eq!(expired.get("tenant"), Some(&json!(tenant.id.as_str())));
    assert_eq!(expired.get("provider"), None);
}

async fn session_is_stored(server: &TestServer, secret: &str) -> bool {
    server
        .state
        .store
        .depot
        .ephemeral_get(
            "session",
            &sessions::session_key(secret),
            server.state.now(),
        )
        .await
        .expect("read session")
        .is_some()
}

#[tokio::test]
async fn revoking_ends_a_session_at_once_and_a_purge_pass_keeps_live_ones() {
    let clock = TestClock::start();
    let server = TestServer::builder().clock(clock.clone()).build().await;
    let alice = unique_email("alice");
    let through = server.mattrax_identity();
    let revoked = cookie_session_through(
        &server,
        &through,
        &Origin::Mattrax,
        alice.as_str(),
        alice.as_str(),
    )
    .await;
    let live = cookie_session_through(
        &server,
        &through,
        &Origin::Mattrax,
        alice.as_str(),
        alice.as_str(),
    )
    .await;
    server
        .delete("/api/v1/auth/session")
        .header("origin", PUBLIC_URL)
        .header("cookie", cookie(&revoked))
        .send()
        .await
        .assert_status(StatusCode::NO_CONTENT);
    assert!(!session_is_stored(&server, &revoked).await);

    mttx_api_backend::jobs::purge::run_once(&server.state, &server.authority().background()).await;

    assert!(session_is_stored(&server, &live).await);
    server
        .get("/api/v1/auth/session")
        .header("cookie", cookie(&live))
        .send()
        .await
        .assert_status(StatusCode::OK);
}
