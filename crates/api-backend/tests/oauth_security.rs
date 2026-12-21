#![allow(clippy::unwrap_used)]

mod common;

use http::StatusCode;
use mttx_api::Registration;
use serde_json::{Value, json};
use url::Url;

use common::*;

async fn register(app: &TestApp, body: Value) -> (StatusCode, Value) {
    let (status, _, response) = post_json(app, "/oauth/register", &[], body).await;
    (status, json(&response))
}

async fn register_client(app: &TestApp, redirect_uri: &str) -> String {
    let (status, body) = register(
        app,
        json!({
            "client_name": "Test client",
            "redirect_uris": [redirect_uri]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["client_id"].as_str().expect("client_id").to_owned()
}

fn encode_pairs(pairs: &[(&str, &str)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in pairs {
        serializer.append_pair(key, value);
    }
    serializer.finish()
}

fn authorize_path(pairs: &[(&str, &str)]) -> String {
    format!("/oauth/authorize?{}", encode_pairs(pairs))
}

fn code_form(code: &str, redirect_uri: &str, client_id: &str, verifier: &str) -> String {
    encode_pairs(&[
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("client_id", client_id),
        ("code_verifier", verifier),
    ])
}

async fn obtain_code(
    app: &TestApp,
    cookie: &str,
    csrf: &str,
    client_id: &str,
    redirect_uri: &str,
    verifier: &str,
) -> String {
    let challenge = pkce(verifier);
    let path = authorize_path(&[
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", redirect_uri),
        ("scope", "account:read offline_access"),
        ("state", "xyz"),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
    ]);
    let (status, headers, body) = get(app, &path).await;
    assert_eq!(status, StatusCode::FOUND, "{body}");
    let location = header(&headers, "location").expect("consent redirect");
    let consent = Url::parse(&format!("http://mattrax.test{location}")).expect("consent url");
    let request_id = consent
        .query_pairs()
        .find(|(key, _)| key == "request")
        .map(|(_, value)| value.into_owned())
        .expect("request id");
    let (status, _, body) = post_json(
        app,
        &format!("/auth/requests/{request_id}"),
        &[("cookie", cookie), ("x-csrf-token", csrf)],
        json!({ "decision": "approve" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let redirect_to = json(&body)["redirect_to"]
        .as_str()
        .expect("redirect_to")
        .to_owned();
    Url::parse(&redirect_to)
        .expect("redirect url")
        .query_pairs()
        .find(|(key, _)| key == "code")
        .map(|(_, value)| value.into_owned())
        .expect("authorization code")
}

async fn exchange_code(
    app: &TestApp,
    code: &str,
    redirect_uri: &str,
    client_id: &str,
    verifier: &str,
) -> (StatusCode, Value) {
    let (status, _, body) = form(
        app,
        "/oauth/token",
        code_form(code, redirect_uri, client_id, verifier),
    )
    .await;
    (status, json(&body))
}

#[tokio::test]
async fn oauth_registration_validates_metadata_and_rate_limits() {
    let app = setup(Registration::Disabled, None, false, fixed_time()).await;
    let redirect = "http://127.0.0.1:4321/callback";

    for (label, body) in [
        (
            "confidential secret",
            json!({ "redirect_uris": [redirect], "client_secret": "secret" }),
        ),
        (
            "jwks",
            json!({ "redirect_uris": [redirect], "jwks_uri": "https://example.test/jwks" }),
        ),
        (
            "auth method",
            json!({
                "redirect_uris": [redirect],
                "token_endpoint_auth_method": "client_secret_basic"
            }),
        ),
        (
            "grant type",
            json!({ "redirect_uris": [redirect], "grant_types": ["client_credentials"] }),
        ),
        (
            "response type",
            json!({ "redirect_uris": [redirect], "response_types": ["token"] }),
        ),
        ("missing redirect", json!({ "client_name": "No redirect" })),
        (
            "non-loopback http",
            json!({ "redirect_uris": ["http://example.com/callback"] }),
        ),
        (
            "fragment",
            json!({ "redirect_uris": ["https://example.com/callback#fragment"] }),
        ),
    ] {
        let (status, response) = register(&app, body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{label}: {response}");
        let expected = if matches!(label, "missing redirect" | "non-loopback http" | "fragment") {
            "invalid_redirect_uri"
        } else {
            "invalid_client_metadata"
        };
        assert_eq!(response["error"], expected, "{label}: {response}");
    }

    let (status, response) = register(
        &app,
        json!({ "client_name": "Native", "redirect_uris": ["myapp://callback"] }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{response}");
    assert!(response["client_id"].as_str().unwrap().starts_with("dcr_"));
    assert_eq!(response["token_endpoint_auth_method"], "none");
    assert!(
        response["redirect_uris"]
            .as_array()
            .unwrap()
            .contains(&json!("myapp://callback"))
    );

    let (status, response) = register(&app, json!({ "redirect_uris": [redirect] })).await;
    assert_eq!(status, StatusCode::CREATED, "{response}");

    let (status, headers, body) = post_json(
        &app,
        "/oauth/register",
        &[],
        json!({ "redirect_uris": [redirect] }),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");
    assert!(header(&headers, "retry-after").is_some());
}

#[tokio::test]
async fn oauth_authorize_validates_requests_and_denial_is_terminal() {
    let app = setup(Registration::Disabled, None, true, fixed_time()).await;
    let client_id = register_client(&app, "http://127.0.0.1:4321/callback").await;
    let (cookie, csrf) = sign_in_email(&app, "alice@example.com").await;
    let redirect_uri = "http://127.0.0.1:4321/callback";
    let verifier = "a-very-long-pkce-verifier-for-oauth-security-tests-123456";
    let challenge = pkce(verifier);

    let valid_pairs = [
        ("response_type", "code"),
        ("client_id", client_id.as_str()),
        ("redirect_uri", redirect_uri),
        ("scope", "account:read"),
        ("state", "xyz"),
        ("code_challenge", challenge.as_str()),
        ("code_challenge_method", "S256"),
    ];

    let (status, _, body) = get(
        &app,
        &authorize_path(&[
            ("response_type", "code"),
            ("client_id", "missing-client"),
            ("redirect_uri", redirect_uri),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(json(&body)["error"], "invalid_client");

    let (status, _, body) = get(
        &app,
        &authorize_path(&[
            ("response_type", "code"),
            ("client_id", &client_id),
            ("redirect_uri", "http://127.0.0.1:9999/other"),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");

    // Native loopback redirects may use any port with the registered path.
    let (status, headers, body) = get(
        &app,
        &authorize_path(&[
            ("response_type", "code"),
            ("client_id", &client_id),
            ("redirect_uri", "http://127.0.0.1:9999/callback"),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::FOUND, "{body}");
    assert!(
        header(&headers, "location")
            .unwrap()
            .starts_with("/consent?request=")
    );

    let error_redirect = |location: &str| {
        Url::parse(location)
            .expect("redirect URL")
            .query_pairs()
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect::<std::collections::HashMap<_, _>>()
    };

    let (status, headers, body) = get(
        &app,
        &authorize_path(&[
            ("response_type", "token"),
            ("client_id", &client_id),
            ("redirect_uri", redirect_uri),
            ("scope", "account:read"),
            ("state", "xyz"),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::FOUND, "{body}");
    let query = error_redirect(header(&headers, "location").unwrap());
    assert_eq!(
        query.get("error").map(String::as_str),
        Some("unsupported_response_type")
    );
    assert_eq!(query.get("state").map(String::as_str), Some("xyz"));
    assert_eq!(
        query.get("iss").map(String::as_str),
        Some("http://mattrax.test")
    );

    let (status, headers, _) = get(
        &app,
        &authorize_path(&[
            ("response_type", "code"),
            ("client_id", &client_id),
            ("redirect_uri", redirect_uri),
            ("code_challenge", &challenge),
            ("code_challenge_method", "plain"),
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::FOUND);
    assert_eq!(
        error_redirect(header(&headers, "location").unwrap())
            .get("error")
            .map(String::as_str),
        Some("invalid_request")
    );

    let (status, headers, _) = get(
        &app,
        &authorize_path(&[
            ("response_type", "code"),
            ("client_id", &client_id),
            ("redirect_uri", redirect_uri),
            ("code_challenge", "short"),
            ("code_challenge_method", "S256"),
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::FOUND);
    assert_eq!(
        error_redirect(header(&headers, "location").unwrap())
            .get("error")
            .map(String::as_str),
        Some("invalid_request")
    );

    let (status, headers, _) = get(
        &app,
        &authorize_path(&[
            ("response_type", "code"),
            ("client_id", &client_id),
            ("redirect_uri", redirect_uri),
            ("scope", "not:a:scope"),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::FOUND);
    assert_eq!(
        error_redirect(header(&headers, "location").unwrap())
            .get("error")
            .map(String::as_str),
        Some("invalid_scope")
    );

    let (status, headers, _) = get(
        &app,
        &authorize_path(&[
            ("response_type", "code"),
            ("client_id", &client_id),
            ("redirect_uri", redirect_uri),
            ("scope", "account:read"),
            ("prompt", "unknown"),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::FOUND);
    assert_eq!(
        error_redirect(header(&headers, "location").unwrap())
            .get("error")
            .map(String::as_str),
        Some("invalid_request")
    );

    let mut pairs = valid_pairs.to_vec();
    pairs.push(("login_hint", "alice@example.com"));
    let (status, headers, body) = get(&app, &authorize_path(&pairs)).await;
    assert_eq!(status, StatusCode::FOUND, "{body}");
    let location = header(&headers, "location").unwrap();
    let consent = Url::parse(&format!("http://mattrax.test{location}")).unwrap();
    let query = consent
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect::<std::collections::HashMap<_, _>>();
    let request_id = query.get("request").expect("request id").to_owned();
    assert_eq!(
        query.get("login_hint").map(String::as_str),
        Some("alice@example.com")
    );

    let (status, _, body) = get_headers(
        &app,
        &format!("/auth/requests/{request_id}"),
        &[("cookie", &cookie)],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let context = json(&body);
    assert_eq!(context["client_name"], "Test client");
    assert_eq!(context["kind"], "consent");
    assert_eq!(context["signed_in"]["email"], "alice@example.com");
    assert_eq!(context["redirect_uri"], "http://127.0.0.1:4321/callback");
    assert_eq!(context["scopes"][0]["name"], "account:read");

    let (status, _, body) = post_json(
        &app,
        &format!("/auth/requests/{request_id}"),
        &[("cookie", &cookie)],
        json!({ "decision": "deny" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(body.contains("csrf-failed"), "{body}");

    let (status, _, body) = post_json(
        &app,
        &format!("/auth/requests/{request_id}"),
        &[("cookie", &cookie), ("x-csrf-token", &csrf)],
        json!({ "decision": "deny" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let decision = json(&body);
    assert_eq!(decision["status"], "denied");
    let redirect_to = decision["redirect_to"].as_str().expect("redirect_to");
    let denied = error_redirect(redirect_to);
    assert_eq!(
        denied.get("error").map(String::as_str),
        Some("access_denied")
    );
    assert_eq!(denied.get("state").map(String::as_str), Some("xyz"));
    assert_eq!(
        denied.get("iss").map(String::as_str),
        Some("http://mattrax.test")
    );

    let (status, _, body) = get_headers(
        &app,
        &format!("/auth/requests/{request_id}"),
        &[("cookie", &cookie)],
    )
    .await;
    assert_eq!(status, StatusCode::GONE, "{body}");
    let (status, _, body) = post_json(
        &app,
        &format!("/auth/requests/{request_id}"),
        &[("cookie", &cookie), ("x-csrf-token", &csrf)],
        json!({ "decision": "approve" }),
    )
    .await;
    assert_eq!(status, StatusCode::GONE, "{body}");
}

#[tokio::test]
async fn oauth_code_exchange_checks_binding_expiry_and_replay() {
    let app = setup(Registration::Disabled, None, true, fixed_time()).await;
    let redirect_uri = "http://127.0.0.1:4321/callback";
    let client_id = register_client(&app, redirect_uri).await;
    let (cookie, csrf) = sign_in_email(&app, "alice@example.com").await;
    let verifier = "another-long-pkce-verifier-for-binding-tests-123456789";

    let code = obtain_code(&app, &cookie, &csrf, &client_id, redirect_uri, verifier).await;

    let (status, error) =
        exchange_code(&app, &code, redirect_uri, &client_id, "wrong-verifier").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert_eq!(error["error"], "invalid_grant");
    assert_eq!(error["error_description"], "PKCE verification failed");

    let (status, error) = exchange_code(&app, &code, redirect_uri, "wrong-client", verifier).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert_eq!(error["error"], "invalid_grant");

    let (status, error) = exchange_code(
        &app,
        &code,
        "http://127.0.0.1:9999/callback",
        &client_id,
        verifier,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert_eq!(error["error"], "invalid_grant");

    let (status, tokens) = exchange_code(&app, &code, redirect_uri, &client_id, verifier).await;
    assert_eq!(status, StatusCode::OK, "{tokens}");
    let access_token = tokens["access_token"].as_str().expect("access token");
    let refresh_token = tokens["refresh_token"].as_str().expect("refresh token");
    assert!(access_token.starts_with("mttx_at_"));
    assert!(refresh_token.starts_with("mttx_rt_"));

    let (status, _, body) = get_headers(
        &app,
        "/api/v1/me",
        &[("authorization", &format!("Bearer {access_token}"))],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["account"]["email"], "alice@example.com");

    // Replaying the code revokes the session it issued.
    let (status, error) = exchange_code(&app, &code, redirect_uri, &client_id, verifier).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert_eq!(error["error"], "invalid_grant");
    let (status, _, body) = get_headers(
        &app,
        "/api/v1/me",
        &[("authorization", &format!("Bearer {access_token}"))],
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");

    // A fresh code expires after its short lifetime.
    let expiring = obtain_code(&app, &cookie, &csrf, &client_id, redirect_uri, verifier).await;
    app.clock.advance_seconds(61);
    let (status, error) = exchange_code(&app, &expiring, redirect_uri, &client_id, verifier).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    assert_eq!(error["error"], "invalid_grant");
    assert_eq!(error["error_description"], "authorization code has expired");
}

#[tokio::test]
async fn oauth_token_revocation_is_client_scoped_and_logs_out() {
    let app = setup(Registration::Disabled, None, true, fixed_time()).await;
    let redirect_uri = "http://127.0.0.1:4321/callback";
    let client_id = register_client(&app, redirect_uri).await;
    let (cookie, csrf) = sign_in_email(&app, "alice@example.com").await;
    let verifier = "revocation-test-pkce-verifier-12345678901234567890";
    let code = obtain_code(&app, &cookie, &csrf, &client_id, redirect_uri, verifier).await;
    let (status, tokens) = exchange_code(&app, &code, redirect_uri, &client_id, verifier).await;
    assert_eq!(status, StatusCode::OK, "{tokens}");
    let access_token = tokens["access_token"].as_str().unwrap();
    let refresh_token = tokens["refresh_token"].as_str().unwrap();

    // Unknown tokens return 200 with no body.
    let (status, headers, body) = form(
        &app,
        "/oauth/revoke",
        encode_pairs(&[("token", "not-a-token"), ("client_id", &client_id)]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(header(&headers, "cache-control"), Some("no-store"));
    assert!(body.is_empty());

    // Another client cannot revoke the token.
    let (status, _, body) = form(
        &app,
        "/oauth/revoke",
        encode_pairs(&[("token", access_token), ("client_id", "wrong-client")]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = get_headers(
        &app,
        "/api/v1/me",
        &[("authorization", &format!("Bearer {access_token}"))],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The owning client revokes the session for both token types.
    let (status, headers, body) = form(
        &app,
        "/oauth/revoke",
        encode_pairs(&[("token", access_token), ("client_id", &client_id)]),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(header(&headers, "cache-control"), Some("no-store"));
    let (status, _, _) = get_headers(
        &app,
        "/api/v1/me",
        &[("authorization", &format!("Bearer {access_token}"))],
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, body) = form(
        &app,
        "/oauth/token",
        encode_pairs(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", &client_id),
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("invalid_grant"), "{body}");
}

#[tokio::test]
async fn oauth_device_flow_checks_client_scope_polling_and_expiry() {
    let app = setup(Registration::Disabled, None, false, fixed_time()).await;

    let (status, _, body) = form(&app, "/oauth/device_authorization", "client_id=unknown").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(json(&body)["error"], "invalid_client");

    let (status, _, body) = form(
        &app,
        "/oauth/device_authorization",
        "client_id=mttx-cli&scope=not-a-scope",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(json(&body)["error"], "invalid_scope");

    let (status, _, body) = form(
        &app,
        "/oauth/device_authorization",
        "client_id=mttx-cli&scope=account%3Aread+offline_access",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let device = json(&body);
    let device_code = device["device_code"].as_str().unwrap().to_owned();
    let user_code = device["user_code"].as_str().unwrap().to_owned();
    assert_eq!(device["expires_in"], 600);
    assert_eq!(device["interval"], 5);
    assert_eq!(user_code.len(), 9);
    assert_eq!(user_code.chars().nth(4), Some('-'));
    assert!(
        device["verification_uri_complete"]
            .as_str()
            .unwrap()
            .contains("user_code=")
    );

    let grant = "urn:ietf:params:oauth:grant-type:device_code";
    let (status, _, body) = form(
        &app,
        "/oauth/token",
        encode_pairs(&[
            ("grant_type", grant),
            ("device_code", &device_code),
            ("client_id", "wrong-client"),
        ]),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(json(&body)["error"], "invalid_grant");

    let poll = encode_pairs(&[
        ("grant_type", grant),
        ("device_code", &device_code),
        ("client_id", "mttx-cli"),
    ]);
    let (status, _, body) = form(&app, "/oauth/token", poll.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(json(&body)["error"], "authorization_pending");

    let (status, _, body) = form(&app, "/oauth/token", poll.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(json(&body)["error"], "slow_down");

    app.clock.advance_seconds(5);
    let (status, _, body) = form(&app, "/oauth/token", poll.clone()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(json(&body)["error"], "authorization_pending");

    app.clock.advance_seconds(11 * 60);
    let (status, _, body) = form(&app, "/oauth/token", poll).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(json(&body)["error"], "expired_token");
}
