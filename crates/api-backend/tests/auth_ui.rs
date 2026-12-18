//! The sign-in UI API: email codes, browser sessions, CSRF and passkeys.

#![allow(clippy::unwrap_used)]

use mttx_domain::{Email, SessionPrincipal};
use mttx_testkit::{OAuthClient, Pkce, StatusCode, TestServer};
use serde_json::json;

fn email(tag: &str) -> Email {
    Email::parse(format!(
        "{tag}-{}@example.test",
        ulid::Ulid::generate().to_string().to_lowercase()
    ))
    .unwrap()
}

#[tokio::test]
async fn email_code_sign_in_creates_a_locked_down_session_cookie() {
    let server = TestServer::new().await;
    let alice = email("alice");
    let mut browser = server.browser().await;
    let login_id = browser.start_email_login(alice.as_str()).await;
    let code = server.wait_for_code(alice.as_str()).await;
    assert_eq!(code.len(), 6);

    let response = browser.verify_email_code(&login_id, &code).await.ok();
    assert_eq!(response.json_value()["account"]["email"], alice.as_str());
    let set_cookie = response
        .headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with("mttx_session="))
        .unwrap()
        .to_ascii_lowercase();
    for attribute in ["httponly", "secure", "samesite=lax", "path=/"] {
        assert!(set_cookie.contains(attribute), "{set_cookie}");
    }
    let session = browser
        .get("/auth/session")
        .value_status(StatusCode::OK)
        .await;
    assert_eq!(session["account"]["email"], alice.as_str());
    assert_eq!(
        session["csrf_token"], browser.csrf,
        "the CSRF cookie is kept"
    );

    // The sign-in code works only once.
    browser
        .verify_email_code(&login_id, &code)
        .await
        .assert_error(StatusCode::GONE, "login-gone");
}

#[tokio::test]
async fn wrong_codes_count_down_and_then_lock_the_login() {
    let server = TestServer::new().await;
    let alice = email("alice");
    let mut browser = server.browser().await;
    let login_id = browser.start_email_login(alice.as_str()).await;
    let code = server.wait_for_code(alice.as_str()).await;
    let wrong = if code == "000000" { "000001" } else { "000000" };
    for attempts_left in (0..5).rev() {
        let body = browser
            .verify_email_code(&login_id, wrong)
            .await
            .assert_error(StatusCode::UNAUTHORIZED, "wrong-code")
            .json_value();
        assert_eq!(body["attempts_left"], attempts_left, "{body}");
    }
    browser
        .verify_email_code(&login_id, &code)
        .await
        .assert_error(StatusCode::GONE, "login-gone");
    assert_eq!(browser.session, None);
}

#[tokio::test]
async fn a_code_only_works_for_the_login_it_was_sent_for() {
    let server = TestServer::new().await;
    let alice = email("alice");
    let mallory = email("mallory");
    let mut browser = server.browser().await;
    let alice_login = browser.start_email_login(alice.as_str()).await;
    browser.start_email_login(mallory.as_str()).await;
    let mallory_code = server.wait_for_code(mallory.as_str()).await;
    let response = browser.verify_email_code(&alice_login, &mallory_code).await;
    assert_ne!(response.status, StatusCode::OK, "{}", response.text());
    assert_eq!(browser.session, None);

    // A login id that was never issued is gone.
    let unknown = mttx_domain::LoginId::generate();
    browser
        .verify_email_code(unknown.as_str(), "123456")
        .await
        .assert_error(StatusCode::GONE, "login-gone");
}

#[tokio::test]
async fn sign_in_endpoints_require_a_matching_csrf_token() {
    let server = TestServer::new().await;
    let browser = server.browser().await;
    let body = json!({ "email": "alice@example.test" });
    server
        .post("/auth/email/start")
        .json(&body)
        .error(StatusCode::FORBIDDEN, "csrf-failed")
        .await;
    // A header without the cookie, as a cross-site form could send.
    server
        .post("/auth/email/start")
        .header("x-csrf-token", &browser.csrf)
        .json(&body)
        .error(StatusCode::FORBIDDEN, "csrf-failed")
        .await;
    server
        .post("/auth/email/start")
        .header("cookie", browser.cookie_header())
        .header("x-csrf-token", format!("{}x", browser.csrf))
        .json(&body)
        .error(StatusCode::FORBIDDEN, "csrf-failed")
        .await;
    let login_id = mttx_domain::LoginId::generate();
    for (path, body) in [
        (
            "/auth/email/verify",
            json!({ "login_id": login_id.as_str(), "code": "123456" }),
        ),
        ("/auth/passkey/options", json!({ "mode": "register" })),
        ("/auth/passkey/verify", json!({ "challenge_id": "x" })),
    ] {
        server
            .post(path)
            .header("cookie", browser.cookie_header())
            .json(&body)
            .error(StatusCode::FORBIDDEN, "csrf-failed")
            .await;
    }
    assert!(server.mail.all().is_empty());
}

#[tokio::test]
async fn sign_in_emails_are_rate_limited_per_address_in_any_case() {
    let server = TestServer::new().await;
    let browser = server.browser().await;
    let alice = email("alice");
    for _ in 0..5 {
        browser.start_email_login(alice.as_str()).await;
    }
    let limited = browser
        .post("/auth/email/start")
        .json(&json!({ "email": alice.as_str().to_uppercase() }))
        .error(StatusCode::TOO_MANY_REQUESTS, "too-many-requests")
        .await;
    assert!(limited.header("retry-after").is_some());
    // Another address is unaffected.
    browser.start_email_login(email("bob").as_str()).await;
}

#[tokio::test]
async fn sign_in_emails_are_rate_limited_per_client_address() {
    let server = TestServer::new().await;
    let browser = server.browser().await;
    let start = |address: Email, ip: &'static str| {
        browser
            .post("/auth/email/start")
            .header("x-forwarded-for", ip)
            .json(&json!({ "email": address.as_str() }))
            .send()
    };
    for _ in 0..20 {
        start(email("user"), "192.0.2.10")
            .await
            .assert_status(StatusCode::ACCEPTED);
    }
    start(email("user"), "192.0.2.10")
        .await
        .assert_error(StatusCode::TOO_MANY_REQUESTS, "too-many-requests");
    start(email("user"), "192.0.2.11")
        .await
        .assert_status(StatusCode::ACCEPTED);
}

#[tokio::test]
async fn email_sign_in_is_refused_without_a_mailer() {
    let server = TestServer::builder().without_mail().build().await;
    let browser = server.browser().await;
    browser
        .post("/auth/email/start")
        .json(&json!({ "email": "alice@example.test" }))
        .error(StatusCode::FORBIDDEN, "email-login-disabled")
        .await;
}

#[tokio::test]
async fn signing_out_revokes_the_session() {
    let server = TestServer::new().await;
    let browser = server.signed_in_browser(&email("alice")).await;
    // Signing out needs the CSRF token.
    server
        .delete("/auth/session")
        .header("cookie", browser.cookie_header())
        .error(StatusCode::FORBIDDEN, "csrf-failed")
        .await;
    let session = browser.get("/auth/session").send().await.json_value();
    assert!(session["account"].is_object(), "still signed in: {session}");

    let response = browser
        .delete("/auth/session")
        .status(StatusCode::NO_CONTENT)
        .await;
    let cleared = response.header("set-cookie").unwrap().to_ascii_lowercase();
    assert!(cleared.starts_with("mttx_session=;"), "{cleared}");
    assert!(cleared.contains("max-age=0"), "{cleared}");

    // The old cookie no longer signs anything in.
    let session = browser
        .get("/auth/session")
        .value_status(StatusCode::OK)
        .await;
    assert_eq!(session["account"], serde_json::Value::Null);
    let request_id = server
        .authorize_request(&OAuthClient::cli(), "account:read", &Pkce::generate())
        .await;
    browser
        .decide(&request_id, "approve")
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "not-signed-in");
}

#[tokio::test]
async fn malformed_session_cookie_is_treated_as_signed_out() {
    let server = TestServer::new().await;
    let mut browser = server.browser().await;
    browser.session = Some("not-a-session-id".to_owned());
    let session = browser
        .get("/auth/session")
        .value_status(StatusCode::OK)
        .await;
    assert_eq!(session["account"], serde_json::Value::Null);
    let request_id = server
        .authorize_request(&OAuthClient::cli(), "account:read", &Pkce::generate())
        .await;
    browser
        .decide(&request_id, "approve")
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "not-signed-in");

    // Signing in again replaces the bad cookie.
    browser.sign_in(email("alice").as_str()).await;
    browser.decide(&request_id, "approve").await.ok();
}

#[tokio::test]
async fn organisation_users_cannot_approve_oauth_requests() {
    let server = TestServer::new().await;
    let user = server
        .browser_with_session(&email("user"), SessionPrincipal::User, Some("env~saml"))
        .await;
    let request_id = server
        .authorize_request(&OAuthClient::cli(), "account:read", &Pkce::generate())
        .await;
    user.decide(&request_id, "approve")
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "not-signed-in");
}

#[tokio::test]
async fn passkey_options_need_an_eligible_account() {
    let server = TestServer::new().await;
    let anonymous = server.browser().await;
    anonymous
        .post("/auth/passkey/options")
        .json(&json!({ "mode": "login" }))
        .error(StatusCode::BAD_REQUEST, "email-required")
        .await;
    anonymous
        .post("/auth/passkey/options")
        .json(&json!({ "mode": "login", "email": "alice@example.test" }))
        .error(StatusCode::BAD_REQUEST, "no-passkeys")
        .await;
    anonymous
        .post("/auth/passkey/options")
        .json(&json!({ "mode": "register" }))
        .error(StatusCode::UNAUTHORIZED, "not-signed-in")
        .await;

    let browser = server.signed_in_browser(&email("alice")).await;
    let options = browser
        .post("/auth/passkey/options")
        .json(&json!({ "mode": "register" }))
        .value_status(StatusCode::OK)
        .await;
    assert!(options["challenge_id"].is_string());
    assert!(options["publicKey"].is_object());
}

/// A tenant's administrators control its identity provider, which can assert
/// any email address. A passkey registered from such a session would sign in
/// as that address everywhere.
#[tokio::test]
async fn passkeys_cannot_be_added_from_a_tenant_identity_provider_session() {
    let server = TestServer::new().await;
    let tenant = server.tenant().await;
    let victim = email("victim");
    let idp = format!("{}~okta", tenant.id);
    let browser = server
        .browser_with_session(&victim, SessionPrincipal::Account, Some(&idp))
        .await;
    browser
        .post("/auth/passkey/options")
        .json(&json!({ "mode": "register" }))
        .error(StatusCode::FORBIDDEN, "passkey-not-allowed")
        .await;

    // A server-wide provider is configured by the operator and is trusted.
    let operator_sso = server
        .browser_with_session(&victim, SessionPrincipal::Account, Some("env~oidc"))
        .await;
    operator_sso
        .post("/auth/passkey/options")
        .json(&json!({ "mode": "register" }))
        .status(StatusCode::OK)
        .await;
}

#[tokio::test]
async fn passkey_challenges_are_single_use() {
    let server = TestServer::new().await;
    let browser = server.signed_in_browser(&email("alice")).await;
    let options = browser
        .post("/auth/passkey/options")
        .json(&json!({ "mode": "register" }))
        .value_status(StatusCode::OK)
        .await;
    let challenge_id = options["challenge_id"].as_str().unwrap();

    // A bogus response uses up the challenge.
    browser
        .post("/auth/passkey/verify")
        .json(&json!({ "challenge_id": challenge_id, "id": "x" }))
        .status(StatusCode::BAD_REQUEST)
        .await;
    browser
        .post("/auth/passkey/verify")
        .json(&json!({ "challenge_id": challenge_id, "id": "x" }))
        .error(StatusCode::BAD_REQUEST, "invalid-challenge")
        .await;
}

#[tokio::test]
async fn unknown_authorization_request_is_not_found() {
    let server = TestServer::new().await;
    let browser = server.signed_in_browser(&email("alice")).await;
    for id in ["oar_01ARZ3NDEKTSV4RRFFQ69G5FAV", "ABCD-EFGH", "nope"] {
        browser
            .get(format!("/auth/requests/{id}"))
            .error(StatusCode::NOT_FOUND, "request-not-found")
            .await;
    }
}
