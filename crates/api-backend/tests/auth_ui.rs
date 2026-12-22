#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! The sign-in UI API: email codes, browser sessions and CSRF.

#![allow(clippy::unwrap_used)]

use mttx_domain::{Email, LoginId, SessionPrincipal};
use mttx_testkit::{OAuthClient, Pkce, StatusCode, TestResponseExt as _, TestServer};
use serde_json::json;

fn email(tag: &str) -> Email {
    Email::parse(format!(
        "{tag}-{}@example.test",
        mttx_testkit::new_ulid().to_string().to_lowercase()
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

    let response = browser
        .verify_email_code(&login_id, &code)
        .await
        .assert_status(StatusCode::OK);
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
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(session["account"]["email"], alice.as_str());
    assert_eq!(
        session["csrf_token"], browser.csrf,
        "the CSRF cookie is kept"
    );
}

#[tokio::test]
async fn sign_in_code_works_once() {
    let server = TestServer::new().await;
    let alice = email("alice");
    let mut browser = server.browser().await;
    let login_id = browser.start_email_login(alice.as_str()).await;
    let code = server.wait_for_code(alice.as_str()).await;

    browser
        .verify_email_code(&login_id, &code)
        .await
        .assert_status(StatusCode::OK);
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
}

#[tokio::test]
async fn unknown_login_id_is_gone() {
    let server = TestServer::new().await;
    let mut browser = server.browser().await;
    let login_id = mttx_testkit::new_id::<LoginId>();
    browser
        .verify_email_code(login_id.as_str(), "123456")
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
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "csrf-failed");
    // A header without the cookie, as a cross-site form could send.
    server
        .post("/auth/email/start")
        .header("x-csrf-token", &browser.csrf)
        .json(&body)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "csrf-failed");
    server
        .post("/auth/email/start")
        .header("cookie", browser.cookie_header())
        .header("x-csrf-token", format!("{}x", browser.csrf))
        .json(&body)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "csrf-failed");
    let login_id = mttx_testkit::new_id::<LoginId>();
    for (path, body) in [(
        "/auth/email/verify",
        json!({ "login_id": login_id.as_str(), "code": "123456" }),
    )] {
        server
            .post(path)
            .header("cookie", browser.cookie_header())
            .json(&body)
            .send()
            .await
            .assert_error(StatusCode::FORBIDDEN, "csrf-failed");
    }
    assert!(server.mail.all().is_empty());
}

#[tokio::test]
async fn email_sign_in_is_refused_without_a_mailer() {
    let server = TestServer::builder().without_mail().build().await;
    let browser = server.browser().await;
    browser
        .post("/auth/email/start")
        .json(json!({ "email": "alice@example.test" }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "email-login-disabled");
}

#[tokio::test]
async fn signing_out_revokes_the_session() {
    let server = TestServer::new().await;
    let browser = server.signed_in_browser(&email("alice")).await;

    let response = browser
        .delete("/auth/session")
        .send()
        .await
        .assert_status(StatusCode::NO_CONTENT);
    let cleared = response.header("set-cookie").unwrap().to_ascii_lowercase();
    assert!(cleared.starts_with("mttx_session=;"), "{cleared}");
    assert!(cleared.contains("max-age=0"), "{cleared}");

    let session = browser
        .get("/auth/session")
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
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
async fn signing_out_needs_the_csrf_token() {
    let server = TestServer::new().await;
    let browser = server.signed_in_browser(&email("alice")).await;
    server
        .delete("/auth/session")
        .header("cookie", browser.cookie_header())
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "csrf-failed");
    let session = browser.get("/auth/session").send().await.json_value();
    assert!(session["account"].is_object(), "still signed in: {session}");
}

#[tokio::test]
async fn malformed_session_cookie_is_treated_as_signed_out() {
    let server = TestServer::new().await;
    let mut browser = server.browser().await;
    browser.session = Some("not-a-session-id".to_owned());

    let session = browser
        .get("/auth/session")
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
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
    browser
        .decide(&request_id, "approve")
        .await
        .assert_status(StatusCode::OK);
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
async fn unknown_authorization_request_is_not_found() {
    let server = TestServer::new().await;
    let browser = server.signed_in_browser(&email("alice")).await;
    for id in ["oar_01ARZ3NDEKTSV4RRFFQ69G5FAV", "ABCD-EFGH", "nope"] {
        browser
            .get(format!("/auth/requests/{id}"))
            .send()
            .await
            .assert_error(StatusCode::NOT_FOUND, "request-not-found");
    }
}
