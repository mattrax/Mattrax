#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use http::StatusCode;
use mttx_domain::{Clock, Timestamp};
use mttx_testkit::{
    Credential, DpopKey, OidcIssuer, PUBLIC_URL, TestResponse, TestResponseExt, TestServer,
    unique_email,
};
use serde_json::{Value, json};

const SIGNIN_COOKIE: &str = "__Host-mattrax_signin";
const APPROVAL_COOKIE: &str = "__Host-mattrax_approval";
const TOKEN_PATH: &str = "/oauth/token";
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const EXCHANGE_GRANT: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
const ID_TOKEN_TYPE: &str = "urn:ietf:params:oauth:token-type:id_token";
const CODE_ALPHABET: &str = "BCDFGHJKLMNPQRSTVWXZ";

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

fn builder(fake: &OidcIssuer) -> mttx_testkit::TestServerBuilder {
    TestServer::builder().services_url(fake.issuer())
}

fn location_param(response: &TestResponse, key: &str) -> String {
    let location = response.header("location").expect("redirect location");
    url::Url::parse(location)
        .expect("redirect URL")
        .query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
        .unwrap_or_else(|| panic!("{key} missing from {location}"))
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

fn approval_id(device_code: &str) -> &str {
    device_code.split_once('.').expect("device code").0
}

async fn poll(server: &TestServer, device_code: &str, key: &DpopKey) -> TestResponse {
    let url = format!("{PUBLIC_URL}{TOKEN_PATH}");
    server
        .post(TOKEN_PATH)
        .header("dpop", key.proof("POST", &url, None))
        .form(&[("grant_type", DEVICE_GRANT), ("device_code", device_code)])
        .send()
        .await
}

async fn exchange(server: &TestServer, id_token: &str, key: &DpopKey) -> TestResponse {
    let url = format!("{PUBLIC_URL}{TOKEN_PATH}");
    server
        .post(TOKEN_PATH)
        .header("dpop", key.proof("POST", &url, None))
        .form(&[
            ("grant_type", EXCHANGE_GRANT),
            ("subject_token_type", ID_TOKEN_TYPE),
            ("subject_token", id_token),
        ])
        .send()
        .await
}

async fn sign_in(
    server: &TestServer,
    fake: &OidcIssuer,
    approval: &str,
    email: &str,
    verified: bool,
) -> TestResponse {
    let start = server
        .post("/auth/sso/start")
        .header("origin", PUBLIC_URL)
        .json(json!({ "provider": "mattrax", "return_to": "/", "approval": approval }))
        .send()
        .await
        .assert_status(StatusCode::SEE_OTHER);
    let binding = start.cookie(SIGNIN_COOKIE).expect("binding cookie");
    let nonce = location_param(&start, "nonce");
    let state = location_param(&start, "state");
    fake.set_claims(json!({ "aud": PUBLIC_URL, "sub": email, "name": "Person" }));
    fake.set_identity(Some(&nonce), email, verified);
    server
        .get(format!("/auth/sso/callback?code=code-1&state={state}"))
        .header("cookie", format!("{SIGNIN_COOKIE}={binding}"))
        .send()
        .await
}

async fn decide(
    server: &TestServer,
    approval: &str,
    cookie: Option<&str>,
    origin: bool,
    decision: &str,
    code: &str,
) -> TestResponse {
    let mut request = server
        .post(format!("/auth/approvals/{approval}"))
        .json(json!({ "decision": decision, "user_code": code }));
    if let Some(cookie) = cookie {
        request = request.header("cookie", format!("{APPROVAL_COOKIE}={cookie}"));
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
        json!(format!("{PUBLIC_URL}/approvals/{id}"))
    );
    assert_eq!(body["expires_in"], json!(600));
    assert_eq!(body["interval"], json!(5));
}

#[tokio::test]
async fn polling_stays_pending_until_approved_and_refuses_unproven_or_wrong_requests() {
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

    let wrong_secret = format!("{}.wrong", approval_id(&device_code));
    assert_eq!(
        oauth_error(&poll(&server, &wrong_secret, &key).await),
        "invalid_grant"
    );

    let url = format!("{PUBLIC_URL}{TOKEN_PATH}");
    let wrong_grant = server
        .post(TOKEN_PATH)
        .header("dpop", key.proof("POST", &url, None))
        .form(&[
            ("grant_type", "authorization_code"),
            ("device_code", device_code.as_str()),
        ])
        .send()
        .await;
    assert_eq!(oauth_error(&wrong_grant), "invalid_grant");
}

#[tokio::test]
async fn the_approval_page_shows_the_identity_only_to_the_browser_that_signed_in() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let body = start_device(&server, None).await;
    let id = approval_id(body["device_code"].as_str().unwrap()).to_owned();
    let page = format!("/auth/approvals/{id}");

    let before = server
        .get(page.clone())
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(before["kind"], json!("cli"));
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
    let cookie = callback.cookie(APPROVAL_COOKIE).expect("approval cookie");

    let signed = server
        .get(page.clone())
        .header("cookie", format!("{APPROVAL_COOKIE}={cookie}"))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(signed["signed_in"]["email"], json!(owner.as_str()));

    let stranger = server
        .get(page)
        .header("cookie", format!("{APPROVAL_COOKIE}=not-this-browser"))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert!(stranger["signed_in"].is_null());
}

#[tokio::test]
async fn approving_needs_the_signed_in_browser_its_origin_and_the_typed_code() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let body = start_device(&server, None).await;
    let user_code = body["user_code"].as_str().unwrap().to_owned();
    let device_code = body["device_code"].as_str().unwrap().to_owned();
    let id = approval_id(&device_code).to_owned();
    let owner = unique_email("owner");
    let callback = sign_in(&server, &fake, &id, owner.as_str(), true).await;
    let cookie = callback.cookie(APPROVAL_COOKIE).expect("approval cookie");

    decide(&server, &id, None, true, "approve", &user_code)
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "approval-binding");
    decide(
        &server,
        &id,
        Some("not-this-browser"),
        true,
        "approve",
        &user_code,
    )
    .await
    .assert_error(StatusCode::UNAUTHORIZED, "approval-binding");
    decide(&server, &id, Some(&cookie), false, "approve", &user_code)
        .await
        .assert_error(StatusCode::FORBIDDEN, "origin-mismatch");

    let wrong = decide(&server, &id, Some(&cookie), true, "approve", "BBBB-BBBB").await;
    assert_eq!(wrong.status, StatusCode::OK, "{}", wrong.text());
    assert_eq!(wrong.json_value(), json!("denied"));

    let key = DpopKey::generate();
    let polled = poll(&server, &device_code, &key).await;
    assert_eq!(polled.status, StatusCode::BAD_REQUEST);
    assert!(polled.json_value().get("access_token").is_none());

    server
        .get(format!("/auth/approvals/{id}"))
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "approval-not-found");
}

#[tokio::test]
async fn a_typed_code_approves_and_the_terminal_gets_one_dpop_session() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let body = start_device(&server, None).await;
    let user_code = body["user_code"].as_str().unwrap().to_owned();
    let device_code = body["device_code"].as_str().unwrap().to_owned();
    let id = approval_id(&device_code).to_owned();
    let owner = unique_email("owner");
    let callback = sign_in(&server, &fake, &id, owner.as_str(), true).await;
    let cookie = callback.cookie(APPROVAL_COOKIE).expect("approval cookie");

    let approved = decide(&server, &id, Some(&cookie), true, "approve", &user_code).await;
    assert_eq!(approved.status, StatusCode::OK, "{}", approved.text());
    assert_eq!(approved.json_value(), json!("approved"));

    let key = DpopKey::generate();
    let token = poll(&server, &device_code, &key)
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(token["token_type"], json!("DPoP"));
    let credential = Credential {
        secret: token["access_token"].as_str().unwrap().to_owned(),
        key,
    };

    let session = server
        .get_as("/auth/session", &credential)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(session["email"], json!(owner.as_str()));
    assert_eq!(session["provider"], json!(server.mattrax_identity()));

    let reused = poll(&server, &device_code, &credential.key).await;
    assert_eq!(reused.status, StatusCode::BAD_REQUEST);
    assert!(reused.json_value().get("access_token").is_none());
}

#[tokio::test]
async fn a_tenant_approval_needs_a_grant_for_the_identity_that_signs_in() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let tenant = server.tenant_named("Acme").await;
    let body = start_device(&server, Some(tenant.id.to_string().as_str())).await;
    let id = approval_id(body["device_code"].as_str().unwrap()).to_owned();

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
async fn approval_and_sign_in_cookies_are_locked_down() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let body = start_device(&server, None).await;
    let id = approval_id(body["device_code"].as_str().unwrap()).to_owned();

    let start = server
        .post("/auth/sso/start")
        .header("origin", PUBLIC_URL)
        .json(json!({ "provider": "mattrax", "return_to": "/", "approval": id }))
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
    let nonce = location_param(&start, "nonce");
    let state = location_param(&start, "state");
    fake.set_claims(json!({ "aud": PUBLIC_URL, "sub": owner.as_str() }));
    fake.set_identity(Some(&nonce), owner.as_str(), true);
    let callback = server
        .get(format!("/auth/sso/callback?code=code-1&state={state}"))
        .header("cookie", binding.split(';').next().unwrap())
        .send()
        .await
        .assert_status(StatusCode::SEE_OTHER);
    let approval = callback
        .headers
        .get_all("set-cookie")
        .iter()
        .map(|value| value.to_str().unwrap().to_owned())
        .find(|value| value.starts_with(APPROVAL_COOKIE))
        .expect("approval cookie");
    for attribute in ["HttpOnly", "Secure", "SameSite=Lax", "Path=/"] {
        assert!(approval.contains(attribute), "{approval}");
    }
    assert_eq!(
        callback.header("location"),
        Some(format!("{PUBLIC_URL}/approvals/{id}").as_str())
    );
}

#[tokio::test]
async fn approvals_expire_ten_minutes_after_they_start() {
    let clock = TestClock::start();
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).clock(clock.clone()).build().await;
    let body = start_device(&server, None).await;
    let user_code = body["user_code"].as_str().unwrap().to_owned();
    let id = approval_id(body["device_code"].as_str().unwrap()).to_owned();
    let owner = unique_email("owner");
    let callback = sign_in(&server, &fake, &id, owner.as_str(), true).await;
    let cookie = callback.cookie(APPROVAL_COOKIE).expect("approval cookie");

    clock.advance(601);
    server
        .get(format!("/auth/approvals/{id}"))
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "approval-not-found");
    decide(&server, &id, Some(&cookie), true, "approve", &user_code)
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "approval-not-found");
}

#[tokio::test]
async fn a_mattrax_id_token_exchanges_for_a_dpop_session_that_ends_at_its_recheck() {
    let clock = TestClock::start();
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).clock(clock.clone()).build().await;
    let tenant = server.tenant().await;
    let key = DpopKey::generate();
    let id_token = fake.id_token(PUBLIC_URL, tenant.owner.as_str(), tenant.owner.as_str());

    let token = exchange(&server, &id_token, &key)
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(token["token_type"], json!("DPoP"));
    let credential = Credential {
        secret: token["access_token"].as_str().unwrap().to_owned(),
        key,
    };
    let session = server
        .get_as("/auth/session", &credential)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(session["provider"], json!(server.mattrax_identity()));
    assert_eq!(session["email"], json!(tenant.owner.as_str()));
    server
        .get_as(format!("/api/v1/tenants/{}", tenant.id), &credential)
        .send()
        .await
        .assert_status(StatusCode::OK);

    clock.advance(301);
    let url = format!("{PUBLIC_URL}/auth/session");
    let expired = server
        .get("/auth/session")
        .header("authorization", format!("DPoP {}", credential.secret))
        .header(
            "dpop",
            credential.key.proof_at(
                "GET",
                &url,
                Some(&credential.secret),
                clock.now().unix_timestamp(),
                "after-recheck",
            ),
        )
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "session-expired")
        .json_value();
    assert_eq!(expired["provider"], json!("mattrax"));
}

#[tokio::test]
async fn only_a_mattrax_id_token_for_this_server_exchanges() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let other = OidcIssuer::start().await;
    let tenant_id = mttx_testkit::new_id::<mttx_domain::TenantId>();
    let now = mttx_testkit::now().unix_timestamp();
    let refused = [
        fake.id_token("https://another.example.test", "user-1", "user@example.test"),
        other.id_token(PUBLIC_URL, "user-1", "user@example.test"),
        fake.services_grant(
            PUBLIC_URL,
            "sha256:00",
            &tenant_id,
            "user-1",
            "user@example.test",
        ),
        fake.authorize_token(PUBLIC_URL, "user-1", "user@example.test"),
        fake.sign_es256(
            "JWT",
            &json!({ "iss": fake.issuer(), "aud": PUBLIC_URL, "sub": "user-1", "iat": now - 600, "exp": now - 1 }),
        ),
        "not-a-jwt".to_owned(),
    ];
    for id_token in refused {
        let response = exchange(&server, &id_token, &DpopKey::generate()).await;
        assert_eq!(
            response.status,
            StatusCode::BAD_REQUEST,
            "{}",
            response.text()
        );
        assert_eq!(oauth_error(&response), "invalid_grant");
    }

    let id_token = fake.id_token(PUBLIC_URL, "user-1", "user@example.test");
    let unproven = server
        .post(TOKEN_PATH)
        .form(&[
            ("grant_type", EXCHANGE_GRANT),
            ("subject_token_type", ID_TOKEN_TYPE),
            ("subject_token", id_token.as_str()),
        ])
        .send()
        .await;
    assert_eq!(oauth_error(&unproven), "invalid_grant");
}

#[tokio::test]
async fn token_exchange_is_refused_with_cloud_services_off() {
    let fake = OidcIssuer::start().await;
    let server = TestServer::builder().services_off().build().await;
    let id_token = fake.id_token(PUBLIC_URL, "user-1", "user@example.test");
    let response = exchange(&server, &id_token, &DpopKey::generate()).await;
    assert_eq!(response.status, StatusCode::BAD_REQUEST);
    assert_eq!(oauth_error(&response), "invalid_grant");
}
