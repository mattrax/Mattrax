#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex};

use http::StatusCode;
use mttx_config_schema::ResolvedConfig;
use mttx_domain::{Clock, Email, Timestamp};
use mttx_testkit::{
    OidcIssuer, PUBLIC_URL, TestResponse, TestResponseExt, TestServer, TestServerBuilder,
    unique_email,
};
use serde_json::json;

const SIGNIN_COOKIE: &str = "__Host-mattrax_signin";
const SESSION_COOKIE: &str = "__Host-mattrax_session";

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

fn builder(fake: &OidcIssuer) -> TestServerBuilder {
    TestServer::builder().services_url(fake.issuer())
}

fn query(url: &str, key: &str) -> String {
    url::Url::parse(url)
        .expect("URL")
        .query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
        .unwrap_or_else(|| panic!("{key} missing from {url}"))
}

fn location_param(response: &TestResponse, key: &str) -> String {
    query(response.header("location").expect("redirect location"), key)
}

fn set_cookie(response: &TestResponse, name: &str) -> Option<String> {
    response
        .headers
        .get_all("set-cookie")
        .iter()
        .map(|value| value.to_str().unwrap().to_owned())
        .find(|value| value.starts_with(&format!("{name}=")))
}

fn cookie_value(set_cookie: &str) -> String {
    set_cookie
        .split(';')
        .next()
        .unwrap()
        .split_once('=')
        .unwrap()
        .1
        .to_owned()
}

async fn start(server: &TestServer) -> TestResponse {
    server
        .post("/auth/sso/start")
        .header("origin", PUBLIC_URL)
        .json(json!({ "provider": "mattrax", "return_to": "/" }))
        .send()
        .await
        .assert_status(StatusCode::SEE_OTHER)
}

async fn finish(
    server: &TestServer,
    fake: &OidcIssuer,
    started: &TestResponse,
    email: &str,
    verified: bool,
) -> TestResponse {
    let binding = cookie_value(&set_cookie(started, SIGNIN_COOKIE).expect("binding cookie"));
    let nonce = location_param(started, "nonce");
    let state = location_param(started, "state");
    fake.set_claims(json!({ "aud": server.server_key_id().await, "sub": email, "name": "Person" }));
    fake.set_identity(Some(&nonce), email, verified);
    server
        .get(format!("/auth/sso/callback?code=code-1&state={state}"))
        .header("cookie", format!("{SIGNIN_COOKIE}={binding}"))
        .send()
        .await
}

async fn sign_in(server: &TestServer, fake: &OidcIssuer, email: &str) -> String {
    let started = start(server).await;
    let finished = finish(server, fake, &started, email, true)
        .await
        .assert_status(StatusCode::SEE_OTHER);
    cookie_value(&set_cookie(&finished, SESSION_COOKIE).expect("session cookie"))
}

fn session_request<'a>(server: &'a TestServer, secret: &'a str) -> mttx_testkit::TestRequest<'a> {
    server
        .get("/auth/session")
        .header("cookie", format!("{SESSION_COOKIE}={secret}"))
}

#[tokio::test]
async fn the_sign_in_page_form_post_signs_a_browser_in() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let started = server
        .post("/auth/sso/start")
        .header("origin", PUBLIC_URL)
        .form(&[("provider", "mattrax"), ("return_to", "/")])
        .send()
        .await
        .assert_status(StatusCode::SEE_OTHER);
    let location = started.header("location").unwrap();
    assert!(
        location.starts_with(&format!("{}/authorize?", fake.issuer())),
        "{location}"
    );
    let email = unique_email("form");
    let finished = finish(&server, &fake, &started, email.as_str(), true)
        .await
        .assert_status(StatusCode::SEE_OTHER);
    let client = format!(
        "{}:{}",
        server.server_key_id().await.replace(':', "%3A"),
        mttx_testkit::CLIENT_SECRET
    );
    assert_eq!(
        fake.token_authorizations(),
        [Some(format!(
            "Basic {}",
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, client)
        ))]
    );
    let secret = cookie_value(&set_cookie(&finished, SESSION_COOKIE).expect("session cookie"));
    session_request(&server, &secret)
        .send()
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn a_mattrax_sign_in_starts_at_cloud_services_with_pkce_state_and_nonce() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let started = start(&server).await;
    let location = started.header("location").unwrap();
    assert!(
        location.starts_with(&format!("{}/authorize?", fake.issuer())),
        "{location}"
    );
    assert_eq!(query(location, "client_id"), server.server_key_id().await);
    assert_eq!(query(location, "response_type"), "code");
    assert_eq!(
        query(location, "redirect_uri"),
        format!("{PUBLIC_URL}/auth/sso/callback")
    );
    assert_eq!(query(location, "code_challenge_method"), "S256");
    assert!(!query(location, "code_challenge").is_empty());
    assert!(!query(location, "nonce").is_empty());
    assert!(!query(location, "state").is_empty());
    let scope = query(location, "scope");
    let mut scopes: Vec<&str> = scope.split(' ').collect();
    scopes.sort_unstable();
    assert_eq!(
        scopes,
        ["email", "offline_access", "openid", "profile"],
        "{scope}"
    );
    let binding = set_cookie(&started, SIGNIN_COOKIE).expect("binding cookie");
    for attribute in ["HttpOnly", "Secure", "SameSite=None"] {
        assert!(binding.contains(attribute), "{binding}");
    }
}

#[tokio::test]
async fn offline_access_is_requested_only_when_the_identity_provider_lists_it() {
    let fake = OidcIssuer::start().await;
    fake.set_scopes_supported(&["openid", "email", "profile"]);
    let server = builder(&fake).build().await;
    let started = start(&server).await;
    let scope = query(started.header("location").unwrap(), "scope");
    let mut scopes: Vec<&str> = scope.split(' ').collect();
    scopes.sort_unstable();
    assert_eq!(scopes, ["email", "openid", "profile"], "{scope}");
}

#[tokio::test]
async fn a_sign_in_without_a_refresh_token_is_refused() {
    let fake = OidcIssuer::start().await;
    fake.set_refresh_token(None);
    let server = builder(&fake).build().await;
    let started = start(&server).await;
    finish(
        &server,
        &fake,
        &started,
        unique_email("owner").as_str(),
        true,
    )
    .await
    .assert_error(StatusCode::UNAUTHORIZED, "idp-no-refresh-token");
}

#[tokio::test]
async fn the_redirect_uri_given_to_the_identity_provider_is_served_by_this_server() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let started = start(&server).await;
    let redirect = location_param(&started, "redirect_uri");
    let path = url::Url::parse(&redirect).unwrap().path().to_owned();
    let response = server.get(path.clone()).send().await;
    assert_ne!(
        response.status,
        StatusCode::NOT_FOUND,
        "{path} isn't routed; the identity provider would be sent to a dead URL"
    );
}

#[tokio::test]
async fn signing_in_through_mattrax_creates_a_cookie_session_and_returns_to_the_path() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let owner = unique_email("owner");
    let started = start(&server).await;
    let finished = finish(&server, &fake, &started, owner.as_str(), true)
        .await
        .assert_status(StatusCode::SEE_OTHER);
    assert_eq!(
        finished.header("location"),
        Some(format!("{PUBLIC_URL}/").as_str())
    );

    let session = set_cookie(&finished, SESSION_COOKIE).expect("session cookie");
    for attribute in ["HttpOnly", "Secure", "SameSite=Lax", "Path=/"] {
        assert!(session.contains(attribute), "{session}");
    }
    let body = session_request(&server, &cookie_value(&session))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(body["email"], json!(owner.as_str()));
    assert_eq!(body["provider"], json!(server.mattrax_identity()));
}

#[tokio::test]
async fn any_mattrax_account_signs_in_without_a_tenant_and_an_unverified_email_doesnt_count() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let outsider = Email::parse("outsider@elsewhere.test").expect("email");
    let started = start(&server).await;
    let finished = finish(&server, &fake, &started, outsider.as_str(), false)
        .await
        .assert_status(StatusCode::SEE_OTHER);
    let secret = cookie_value(&set_cookie(&finished, SESSION_COOKIE).expect("session cookie"));
    let body = session_request(&server, &secret)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(body["subject"], json!(outsider.as_str()));
    assert_eq!(body["email"], json!(null));
}

#[tokio::test]
async fn mattrax_sign_in_is_unavailable_with_cloud_services_off() {
    let server = TestServer::builder().services_off().build().await;
    server
        .post("/auth/sso/start")
        .header("origin", PUBLIC_URL)
        .json(json!({ "provider": "mattrax", "return_to": "/" }))
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "provider-not-found");
    let offered = server
        .get("/auth/providers")
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(offered["providers"], json!([]));
}

#[tokio::test]
async fn the_callback_must_come_from_the_browser_that_started_sign_in() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let owner = unique_email("owner");
    let started = start(&server).await;
    let state = location_param(&started, "state");
    fake.set_claims(json!({ "aud": server.server_key_id().await, "sub": owner.as_str() }));
    fake.set_identity(
        Some(&location_param(&started, "nonce")),
        owner.as_str(),
        true,
    );

    server
        .get(format!("/auth/sso/callback?code=code-1&state={state}"))
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "sign-in-binding");
    server
        .get(format!("/auth/sso/callback?code=code-1&state={state}"))
        .header("cookie", format!("{SIGNIN_COOKIE}=someone-else"))
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "sign-in-binding");
}

#[tokio::test]
async fn tampered_states_and_callbacks_without_a_code_or_state_are_refused() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let owner = unique_email("owner");
    let started = start(&server).await;
    let binding = cookie_value(&set_cookie(&started, SIGNIN_COOKIE).unwrap());
    let state = location_param(&started, "state");
    fake.set_claims(json!({ "aud": server.server_key_id().await, "sub": owner.as_str() }));
    fake.set_identity(
        Some(&location_param(&started, "nonce")),
        owner.as_str(),
        true,
    );

    server
        .get(format!("/auth/sso/callback?code=code-1&state={state}x"))
        .header("cookie", format!("{SIGNIN_COOKIE}={binding}"))
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-state");
    server
        .get("/auth/sso/callback?code=code-1")
        .header("cookie", format!("{SIGNIN_COOKIE}={binding}"))
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-response");
}

#[tokio::test]
async fn a_sign_in_expires_ten_minutes_after_it_starts() {
    let clock = TestClock::start();
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).clock(clock.clone()).build().await;
    let owner = unique_email("owner");

    let started = start(&server).await;
    clock.advance(600);
    finish(&server, &fake, &started, owner.as_str(), true)
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-state");

    let started = start(&server).await;
    clock.advance(599);
    finish(&server, &fake, &started, owner.as_str(), true)
        .await
        .assert_status(StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn a_callback_repeating_a_taken_sign_in_state_is_refused() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let owner = unique_email("owner");
    let started = start(&server).await;
    finish(&server, &fake, &started, owner.as_str(), true)
        .await
        .assert_status(StatusCode::SEE_OTHER);
    finish(&server, &fake, &started, owner.as_str(), true)
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-state");
}

#[tokio::test]
async fn identity_provider_failures_never_sign_anyone_in() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let owner = unique_email("owner");

    let started = start(&server).await;
    let binding = cookie_value(&set_cookie(&started, SIGNIN_COOKIE).unwrap());
    let state = location_param(&started, "state");
    server
        .get(format!(
            "/auth/sso/callback?error=access_denied&state={state}"
        ))
        .header("cookie", format!("{SIGNIN_COOKIE}={binding}"))
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "idp-rejected");

    let started = start(&server).await;
    fake.set_token_status(500);
    finish(&server, &fake, &started, owner.as_str(), true)
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "idp-rejected");
    fake.set_token_status(200);

    let started = start(&server).await;
    let nonce_mismatch = json!({ "aud": server.server_key_id().await, "sub": owner.as_str() });
    fake.set_claims(nonce_mismatch);
    fake.set_identity(Some("some-other-nonce"), owner.as_str(), true);
    let binding = cookie_value(&set_cookie(&started, SIGNIN_COOKIE).unwrap());
    let state = location_param(&started, "state");
    server
        .get(format!("/auth/sso/callback?code=code-1&state={state}"))
        .header("cookie", format!("{SIGNIN_COOKIE}={binding}"))
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "idp-rejected");
}

#[tokio::test]
async fn claims_are_refreshed_only_after_five_minutes_and_the_refresh_is_sent() {
    let clock = TestClock::start();
    let fake = OidcIssuer::start().await;
    fake.set_refresh_token(Some("refresh-1"));
    let server = builder(&fake).clock(clock.clone()).build().await;
    let secret = sign_in(&server, &fake, unique_email("owner").as_str()).await;
    let issued = fake.token_forms().len();

    clock.advance(299);
    session_request(&server, &secret)
        .send()
        .await
        .assert_status(StatusCode::OK);
    assert_eq!(
        fake.token_forms().len(),
        issued,
        "refreshed before five minutes"
    );

    clock.advance(2);
    let body = session_request(&server, &secret)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    let forms = fake.token_forms();
    assert_eq!(forms.len(), issued + 1);
    assert!(forms.last().unwrap().contains("grant_type=refresh_token"));
    assert!(forms.last().unwrap().contains("refresh_token=refresh-1"));
    assert_eq!(body["claims_checked_at"], json!(clock.now().to_string()));
}

#[tokio::test]
async fn a_refresh_the_identity_provider_refuses_ends_the_session() {
    let clock = TestClock::start();
    let fake = OidcIssuer::start().await;
    fake.set_refresh_token(Some("refresh-1"));
    let server = builder(&fake).clock(clock.clone()).build().await;
    let secret = sign_in(&server, &fake, unique_email("owner").as_str()).await;

    fake.set_token_status(400);
    clock.advance(301);
    session_request(&server, &secret)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "session-expired");
    session_request(&server, &secret)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "session-revoked");
}

#[tokio::test]
async fn a_request_that_finds_the_refresh_claimed_never_uses_stale_claims() {
    let clock = TestClock::start();
    let fake = OidcIssuer::start().await;
    fake.set_refresh_token(Some("refresh-1"));
    let server = builder(&fake).clock(clock.clone()).build().await;
    let secret = sign_in(&server, &fake, unique_email("owner").as_str()).await;
    let session = server
        .depot()
        .session_by_secret(&mttx_api_backend::crypto::hash_secret(&secret))
        .await
        .unwrap()
        .unwrap();
    let issued = fake.token_forms().len();

    clock.advance(301);
    let claimed = server
        .depot()
        .ephemeral_insert(
            "session-refresh",
            session.id.as_str(),
            &[],
            clock.now().add_seconds(30),
            clock.now(),
        )
        .await
        .unwrap();
    assert!(claimed);
    let response = session_request(&server, &secret).send().await;
    assert_eq!(
        response
            .headers
            .get("retry-after")
            .and_then(|value| value.to_str().ok()),
        Some("1")
    );
    response.assert_error(StatusCode::SERVICE_UNAVAILABLE, "session-refreshing");
    assert_eq!(
        fake.token_forms().len(),
        issued,
        "the loser never asks the IdP"
    );

    clock.advance(31);
    session_request(&server, &secret)
        .send()
        .await
        .assert_status(StatusCode::OK);
    assert_eq!(fake.token_forms().len(), issued + 1);
}

#[tokio::test]
async fn an_unreachable_identity_provider_is_503_and_keeps_the_session() {
    let clock = TestClock::start();
    let fake = OidcIssuer::start().await;
    fake.set_refresh_token(Some("refresh-1"));
    let server = builder(&fake).clock(clock.clone()).build().await;
    let secret = sign_in(&server, &fake, unique_email("owner").as_str()).await;

    fake.set_discovery_status(500);
    clock.advance(601);
    session_request(&server, &secret)
        .send()
        .await
        .assert_error(StatusCode::SERVICE_UNAVAILABLE, "idp-unavailable");

    fake.set_discovery_status(200);
    clock.advance(31);
    session_request(&server, &secret)
        .send()
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn a_refresh_that_fails_on_the_network_is_retried_once_with_the_same_token() {
    let clock = TestClock::start();
    let fake = OidcIssuer::start().await;
    fake.set_refresh_token(Some("refresh-1"));
    let server = builder(&fake).clock(clock.clone()).build().await;
    let secret = sign_in(&server, &fake, unique_email("owner").as_str()).await;
    let issued = fake.token_forms().len();

    fake.set_refresh_token(Some("refresh-2"));
    fake.disconnect_token_requests(1);
    clock.advance(301);
    let body = session_request(&server, &secret)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    let forms = fake.token_forms();
    assert_eq!(forms.len(), issued + 2);
    assert!(
        forms[issued..]
            .iter()
            .all(|form| form.contains("refresh_token=refresh-1"))
    );
    assert_eq!(body["claims_checked_at"], json!(clock.now().to_string()));

    clock.advance(301);
    session_request(&server, &secret)
        .send()
        .await
        .assert_status(StatusCode::OK);
    let forms = fake.token_forms();
    assert_eq!(forms.len(), issued + 3);
    assert!(forms.last().unwrap().contains("refresh_token=refresh-2"));
}

#[tokio::test]
async fn a_refresh_that_fails_on_the_network_twice_is_503_and_writes_nothing() {
    let clock = TestClock::start();
    let fake = OidcIssuer::start().await;
    fake.set_refresh_token(Some("refresh-1"));
    let server = builder(&fake).clock(clock.clone()).build().await;
    let secret = sign_in(&server, &fake, unique_email("owner").as_str()).await;
    let hash = mttx_api_backend::crypto::hash_secret(&secret);
    let before = server
        .depot()
        .session_by_secret(&hash)
        .await
        .unwrap()
        .unwrap();
    let issued = fake.token_forms().len();

    fake.disconnect_token_requests(2);
    clock.advance(301);
    session_request(&server, &secret)
        .send()
        .await
        .assert_error(StatusCode::SERVICE_UNAVAILABLE, "idp-unavailable");
    assert_eq!(fake.token_forms().len(), issued + 2, "one retry, no more");
    let after = server
        .depot()
        .session_by_secret(&hash)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after.claims, before.claims);
    assert_eq!(after.claims_checked_at, before.claims_checked_at);
    assert_eq!(after.idp_refresh_token, before.idp_refresh_token);
    assert_eq!(after.revoked_at, None);

    clock.advance(31);
    session_request(&server, &secret)
        .send()
        .await
        .assert_status(StatusCode::OK);
    assert!(
        fake.token_forms()
            .last()
            .unwrap()
            .contains("refresh_token=refresh-1")
    );
}

#[tokio::test]
async fn a_refresh_without_an_id_token_reads_userinfo_and_counts_only_a_verified_email() {
    let clock = TestClock::start();
    let fake = OidcIssuer::start().await;
    fake.set_refresh_token(Some("refresh-1"));
    let server = builder(&fake).clock(clock.clone()).build().await;
    let owner = unique_email("owner");
    let secret = sign_in(&server, &fake, owner.as_str()).await;
    fake.set_refresh_id_token(false);

    fake.set_userinfo(
        200,
        json!({ "sub": owner.as_str(), "email": owner.as_str(), "email_verified": true, "groups": ["it"] }),
    );
    clock.advance(301);
    let body = session_request(&server, &secret)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(fake.requests_to("/userinfo"), 1);
    assert_eq!(body["claims_checked_at"], json!(clock.now().to_string()));
    assert_eq!(body["email"], json!(owner.as_str()));

    fake.set_userinfo(
        200,
        json!({ "sub": owner.as_str(), "email": owner.as_str(), "email_verified": false }),
    );
    clock.advance(301);
    let body = session_request(&server, &secret)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(fake.requests_to("/userinfo"), 2);
    assert_eq!(body["claims_checked_at"], json!(clock.now().to_string()));
    assert_eq!(
        body["email"],
        json!(null),
        "an unverified email doesn't count"
    );
}

#[tokio::test]
async fn a_userinfo_subject_other_than_the_sessions_ends_the_session() {
    let clock = TestClock::start();
    let fake = OidcIssuer::start().await;
    fake.set_refresh_token(Some("refresh-1"));
    let server = builder(&fake).clock(clock.clone()).build().await;
    let owner = unique_email("owner");
    let secret = sign_in(&server, &fake, owner.as_str()).await;
    fake.set_refresh_id_token(false);
    fake.set_userinfo(
        200,
        json!({ "sub": "someone-else", "email": owner.as_str(), "email_verified": true }),
    );

    clock.advance(301);
    session_request(&server, &secret)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "session-expired");
    session_request(&server, &secret)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "session-revoked");
}

#[tokio::test]
async fn a_userinfo_refusal_ends_the_session_and_a_userinfo_outage_keeps_it() {
    let clock = TestClock::start();
    let fake = OidcIssuer::start().await;
    fake.set_refresh_token(Some("refresh-1"));
    let server = builder(&fake).clock(clock.clone()).build().await;
    let owner = unique_email("owner");
    let secret = sign_in(&server, &fake, owner.as_str()).await;
    let signed_in_at = clock.now();
    fake.set_refresh_id_token(false);

    fake.set_userinfo(500, json!({ "error": "unavailable" }));
    clock.advance(301);
    session_request(&server, &secret)
        .send()
        .await
        .assert_error(StatusCode::SERVICE_UNAVAILABLE, "idp-unavailable");
    let stored = server
        .depot()
        .session_by_secret(&mttx_api_backend::crypto::hash_secret(&secret))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        stored.claims_checked_at, signed_in_at,
        "only success writes"
    );
    assert_eq!(stored.revoked_at, None);

    fake.set_userinfo(401, json!({ "error": "invalid_token" }));
    clock.advance(31);
    session_request(&server, &secret)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "session-expired");
    session_request(&server, &secret)
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "session-revoked");
}

#[tokio::test]
async fn discovery_and_keys_are_fetched_once_per_ten_minutes() {
    let clock = TestClock::start();
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).clock(clock.clone()).build().await;
    sign_in(&server, &fake, unique_email("first").as_str()).await;
    sign_in(&server, &fake, unique_email("second").as_str()).await;
    assert_eq!(fake.requests_to("/.well-known/openid-configuration"), 1);
    assert_eq!(fake.requests_to("/.well-known/jwks"), 1);

    clock.advance(600);
    sign_in(&server, &fake, unique_email("third").as_str()).await;
    assert_eq!(fake.requests_to("/.well-known/openid-configuration"), 2);
    assert_eq!(fake.requests_to("/.well-known/jwks"), 2);
}

#[tokio::test]
async fn the_providers_offered_are_mattrax_and_the_tenants_sign_in_providers_only() {
    let fake = OidcIssuer::start().await;
    let server = builder(&fake).build().await;
    let server_only = server
        .get("/auth/providers")
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    let providers = server_only["providers"].as_array().unwrap();
    assert_eq!(providers.len(), 1, "{server_only}");
    assert_eq!(providers[0]["id"], json!("mattrax"));
    assert_eq!(providers[0]["protocol"], json!("oidc"));
    assert_eq!(providers[0]["identity"], json!(server.mattrax_identity()));

    let tenant = server.tenant().await;
    let config: ResolvedConfig = serde_json::from_value(json!({
        "tenant": {
            "id": tenant.id.as_str(),
            "name": "Acme",
            "providers": [
                { "id": "entra", "name": "Acme Entra", "oidc": { "issuer": "https://login.acme.test", "client_id": "acme-app" } },
                { "id": "ci", "name": "CI", "oidc": { "issuer": "https://token.acme.test" } },
            ],
            "roles": { "ci": ["deployments:write"] },
            "access": [
                { "provider": "mattrax", "email": tenant.owner.as_str(), "role": "administrator" },
                { "provider": "ci", "subject": "repo:acme/fleet:ref:refs/heads/main", "role": "ci" },
            ],
        },
    }))
    .expect("configuration");
    server.activate_config(&tenant.id, &config).await;
    let offered = server
        .get(format!("/auth/providers?tenant={}", tenant.id))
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
    assert!(ids.contains(&"mattrax"), "{ids:?}");
    let entra = offered["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|provider| provider["id"] == "entra")
        .unwrap();
    assert_eq!(
        entra["identity"],
        json!("oidc:https://login.acme.test#acme-app")
    );
    assert!(
        !ids.contains(&"ci"),
        "a token provider can't sign people in: {ids:?}"
    );
    assert!(
        ids.contains(&"entra"),
        "entra is a sign-in provider for this tenant: {ids:?}"
    );
}
