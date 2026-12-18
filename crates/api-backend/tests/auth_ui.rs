//! The sign-in UI API: email codes, browser sessions, CSRF and passkeys.

#![allow(clippy::unwrap_used)]

use mttx_domain::{Email, LoginId, SessionPrincipal};
use mttx_testkit::{OAuthClient, Pkce, StatusCode as Code, TestServer, unique_email};
use serde_json::{Value, json};

fn email(tag: &str) -> Email {
    unique_email(tag)
}

#[tokio::test]
async fn email_code_sign_in_creates_a_locked_down_session_cookie() {
    let s = TestServer::new().await;
    let alice = email("alice");
    let mut b = s.browser().await;
    let login = b.start_email_login(alice.as_str()).await;
    let code = s.wait_for_code(alice.as_str()).await;
    assert_eq!(code.len(), 6);
    let r = b.verify_email_code(&login, &code).await.ok();
    assert_eq!(r.json_value()["account"]["email"], alice.as_str());
    let mut cookie = r
        .headers
        .get_all("set-cookie")
        .iter()
        .filter_map(|v| v.to_str().ok());
    let cookie = cookie
        .find(|v| v.starts_with("mttx_session="))
        .unwrap()
        .to_ascii_lowercase();
    for attr in ["httponly", "secure", "samesite=lax", "path=/"] {
        assert!(cookie.contains(attr), "{cookie}");
    }
    let session = b.get("/auth/session").value_status(Code::OK).await;
    assert_eq!(session["account"]["email"], alice.as_str());
    assert_eq!(session["csrf_token"], b.csrf, "the CSRF cookie is kept");
    // The sign-in code works only once.
    b.verify_email_code(&login, &code)
        .await
        .assert_error(Code::GONE, "login-gone");
}

#[tokio::test]
async fn wrong_codes_count_down_and_then_lock_the_login() {
    let s = TestServer::new().await;
    let alice = email("alice");
    let mut b = s.browser().await;
    let login = b.start_email_login(alice.as_str()).await;
    let code = s.wait_for_code(alice.as_str()).await;
    let wrong = if code == "000000" { "000001" } else { "000000" };
    for left in (0..5).rev() {
        let body = b
            .verify_email_code(&login, wrong)
            .await
            .assert_error(Code::UNAUTHORIZED, "wrong-code")
            .json_value();
        assert_eq!(body["attempts_left"], left, "{body}");
    }
    b.verify_email_code(&login, &code)
        .await
        .assert_error(Code::GONE, "login-gone");
    assert_eq!(b.session, None);
}

#[tokio::test]
async fn a_code_only_works_for_the_login_it_was_sent_for() {
    let s = TestServer::new().await;
    let alice = email("alice");
    let mallory = email("mallory");
    let mut b = s.browser().await;
    let alice_login = b.start_email_login(alice.as_str()).await;
    b.start_email_login(mallory.as_str()).await;
    let mallory_code = s.wait_for_code(mallory.as_str()).await;
    let r = b.verify_email_code(&alice_login, &mallory_code).await;
    assert_ne!(r.status, Code::OK, "{}", r.text());
    assert_eq!(b.session, None);
    // A login id that was never issued is gone.
    let unknown = LoginId::generate();
    b.verify_email_code(unknown.as_str(), "123456")
        .await
        .assert_error(Code::GONE, "login-gone");
}

#[tokio::test]
async fn sign_in_endpoints_require_a_matching_csrf_token() {
    let s = TestServer::new().await;
    let b = s.browser().await;
    let body = json!({ "email": "alice@example.test" });
    s.post("/auth/email/start")
        .json(&body)
        .error(Code::FORBIDDEN, "csrf-failed")
        .await;
    // A header without the cookie, as a cross-site form could send.
    s.post("/auth/email/start")
        .header("x-csrf-token", &b.csrf)
        .json(&body)
        .error(Code::FORBIDDEN, "csrf-failed")
        .await;
    s.post("/auth/email/start")
        .header("cookie", b.cookie_header())
        .header("x-csrf-token", format!("{}x", b.csrf))
        .json(&body)
        .error(Code::FORBIDDEN, "csrf-failed")
        .await;
    let login_id = LoginId::generate();
    let cases = [
        (
            "/auth/email/verify",
            json!({ "login_id": login_id.as_str(), "code": "123456" }),
        ),
        ("/auth/passkey/options", json!({ "mode": "register" })),
        ("/auth/passkey/verify", json!({ "challenge_id": "x" })),
    ];
    for (path, body) in cases {
        s.post(path)
            .header("cookie", b.cookie_header())
            .json(&body)
            .error(Code::FORBIDDEN, "csrf-failed")
            .await;
    }
    assert!(s.mail.all().is_empty());
}

#[tokio::test]
async fn sign_in_emails_are_rate_limited_per_address_in_any_case() {
    let s = TestServer::new().await;
    let b = s.browser().await;
    let alice = email("alice");
    for _ in 0..5 {
        b.start_email_login(alice.as_str()).await;
    }
    let body = json!({ "email": alice.as_str().to_uppercase() });
    let lim = b
        .post("/auth/email/start")
        .json(&body)
        .error(Code::TOO_MANY_REQUESTS, "too-many-requests")
        .await;
    assert!(lim.header("retry-after").is_some());
    // Another address is unaffected.
    b.start_email_login(email("bob").as_str()).await;
}

#[tokio::test]
async fn sign_in_emails_are_rate_limited_per_client_address() {
    let s = TestServer::new().await;
    let b = s.browser().await;
    let start = |address: Email, ip: &'static str| {
        b.post("/auth/email/start")
            .header("x-forwarded-for", ip)
            .json(&json!({ "email": address.as_str() }))
            .send()
    };
    for _ in 0..20 {
        start(email("user"), "192.0.2.10")
            .await
            .assert_status(Code::ACCEPTED);
    }
    start(email("user"), "192.0.2.10")
        .await
        .assert_error(Code::TOO_MANY_REQUESTS, "too-many-requests");
    start(email("user"), "192.0.2.11")
        .await
        .assert_status(Code::ACCEPTED);
}

#[tokio::test]
async fn email_sign_in_is_refused_without_a_mailer() {
    let s = TestServer::builder().without_mail().build().await;
    let b = s.browser().await;
    let body = json!({ "email": "alice@example.test" });
    b.post("/auth/email/start")
        .json(&body)
        .error(Code::FORBIDDEN, "email-login-disabled")
        .await;
}

#[tokio::test]
async fn signing_out_revokes_the_session() {
    let s = TestServer::new().await;
    let b = s.signed_in_browser(&email("alice")).await;
    // Signing out needs the CSRF token.
    s.delete("/auth/session")
        .header("cookie", b.cookie_header())
        .error(Code::FORBIDDEN, "csrf-failed")
        .await;
    let session: Value = b.get("/auth/session").send().await.json_value();
    assert!(session["account"].is_object(), "still signed in: {session}");

    let r = b.delete("/auth/session").status(Code::NO_CONTENT).await;
    let clr = r.header("set-cookie").unwrap().to_ascii_lowercase();
    assert!(clr.starts_with("mttx_session=;"), "{clr}");
    assert!(clr.contains("max-age=0"), "{clr}");
    // The old cookie no longer signs anything in.
    let session = b.get("/auth/session").value_status(Code::OK).await;
    assert_eq!(session["account"], Value::Null);
    let id = s
        .authorize_request(&OAuthClient::cli(), "account:read", &Pkce::generate())
        .await;
    b.decide(&id, "approve")
        .await
        .assert_error(Code::UNAUTHORIZED, "not-signed-in");
}

#[tokio::test]
async fn malformed_session_cookie_is_treated_as_signed_out() {
    let s = TestServer::new().await;
    let mut b = s.browser().await;
    b.session = Some("not-a-session-id".to_owned());
    let session = b.get("/auth/session").value_status(Code::OK).await;
    assert_eq!(session["account"], Value::Null);
    let id = s
        .authorize_request(&OAuthClient::cli(), "account:read", &Pkce::generate())
        .await;
    b.decide(&id, "approve")
        .await
        .assert_error(Code::UNAUTHORIZED, "not-signed-in");
    // Signing in again replaces the bad cookie.
    b.sign_in(email("alice").as_str()).await;
    b.decide(&id, "approve").await.ok();
}

#[tokio::test]
async fn organisation_users_cannot_approve_oauth_requests() {
    let s = TestServer::new().await;
    let user = s
        .browser_with_session(&email("user"), SessionPrincipal::User, Some("env~saml"))
        .await;
    let id = s
        .authorize_request(&OAuthClient::cli(), "account:read", &Pkce::generate())
        .await;
    user.decide(&id, "approve")
        .await
        .assert_error(Code::UNAUTHORIZED, "not-signed-in");
}

#[tokio::test]
async fn passkey_options_need_an_eligible_account() {
    let s = TestServer::new().await;
    let anon = s.browser().await;
    let login = json!({ "mode": "login" });
    anon.post("/auth/passkey/options")
        .json(&login)
        .error(Code::BAD_REQUEST, "email-required")
        .await;
    let login_email = json!({ "mode": "login", "email": "alice@example.test" });
    anon.post("/auth/passkey/options")
        .json(&login_email)
        .error(Code::BAD_REQUEST, "no-passkeys")
        .await;
    let register = json!({ "mode": "register" });
    anon.post("/auth/passkey/options")
        .json(&register)
        .error(Code::UNAUTHORIZED, "not-signed-in")
        .await;

    let b = s.signed_in_browser(&email("alice")).await;
    let opt = b
        .post("/auth/passkey/options")
        .json(&register)
        .value_status(Code::OK)
        .await;
    assert!(opt["challenge_id"].is_string());
    assert!(opt["publicKey"].is_object());
}

/// A tenant's administrators control its identity provider, which can assert
/// any email address. A passkey registered from such a session would sign in
/// as that address everywhere.
#[tokio::test]
async fn passkeys_cannot_be_added_from_a_tenant_identity_provider_session() {
    let s = TestServer::new().await;
    let t = s.tenant().await;
    let victim = email("victim");
    let idp = format!("{}~okta", t.id);
    let b = s
        .browser_with_session(&victim, SessionPrincipal::Account, Some(&idp))
        .await;
    let register = json!({ "mode": "register" });
    b.post("/auth/passkey/options")
        .json(&register)
        .error(Code::FORBIDDEN, "passkey-not-allowed")
        .await;
    // A server-wide provider is configured by the operator and is trusted.
    let operator = s
        .browser_with_session(&victim, SessionPrincipal::Account, Some("env~oidc"))
        .await;
    operator
        .post("/auth/passkey/options")
        .json(&register)
        .status(Code::OK)
        .await;
}

#[tokio::test]
async fn passkey_challenges_are_single_use() {
    let s = TestServer::new().await;
    let b = s.signed_in_browser(&email("alice")).await;
    let register = json!({ "mode": "register" });
    let opt = b
        .post("/auth/passkey/options")
        .json(&register)
        .value_status(Code::OK)
        .await;
    let id = opt["challenge_id"].as_str().unwrap();
    // A bogus response uses up the challenge.
    let verify = json!({ "challenge_id": id, "id": "x" });
    b.post("/auth/passkey/verify")
        .json(&verify)
        .status(Code::BAD_REQUEST)
        .await;
    b.post("/auth/passkey/verify")
        .json(&verify)
        .error(Code::BAD_REQUEST, "invalid-challenge")
        .await;
}

#[tokio::test]
async fn unknown_authorization_request_is_not_found() {
    let s = TestServer::new().await;
    let b = s.signed_in_browser(&email("alice")).await;
    for id in ["oar_01ARZ3NDEKTSV4RRFFQ69G5FAV", "ABCD-EFGH", "nope"] {
        b.get(format!("/auth/requests/{id}"))
            .error(Code::NOT_FOUND, "request-not-found")
            .await;
    }
}
