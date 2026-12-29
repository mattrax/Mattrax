#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]

use http::StatusCode;
use mttx_domain::Clock;
use mttx_domain::audit::{AuditActor, AuditData, AuditFilter, AuditKind, Outcome};
use mttx_testkit::TestClock;
use mttx_testkit::{
    Credential, DpopKey, OidcIssuer, PUBLIC_URL, TestResponse, TestResponseExt, TestServer,
    unique_email,
};
use serde_json::{Value, json};

const SIGNIN_COOKIE: &str = "__Host-mattrax_signin";
const HANDOFF_COOKIE: &str = "__Host-mattrax_handoff";
const TOKEN_PATH: &str = "/oauth/token";
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const CODE_ALPHABET: &str = "BCDFGHJKLMNPQRSTVWXZ";

fn builder(fake: &OidcIssuer) -> mttx_testkit::TestServerBuilder {
    TestServer::builder().services_url(fake.issuer())
}

fn oauth_error(response: &TestResponse) -> String {
    response.json_value()["error"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

async fn start_device(server: &TestServer, tenant: Option<&str>) -> Value {
    server
        .post("/oauth/device_authorization")
        .json(json!({ "tenant": tenant }))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value()
}

fn handoff_id(device_code: &str) -> &str {
    device_code.split_once('.').expect("device code").0
}

async fn poll(server: &TestServer, device_code: &str, key: &DpopKey) -> TestResponse {
    let url = format!("{PUBLIC_URL}{TOKEN_PATH}");
    server
        .post(TOKEN_PATH)
        .header("dpop", key.proof("POST", &url, None, server.state.now()))
        .form(&[("grant_type", DEVICE_GRANT), ("device_code", device_code)])
        .send()
        .await
}

async fn sign_in(
    server: &TestServer,
    fake: &OidcIssuer,
    handoff: &str,
    email: &str,
    verified: bool,
) -> TestResponse {
    let start = server
        .post("/internal/auth/sso/start")
        .header("origin", PUBLIC_URL)
        .json(json!({ "provider": "mattrax", "return_to": "/", "handoff": handoff }))
        .send()
        .await
        .assert_status(StatusCode::SEE_OTHER);
    let binding = start.cookie(SIGNIN_COOKIE).expect("binding cookie");
    let nonce = start.location_param("nonce");
    let state = start.location_param("state");
    fake.set_claims(json!({ "aud": server.server_key_id().await, "sub": email, "name": "Person" }));
    fake.set_identity(Some(&nonce), email, verified);
    server
        .get(format!("/auth/sso/callback?code=code-1&state={state}"))
        .header("cookie", format!("{SIGNIN_COOKIE}={binding}"))
        .send()
        .await
}

async fn decide(
    server: &TestServer,
    handoff: &str,
    cookie: Option<&str>,
    origin: bool,
    decision: &str,
    code: &str,
) -> TestResponse {
    let mut request = server
        .post(format!("/internal/handoffs/{handoff}/{decision}"))
        .json(json!({ "user_code": code }));
    if let Some(cookie) = cookie {
        request = request.header("cookie", format!("{HANDOFF_COOKIE}={cookie}"));
    }
    if origin {
        request = request.header("origin", PUBLIC_URL);
    }
    request.send().await
}

#[tokio::test]
async fn device_authorization_returns_a_code_and_the_page_that_approves_it() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let body = start_device(&server, None).await;

    let device_code = body["device_code"].as_str().unwrap();
    let (id, secret) = device_code
        .split_once('.')
        .expect("device code has an id and a secret");
    assert!(!id.is_empty() && !secret.is_empty());
    let user_code = body["user_code"].as_str().unwrap();
    assert_eq!(user_code.len(), 9, "{user_code}");
    assert_eq!(user_code.as_bytes()[4], b'-');
    assert!(
        user_code
            .chars()
            .filter(|character| *character != '-')
            .all(|character| CODE_ALPHABET.contains(character))
    );
    assert_eq!(
        body["verification_uri_complete"],
        json!(format!("{PUBLIC_URL}/handoff/{id}"))
    );
    assert_eq!(body["expires_in"], json!(600));
    assert_eq!(body["interval"], json!(5));
}

#[tokio::test]
async fn polling_stays_pending_until_confirmed_and_refuses_unproven_or_wrong_requests() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let body = start_device(&server, None).await;
    let device_code = body["device_code"].as_str().unwrap().to_owned();
    let key = DpopKey::generate();

    let pending = poll(&server, &device_code, &key).await;
    assert_eq!(pending.status, StatusCode::BAD_REQUEST);
    assert_eq!(oauth_error(&pending), "authorization_pending");

    let unproven = server
        .post(TOKEN_PATH)
        .form(&[
            ("grant_type", DEVICE_GRANT),
            ("device_code", device_code.as_str()),
        ])
        .send()
        .await;
    assert_eq!(oauth_error(&unproven), "invalid_grant");

    let wrong_secret = format!("{}.wrong", handoff_id(&device_code));
    assert_eq!(
        oauth_error(&poll(&server, &wrong_secret, &key).await),
        "invalid_grant"
    );

    let url = format!("{PUBLIC_URL}{TOKEN_PATH}");
    let wrong_grant = server
        .post(TOKEN_PATH)
        .header("dpop", key.proof("POST", &url, None, server.state.now()))
        .form(&[
            ("grant_type", "authorization_code"),
            ("device_code", device_code.as_str()),
        ])
        .send()
        .await;
    assert_eq!(oauth_error(&wrong_grant), "invalid_grant");
}

#[tokio::test]
async fn the_handoff_page_shows_the_identity_only_to_the_browser_that_signed_in() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let body = start_device(&server, None).await;
    let id = handoff_id(body["device_code"].as_str().unwrap()).to_owned();
    let page = format!("/internal/handoffs/{id}");

    let before = server
        .get(page.clone())
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(before["subject"]["kind"], json!("cli"));
    assert!(before["tenant"].is_null());
    assert!(before["signed_in"].is_null());
    assert!(
        before["providers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|provider| provider["id"] == json!("mattrax"))
    );

    let owner = unique_email("owner");
    let callback = sign_in(&server, &fake, &id, owner.as_str(), true).await;
    let cookie = callback.cookie(HANDOFF_COOKIE).expect("handoff cookie");

    let signed = server
        .get(page.clone())
        .header("cookie", format!("{HANDOFF_COOKIE}={cookie}"))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(signed["signed_in"]["email"], json!(owner.as_str()));

    let stranger = server
        .get(page)
        .header("cookie", format!("{HANDOFF_COOKIE}=not-this-browser"))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert!(stranger["signed_in"].is_null());
}

#[tokio::test]
async fn confirming_needs_the_signed_in_browser_its_origin_and_the_typed_code() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let body = start_device(&server, None).await;
    let user_code = body["user_code"].as_str().unwrap().to_owned();
    let device_code = body["device_code"].as_str().unwrap().to_owned();
    let id = handoff_id(&device_code).to_owned();
    let owner = unique_email("owner");
    let callback = sign_in(&server, &fake, &id, owner.as_str(), true).await;
    let cookie = callback.cookie(HANDOFF_COOKIE).expect("handoff cookie");

    decide(&server, &id, None, true, "confirm", &user_code)
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "handoff-binding");
    decide(
        &server,
        &id,
        Some("not-this-browser"),
        true,
        "confirm",
        &user_code,
    )
    .await
    .assert_error(StatusCode::UNAUTHORIZED, "handoff-binding");
    decide(&server, &id, Some(&cookie), false, "confirm", &user_code)
        .await
        .assert_error(StatusCode::FORBIDDEN, "origin-mismatch");

    let wrong = decide(&server, &id, Some(&cookie), true, "confirm", "BBBB-BBBB").await;
    assert_eq!(wrong.status, StatusCode::OK, "{}", wrong.text());
    assert_eq!(wrong.json_value(), json!("denied"));

    let key = DpopKey::generate();
    let polled = poll(&server, &device_code, &key).await;
    assert_eq!(polled.status, StatusCode::BAD_REQUEST);
    assert_eq!(polled.json_value()["error"], "access_denied");
    assert!(polled.json_value().get("access_token").is_none());

    server
        .get(format!("/internal/handoffs/{id}"))
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "handoff-not-found");
}

#[tokio::test]
async fn a_typed_code_confirms_and_the_terminal_gets_one_dpop_session() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let body = start_device(&server, None).await;
    let user_code = body["user_code"].as_str().unwrap().to_owned();
    let device_code = body["device_code"].as_str().unwrap().to_owned();
    let id = handoff_id(&device_code).to_owned();
    let owner = unique_email("owner");
    let callback = sign_in(&server, &fake, &id, owner.as_str(), true).await;
    let cookie = callback.cookie(HANDOFF_COOKIE).expect("handoff cookie");

    let confirmed = decide(&server, &id, Some(&cookie), true, "confirm", &user_code).await;
    assert_eq!(confirmed.status, StatusCode::OK, "{}", confirmed.text());
    assert_eq!(confirmed.json_value(), json!("confirmed"));

    let key = DpopKey::generate();
    let token = poll(&server, &device_code, &key)
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(token["token_type"], json!("DPoP"));
    assert_eq!(token["actor"]["email"], json!(owner.as_str()));
    let credential = Credential {
        secret: token["access_token"].as_str().unwrap().to_owned(),
        key,
    };

    let session = server
        .get_as("/api/v1/auth/session", &credential)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(session["actor"]["email"], json!(owner.as_str()));
    assert_eq!(
        session["actor"]["provider"],
        json!(server.mattrax_identity())
    );

    let reused = poll(&server, &device_code, &credential.key).await;
    assert_eq!(reused.status, StatusCode::BAD_REQUEST);
    assert!(reused.json_value().get("access_token").is_none());
}

#[tokio::test]
async fn a_tenant_handoff_needs_a_grant_for_the_identity_that_signs_in() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let tenant = server.tenant_named("Acme").await;
    let body = start_device(&server, Some(tenant.id.to_string().as_str())).await;
    let id = handoff_id(body["device_code"].as_str().unwrap()).to_owned();

    let stranger = unique_email("stranger");
    sign_in(&server, &fake, &id, stranger.as_str(), true)
        .await
        .assert_error(StatusCode::FORBIDDEN, "not-granted");

    let owner = tenant.owner.clone();
    sign_in(&server, &fake, &id, owner.as_str(), true)
        .await
        .assert_status(StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn a_mattrax_identity_a_tenant_handoff_refuses_is_recorded_as_a_failed_sign_in() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let tenant = server.tenant_named("Acme").await;
    let body = start_device(&server, Some(tenant.id.to_string().as_str())).await;
    let id = handoff_id(body["device_code"].as_str().unwrap()).to_owned();

    let stranger = unique_email("stranger");
    sign_in(&server, &fake, &id, stranger.as_str(), true)
        .await
        .assert_error(StatusCode::FORBIDDEN, "not-granted");

    let failed = server
        .depot()
        .audit_list(&tenant.id, &AuditFilter::All, None, 500)
        .await
        .expect("audit list")
        .items
        .into_iter()
        .filter(|event| event.data.kind() == AuditKind::AuthSignInFailed)
        .collect::<Vec<_>>();
    assert_eq!(failed.len(), 1);
    assert!(matches!(failed[0].outcome, Outcome::Denied { .. }));
    assert!(matches!(
        &failed[0].actor,
        AuditActor::Identity { subject, .. } if subject == stranger.as_str()
    ));
    assert!(matches!(
        &failed[0].data,
        AuditData::AuthSignInFailed { provider, .. } if provider == "mattrax"
    ));
}

#[tokio::test]
async fn a_tenant_handoff_confirmation_is_recorded_in_the_tenant() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let tenant = server.tenant_named("Acme").await;
    let body = start_device(&server, Some(tenant.id.to_string().as_str())).await;
    let user_code = body["user_code"].as_str().unwrap().to_owned();
    let id = handoff_id(body["device_code"].as_str().unwrap()).to_owned();

    let callback = sign_in(&server, &fake, &id, tenant.owner.as_str(), true).await;
    let cookie = callback.cookie(HANDOFF_COOKIE).expect("handoff cookie");
    decide(&server, &id, Some(&cookie), true, "confirm", &user_code)
        .await
        .assert_status(StatusCode::OK);

    let confirmed: Vec<_> = server
        .depot()
        .audit_list(&tenant.id, &AuditFilter::All, None, 500)
        .await
        .expect("audit list")
        .items
        .into_iter()
        .filter(|event| matches!(event.data, AuditData::HandoffConfirmed { .. }))
        .collect();
    assert_eq!(confirmed.len(), 1);
    assert!(matches!(
        &confirmed[0].actor,
        AuditActor::Identity { subject, .. } if subject == tenant.owner.as_str()
    ));
}

#[tokio::test]
async fn handoff_and_sign_in_cookies_are_locked_down() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let body = start_device(&server, None).await;
    let id = handoff_id(body["device_code"].as_str().unwrap()).to_owned();

    let start = server
        .post("/internal/auth/sso/start")
        .header("origin", PUBLIC_URL)
        .json(json!({ "provider": "mattrax", "return_to": "/", "handoff": id }))
        .send()
        .await
        .assert_status(StatusCode::SEE_OTHER);
    let binding = start
        .headers
        .get_all("set-cookie")
        .iter()
        .map(|value| value.to_str().unwrap().to_owned())
        .find(|value| value.starts_with(SIGNIN_COOKIE))
        .expect("binding cookie");
    for attribute in ["HttpOnly", "Secure", "SameSite=None", "Path=/"] {
        assert!(binding.contains(attribute), "{binding}");
    }

    let owner = unique_email("owner");
    let nonce = start.location_param("nonce");
    let state = start.location_param("state");
    fake.set_claims(json!({ "aud": server.server_key_id().await, "sub": owner.as_str() }));
    fake.set_identity(Some(&nonce), owner.as_str(), true);
    let callback = server
        .get(format!("/auth/sso/callback?code=code-1&state={state}"))
        .header("cookie", binding.split(';').next().unwrap())
        .send()
        .await
        .assert_status(StatusCode::SEE_OTHER);
    let handoff = callback
        .headers
        .get_all("set-cookie")
        .iter()
        .map(|value| value.to_str().unwrap().to_owned())
        .find(|value| value.starts_with(HANDOFF_COOKIE))
        .expect("handoff cookie");
    for attribute in ["HttpOnly", "Secure", "SameSite=Lax", "Path=/"] {
        assert!(handoff.contains(attribute), "{handoff}");
    }
    assert_eq!(
        callback.header("location"),
        Some(format!("{PUBLIC_URL}/handoff/{id}").as_str())
    );
}

#[tokio::test]
async fn handoffs_expire_ten_minutes_after_they_start() {
    let clock = TestClock::start();
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).clock(clock.clone()).build().await;
    let body = start_device(&server, None).await;
    let user_code = body["user_code"].as_str().unwrap().to_owned();
    let id = handoff_id(body["device_code"].as_str().unwrap()).to_owned();
    let owner = unique_email("owner");
    let callback = sign_in(&server, &fake, &id, owner.as_str(), true).await;
    let cookie = callback.cookie(HANDOFF_COOKIE).expect("handoff cookie");

    clock.advance(601);
    server
        .get(format!("/internal/handoffs/{id}"))
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "handoff-not-found");
    decide(&server, &id, Some(&cookie), true, "confirm", &user_code)
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "handoff-not-found");
}

async fn session_with(server: &TestServer, token: String, key: DpopKey) -> TestResponse {
    let credential = Credential { secret: token, key };
    server
        .get_as("/api/v1/auth/session", &credential)
        .send()
        .await
}

#[tokio::test]
async fn a_bound_mattrax_id_token_signs_in_through_mattrax_until_it_expires() {
    let clock = TestClock::start();
    let fake = OidcIssuer::start_with_clock(clock.clone()).await;
    let server = builder(&fake).clock(clock.clone()).build().await;
    let tenant = server.tenant().await;
    let key = DpopKey::generate();
    let owner = tenant.owner.as_str();
    let credential = Credential {
        secret: fake.id_token(
            &server.server_key_id().await,
            owner,
            owner,
            &key.thumbprint(),
        ),
        key,
    };
    let session = server
        .get_as("/api/v1/auth/session", &credential)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(
        session["actor"]["provider"],
        json!(server.mattrax_identity())
    );
    assert_eq!(session["actor"]["email"], json!(owner));
    server
        .get_as(format!("/api/v1/tenants/{}", tenant.id), &credential)
        .send()
        .await
        .assert_status(StatusCode::OK);
    let listed = server
        .get_as("/api/v1/tenants", &credential)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(listed["items"][0]["id"], json!(tenant.id));

    clock.advance(301);
    let url = format!("{PUBLIC_URL}/api/v1/auth/session");
    let expired = server
        .get("/api/v1/auth/session")
        .header("authorization", format!("DPoP {}", credential.secret))
        .header(
            "dpop",
            credential.key.proof_at(
                "GET",
                &url,
                Some(&credential.secret),
                clock.now().unix_timestamp(),
                "after-expiry",
            ),
        )
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "session-expired")
        .json_value();
    assert_eq!(expired["provider"], json!("mattrax"));
}

#[tokio::test]
async fn only_a_mattrax_id_token_for_this_server_and_key_signs_in() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let other = OidcIssuer::start().await;
    let key = DpopKey::generate();
    let jkt = key.thumbprint();
    let tenant_id = mttx_testkit::new_id::<mttx_domain::TenantId>();
    let now = mttx_testkit::now().unix_timestamp();
    let key_id = server.server_key_id().await;
    let refused = [
        fake.id_token("sha256:00", "user-1", "user@example.test", &jkt),
        fake.id_token(PUBLIC_URL, "user-1", "user@example.test", &jkt),
        other.id_token(&key_id, "user-1", "user@example.test", &jkt),
        fake.id_token(
            &key_id,
            "user-1",
            "user@example.test",
            &DpopKey::generate().thumbprint(),
        ),
        fake.services_grant(
            "sha256:00",
            &tenant_id,
            "user-1",
            "user@example.test",
        ),
        fake.sign_es256(
            "JWT",
            &json!({ "iss": fake.issuer(), "aud": key_id, "sub": "user-1", "iat": now, "exp": now + 300 }),
        ),
        fake.sign_es256(
            "JWT",
            &json!({ "iss": fake.issuer(), "aud": key_id, "sub": "user-1", "cnf": { "jkt": jkt }, "iat": now - 600, "exp": now - 1 }),
        ),
    ];
    for token in refused {
        let response = session_with(&server, token, key.clone()).await;
        assert_eq!(
            response.status,
            StatusCode::UNAUTHORIZED,
            "{}",
            response.text()
        );
    }

    let off = TestServer::builder().services_off().build().await;
    let response = session_with(
        &off,
        fake.id_token(&key_id, "user-1", "user@example.test", &jkt),
        key,
    )
    .await;
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
}
