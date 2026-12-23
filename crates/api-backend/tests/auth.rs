#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use http::StatusCode;
use mttx_api_backend::sessions;
use mttx_config_schema::ResolvedConfig;
use mttx_domain::{Clock, Email, TenantId, Timestamp};
use mttx_testkit::{DpopKey, PUBLIC_URL, TestResponseExt, TestServer, unique_email};
use serde_json::json;

struct TestClock(Mutex<i64>);

impl TestClock {
    fn start() -> Arc<Self> {
        Arc::new(Self(Mutex::new(mttx_testkit::now().unix_timestamp())))
    }

    fn advance(&self, seconds: i64) {
        *self.0.lock().unwrap() += seconds;
    }
}

impl Clock for TestClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_unix_timestamp(*self.0.lock().unwrap()).unwrap()
    }
}

async fn cookie_session_through(
    server: &TestServer,
    provider: &str,
    origin: &str,
    subject: &str,
    email: &str,
) -> String {
    let claims = json!({ "sub": subject, "email": email, "email_verified": true });
    let identity = sessions::identity_from_claims(
        provider,
        subject,
        &claims,
        provider == server.state.server_provider.identity,
    );
    sessions::create(&server.state, &identity, origin, None, None)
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
                { "provider": "server", "email": owner.as_str(), "role": "administrator" },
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
async fn session_reports_its_identity_and_whether_it_may_create_tenants() {
    let server = TestServer::builder()
        .login_claim("email_domain=example.test")
        .build()
        .await;
    let alice = unique_email("alice");
    let outsider = Email::parse("outsider@elsewhere.test").expect("email");

    let session = server.session_for(&alice).await;
    let body = server
        .get_as("/auth/session", &session)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(
        body["provider"],
        json!(server.state.server_provider.identity)
    );
    assert_eq!(body["subject"], json!(alice.as_str()));
    assert_eq!(body["email"], json!(alice.as_str()));
    assert_eq!(body["via_server"], json!(true));
    assert_eq!(body["server_provider"], json!("mattrax-sso"));
    assert_eq!(body["can_create_tenants"], json!(true));

    let stale = server.session_for(&outsider).await;
    let body = server
        .get_as("/auth/session", &stale)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(body["can_create_tenants"], json!(false));
    server
        .post_as("/api/v1/tenants", &stale)
        .json(json!({ "name": "Nope", "owner_email": null }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "tenant-creation-denied");
}

#[tokio::test]
async fn dpop_sessions_need_a_proof_for_this_request_made_with_their_key() {
    let server = TestServer::builder().build().await;
    let alice = unique_email("alice");
    let session = server.session_for(&alice).await;
    let url = format!("{PUBLIC_URL}/auth/session");
    let authorization = format!("DPoP {}", session.secret);

    server
        .get_as("/auth/session", &session)
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .get("/auth/session")
        .header("authorization", &authorization)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "unauthorized");
    server
        .get("/auth/session")
        .header("authorization", &authorization)
        .header(
            "dpop",
            session.key.proof(
                "GET",
                &format!("{PUBLIC_URL}/api/v1/tenants"),
                Some(&session.secret),
            ),
        )
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "unauthorized");
    server
        .get("/auth/session")
        .header("authorization", &authorization)
        .header(
            "dpop",
            DpopKey::generate().proof("GET", &url, Some(&session.secret)),
        )
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "unauthorized");
    server
        .get("/auth/session")
        .header("authorization", &authorization)
        .header(
            "dpop",
            session.key.proof("POST", &url, Some(&session.secret)),
        )
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "unauthorized");

    let browser_secret = cookie_session_through(
        &server,
        &server.state.server_provider.identity,
        "server",
        alice.as_str(),
        alice.as_str(),
    )
    .await;
    server
        .get("/auth/session")
        .header("authorization", format!("DPoP {browser_secret}"))
        .header(
            "dpop",
            session.key.proof("GET", &url, Some(&browser_secret)),
        )
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "unauthorized");

    server
        .get("/auth/session")
        .header("authorization", format!("dpop {}", session.secret))
        .header(
            "dpop",
            session.key.proof("GET", &url, Some(&session.secret)),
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
        .delete_as("/auth/session", &owner.token)
        .send()
        .await
        .assert_status(StatusCode::NO_CONTENT);
    server
        .get_as("/auth/session", &owner.token)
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
async fn a_server_session_lasts_exactly_the_server_max_session_age() {
    let clock = TestClock::start();
    let server = TestServer::builder()
        .max_session_age("1h")
        .clock(clock.clone())
        .build()
        .await;
    let alice = unique_email("alice");
    let secret = cookie_session_through(
        &server,
        &server.state.server_provider.identity,
        "server",
        alice.as_str(),
        alice.as_str(),
    )
    .await;

    clock.advance(3600);
    server
        .get("/auth/session")
        .header("cookie", cookie(&secret))
        .send()
        .await
        .assert_status(StatusCode::OK);
    clock.advance(1);
    let expired = server
        .get("/auth/session")
        .header("cookie", cookie(&secret))
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "session-expired")
        .json_value();
    assert_eq!(expired.get("provider"), Some(&json!("server")));
    assert_eq!(expired.get("tenant"), None);
}

#[tokio::test]
async fn each_tenant_enforces_its_own_provider_session_age() {
    let clock = TestClock::start();
    let server = TestServer::builder().clock(clock.clone()).build().await;
    let tenant = server.tenant().await;
    let alice = unique_email("alice");
    let config = entra_config(&tenant.id, &tenant.owner, &alice, Some("1h"));
    server.activate_config(&tenant.id, &config).await;
    let origin = format!("{}/entra", tenant.id);
    let entra = cookie_session_through(
        &server,
        &entra_identity(&config),
        &origin,
        alice.as_str(),
        alice.as_str(),
    )
    .await;
    let devices = format!("/api/v1/tenants/{}/devices", tenant.id);

    clock.advance(3600);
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
    assert_eq!(expired.get("provider"), Some(&json!(origin)));
    assert_eq!(expired.get("tenant"), Some(&json!(tenant.id.as_str())));

    let owner = cookie_session_through(
        &server,
        &server.state.server_provider.identity,
        "server",
        tenant.owner.as_str(),
        tenant.owner.as_str(),
    )
    .await;
    server
        .get("/auth/session")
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
    let other_config = entra_config(&other.id, &other.owner, &alice, Some("1h"));
    server.activate_config(&other.id, &other_config).await;
    let entra = cookie_session_through(
        &server,
        &entra_identity(&home_config),
        &format!("{}/entra", home.id),
        alice.as_str(),
        alice.as_str(),
    )
    .await;

    clock.advance(3601);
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
    assert_eq!(
        expired.get("provider"),
        Some(&json!(format!("{}/entra", other.id)))
    );
}

#[tokio::test]
async fn removing_a_provider_ends_the_sessions_through_it() {
    let server = TestServer::builder().build().await;
    let tenant = server.tenant().await;
    let alice = unique_email("alice");
    let config = entra_config(&tenant.id, &tenant.owner, &alice, None);
    server.activate_config(&tenant.id, &config).await;
    let origin = format!("{}/entra", tenant.id);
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
            "access": [{ "provider": "server", "email": tenant.owner.as_str(), "role": "administrator" }],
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
