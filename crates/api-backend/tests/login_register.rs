mod common;

use http::StatusCode;
use mttx_api::Registration;
use mttx_domain::{Email, SessionId, SessionPrincipal};

use common::*;

#[tokio::test]
async fn email_login_session_and_logout_flow() {
    let app = setup(Registration::Disabled, None, true, fixed_time()).await;
    let (status, headers, body) = get(&app, "/auth/session").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["account"], serde_json::Value::Null);
    let csrf_pair = set_cookie_pair(&headers, "mttx_csrf").expect("csrf cookie");
    let csrf = cookie_value(&csrf_pair);

    // CSRF is required for state-changing requests.
    let (status, _, body) = post_json(
        &app,
        "/auth/email/start",
        &[("cookie", &csrf_pair)],
        serde_json::json!({ "email": "alice@example.com" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(body.contains("csrf-failed"), "{body}");

    let before = app.mailer.len();
    let (status, _, body) = send(
        &app,
        "POST",
        "/auth/email/start",
        &[
            ("content-type", "application/json"),
            ("cookie", &csrf_pair),
            ("x-csrf-token", &csrf),
        ],
        Some(r#"{"email":"alice@example.com"}"#.to_owned()),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let start = json(&body);
    let login_id = start["login_id"].as_str().expect("login_id").to_owned();
    assert_eq!(
        start["expires_at"].as_str(),
        Some(fixed_time().add_minutes(10).to_string().as_str())
    );
    let code = app.mailer.wait_code(before).await;

    let verify_headers = [
        ("content-type", "application/json"),
        ("cookie", csrf_pair.as_str()),
        ("x-csrf-token", csrf.as_str()),
    ];
    let (status, _, body) = send(
        &app,
        "POST",
        "/auth/email/verify",
        &verify_headers,
        Some(format!(r#"{{"login_id":"{login_id}","code":"000000"}}"#)),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    let wrong = json(&body);
    assert_eq!(wrong["code"], "wrong-code");
    assert_eq!(wrong["attempts_left"], 4);

    let (status, headers, body) = send(
        &app,
        "POST",
        "/auth/email/verify",
        &verify_headers,
        Some(format!(r#"{{"login_id":"{login_id}","code":"{code}"}}"#)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let verification = json(&body);
    assert_eq!(verification["account"]["email"], "alice@example.com");
    let session_pair = set_cookie_pair(&headers, "mttx_session").expect("session cookie");
    assert!(session_pair.starts_with("mttx_session=ses_"));
    let session_id = SessionId::parse(cookie_value(&session_pair)).expect("session id");
    let session = app
        .state
        .depot
        .session_get(&session_id)
        .await
        .expect("session get")
        .expect("session row");
    assert_eq!(session.principal, SessionPrincipal::Account);
    assert_eq!(session.email, Email::parse("alice@example.com").unwrap());
    assert_eq!(session.expires_at, fixed_time().add_days(30));

    // The code is single-use.
    let (status, _, body) = send(
        &app,
        "POST",
        "/auth/email/verify",
        &verify_headers,
        Some(format!(r#"{{"login_id":"{login_id}","code":"{code}"}}"#)),
    )
    .await;
    assert_eq!(status, StatusCode::GONE, "{body}");
    assert!(body.contains("login-gone"), "{body}");

    let session_cookie = format!("{csrf_pair}; {session_pair}");
    let (status, _, body) = get_headers(
        &app,
        "/auth/session",
        &[("cookie", session_cookie.as_str())],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let me = json(&body);
    assert_eq!(me["account"]["email"], "alice@example.com");

    // Logout requires CSRF and revokes the session.
    let (status, _, body) = send(
        &app,
        "DELETE",
        "/auth/session",
        &[("cookie", session_cookie.as_str())],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, _, body) = send(
        &app,
        "DELETE",
        "/auth/session",
        &[
            ("cookie", session_cookie.as_str()),
            ("x-csrf-token", csrf.as_str()),
        ],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(
        app.state
            .depot
            .session_get(&session_id)
            .await
            .unwrap()
            .unwrap()
            .revoked_at,
        Some(fixed_time())
    );
    let (status, _, body) = get_headers(
        &app,
        "/auth/session",
        &[("cookie", session_cookie.as_str())],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["account"], serde_json::Value::Null);
}

#[tokio::test]
async fn email_code_expires_locks_out_and_resend_is_rate_limited() {
    let app = setup(Registration::Disabled, None, true, fixed_time()).await;
    let (csrf_pair, csrf) = csrf_headers(&app).await;
    let headers = [
        ("content-type", "application/json"),
        ("cookie", csrf_pair.as_str()),
        ("x-csrf-token", csrf.as_str()),
    ];

    let before = app.mailer.len();
    let (status, _, body) = send(
        &app,
        "POST",
        "/auth/email/start",
        &headers,
        Some(r#"{"email":"expired@example.com"}"#.to_owned()),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let login_id = json(&body)["login_id"].as_str().unwrap().to_owned();
    let code = app.mailer.wait_code(before).await;
    app.clock.advance_seconds(11 * 60);
    let (status, _, body) = send(
        &app,
        "POST",
        "/auth/email/verify",
        &headers,
        Some(format!(r#"{{"login_id":"{login_id}","code":"{code}"}}"#)),
    )
    .await;
    assert_eq!(status, StatusCode::GONE, "{body}");

    // Five wrong attempts exhaust the login.
    let before = app.mailer.len();
    let (status, _, body) = send(
        &app,
        "POST",
        "/auth/email/start",
        &headers,
        Some(r#"{"email":"lockout@example.com"}"#.to_owned()),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let login_id = json(&body)["login_id"].as_str().unwrap().to_owned();
    let code = app.mailer.wait_code(before).await;
    for expected_left in [4, 3, 2, 1, 0] {
        let (status, _, body) = send(
            &app,
            "POST",
            "/auth/email/verify",
            &headers,
            Some(format!(r#"{{"login_id":"{login_id}","code":"999999"}}"#)),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
        assert_eq!(json(&body)["attempts_left"], expected_left);
    }
    let (status, _, body) = send(
        &app,
        "POST",
        "/auth/email/verify",
        &headers,
        Some(format!(r#"{{"login_id":"{login_id}","code":"{code}"}}"#)),
    )
    .await;
    assert_eq!(status, StatusCode::GONE, "{body}");

    // Email start is rate limited per address and recovers after the window.
    for attempt in 0..5 {
        let (status, _, body) = send(
            &app,
            "POST",
            "/auth/email/start",
            &headers,
            Some(r#"{"email":"ratelimit@example.com"}"#.to_owned()),
        )
        .await;
        assert_eq!(status, StatusCode::ACCEPTED, "attempt {attempt}: {body}");
    }
    let (status, response_headers, body) = send(
        &app,
        "POST",
        "/auth/email/start",
        &headers,
        Some(r#"{"email":"ratelimit@example.com"}"#.to_owned()),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert!(header(&response_headers, "retry-after").is_some());
    assert!(body.contains("too-many-requests"), "{body}");
    app.clock.advance_seconds(60 * 60);
    let (status, _, body) = send(
        &app,
        "POST",
        "/auth/email/start",
        &headers,
        Some(r#"{"email":"ratelimit@example.com"}"#.to_owned()),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
}

#[tokio::test]
async fn email_login_disabled_and_passkey_boundaries() {
    let app = setup(Registration::Disabled, None, false, fixed_time()).await;
    let (csrf_pair, csrf) = csrf_headers(&app).await;
    let headers = [
        ("content-type", "application/json"),
        ("cookie", csrf_pair.as_str()),
        ("x-csrf-token", csrf.as_str()),
    ];
    let (status, _, body) = send(
        &app,
        "POST",
        "/auth/email/start",
        &headers,
        Some(r#"{"email":"alice@example.com"}"#.to_owned()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(body.contains("email-login-disabled"), "{body}");

    // Passkey login for an account without passkeys is rejected.
    let (status, _, body) = send(
        &app,
        "POST",
        "/auth/passkey/options",
        &headers,
        Some(r#"{"mode":"login","email":"alice@example.com"}"#.to_owned()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("no-passkeys"), "{body}");

    // Registration requires a browser session.
    let (status, _, body) = send(
        &app,
        "POST",
        "/auth/passkey/options",
        &headers,
        Some(r#"{"mode":"register"}"#.to_owned()),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert!(body.contains("not-signed-in"), "{body}");

    // Verify needs a known, unexpired challenge.
    let (status, _, body) = send(
        &app,
        "POST",
        "/auth/passkey/verify",
        &headers,
        Some(r#"{"challenge_id":"missing"}"#.to_owned()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("invalid-challenge"), "{body}");
}

#[tokio::test]
async fn tenant_registration_disabled_and_admin_modes() {
    let disabled = setup(Registration::Disabled, None, false, fixed_time()).await;
    let (status, _, body) = post_json(
        &disabled,
        "/api/v1/tenants",
        &[("authorization", "Bearer anything")],
        serde_json::json!({ "name": "Blocked", "owner_email": "owner@example.com" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(body.contains("registration-disabled"), "{body}");

    let admin = setup(
        Registration::Admin,
        Some("admin-secret"),
        false,
        fixed_time(),
    )
    .await;
    let bad_body = serde_json::json!({ "name": "Acme", "owner_email": null });
    let (status, _, body) = post_json(
        &admin,
        "/api/v1/tenants",
        &[("authorization", "Bearer wrong")],
        bad_body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert!(body.contains("invalid admin token"), "{body}");

    let (status, _, body) = post_json(
        &admin,
        "/api/v1/tenants",
        &[("authorization", "Bearer admin-secret")],
        bad_body,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.contains("missing-owner-email"), "{body}");

    let (status, _, body) = post_json(
        &admin,
        "/api/v1/tenants",
        &[("authorization", "Bearer admin-secret")],
        serde_json::json!({ "name": "  ", "owner_email": "owner@acme.example" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    let (status, _, body) = post_json(
        &admin,
        "/api/v1/tenants",
        &[("authorization", "Bearer admin-secret")],
        serde_json::json!({ "name": "Acme", "owner_email": "owner@acme.example" }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let created = json(&body);
    let tenant_id = created["tenant"]["id"].as_str().expect("tenant id");
    let grant = &created["owner_grant"];
    assert!(
        grant["access_token"]
            .as_str()
            .unwrap()
            .starts_with("mttx_at_")
    );
    assert!(
        grant["refresh_token"]
            .as_str()
            .unwrap()
            .starts_with("mttx_rt_")
    );
    assert_eq!(grant["token_type"], "Bearer");
    assert!(grant["scope"].as_str().unwrap().contains("tenants:write"));
    let access = grant["access_token"].as_str().unwrap();

    let (status, _, body) = get_headers(
        &admin,
        "/api/v1/me",
        &[("authorization", &format!("Bearer {access}"))],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["account"]["email"], "owner@acme.example");

    let (status, _, body) = get_headers(
        &admin,
        "/api/v1/tenants",
        &[("authorization", &format!("Bearer {access}"))],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["items"][0]["id"], tenant_id);
}

#[tokio::test]
async fn open_registration_scopes_tenants_to_their_owner() {
    let app = setup(Registration::Open, None, false, fixed_time()).await;
    let alice = insert_access_token(
        &app,
        "alice@example.com",
        "account:read tenants:read tenants:write",
    )
    .await;
    let bob = insert_access_token(
        &app,
        "bob@example.com",
        "account:read tenants:read tenants:write",
    )
    .await;

    let (status, _, body) = post_json(
        &app,
        "/api/v1/tenants",
        &[("authorization", &format!("Bearer {alice}"))],
        serde_json::json!({ "name": "Alice Co", "owner_email": null }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let created = json(&body);
    let tenant_id = created["tenant"]["id"].as_str().unwrap().to_owned();
    assert_eq!(created["owner_grant"], serde_json::Value::Null);

    let (status, _, body) = get_headers(
        &app,
        "/api/v1/tenants",
        &[("authorization", &format!("Bearer {alice}"))],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["items"].as_array().unwrap().len(), 1);

    let (status, _, body) = get_headers(
        &app,
        "/api/v1/tenants",
        &[("authorization", &format!("Bearer {bob}"))],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(json(&body)["items"].as_array().unwrap().is_empty());

    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant_id}"),
        &[("authorization", &format!("Bearer {bob}"))],
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(body.contains("tenant-not-found"), "{body}");
}

#[tokio::test]
async fn passkey_options_issue_challenges_and_verify_consumes_them() {
    let app = setup(Registration::Disabled, None, true, fixed_time()).await;
    let (cookie, csrf) = sign_in_email(&app, "alice@example.com").await;
    let headers = [("cookie", cookie.as_str()), ("x-csrf-token", csrf.as_str())];

    // Missing email is rejected for sign-in discovery.
    let (status, _, body) = post_json(
        &app,
        "/auth/passkey/options",
        &headers,
        serde_json::json!({ "mode": "login" }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("email-required"), "{body}");

    // A signed-in account can start passkey registration.
    let (status, response_headers, body) = post_json(
        &app,
        "/auth/passkey/options",
        &[("cookie", cookie.as_str()), ("x-csrf-token", csrf.as_str())],
        serde_json::json!({ "mode": "register" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(header(&response_headers, "cache-control"), Some("no-store"));
    let options = json(&body);
    let challenge_id = options["challenge_id"]
        .as_str()
        .expect("challenge id")
        .to_owned();
    assert!(!challenge_id.is_empty());
    assert_eq!(options["publicKey"]["rp"]["id"], "mattrax.test");
    assert_eq!(options["publicKey"]["rp"]["name"], "Mattrax");
    assert_eq!(options["publicKey"]["user"]["name"], "alice@example.com");
    assert!(options["publicKey"]["challenge"].is_string());

    // A malformed verification response consumes the challenge and fails.
    let (status, _, body) = post_json(
        &app,
        "/auth/passkey/verify",
        &headers,
        serde_json::json!({ "challenge_id": challenge_id }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body.contains("invalid passkey registration response"),
        "{body}"
    );
    let (status, _, body) = post_json(
        &app,
        "/auth/passkey/verify",
        &headers,
        serde_json::json!({ "challenge_id": challenge_id }),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("invalid-challenge"), "{body}");

    // Verification also requires a CSRF token pair before consuming a challenge.
    let (status, _, body) = post_json(
        &app,
        "/auth/passkey/verify",
        &[("cookie", cookie.as_str())],
        serde_json::json!({ "challenge_id": "missing" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(body.contains("csrf-failed"), "{body}");
}
