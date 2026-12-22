//! The OAuth authorization server: authorize, token, refresh, revoke, device
//! flow and dynamic client registration.

#![allow(clippy::unwrap_used)]

use mttx_api_backend::crypto::{TokenPrefix, format_token, hash_secret};
use mttx_depot::NewSession;
use mttx_domain::{SessionId, SessionKind, SessionPrincipal, Timestamp, TokenId};
use mttx_testkit::{
    IssuedTokens, OAuthClient, Pkce, StatusCode, TestResponseExt as _, TestServer, authorize_path,
    query_param,
};
use serde_json::{Value, json};

const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

fn email(tag: &str) -> mttx_domain::Email {
    mttx_domain::Email::parse(format!(
        "{tag}-{}@example.test",
        ulid::Ulid::generate().to_string().to_lowercase()
    ))
    .unwrap()
}

/// `GET /api/v1/me` with `token`, returning the status.
async fn me_status(server: &TestServer, token: &str) -> StatusCode {
    server.get("/api/v1/me").bearer(token).send().await.status
}

fn oauth_error(body: &Value) -> &str {
    body["error"].as_str().unwrap_or_default()
}

#[tokio::test]
async fn metadata_advertises_s256_pkce_and_only_grantable_scopes() {
    let server = TestServer::new().await;
    let metadata = server
        .get("/.well-known/oauth-authorization-server")
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();

    assert_eq!(metadata["issuer"], "http://mattrax.test");
    assert_eq!(
        metadata["code_challenge_methods_supported"],
        json!(["S256"])
    );
    assert_eq!(
        metadata["token_endpoint_auth_methods_supported"],
        json!(["none"])
    );
    let scopes: Vec<&str> = metadata["scopes_supported"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(scopes.contains(&"deployments:approve"));
    assert!(scopes.contains(&"offline_access"));
    assert!(!scopes.contains(&"files:read"), "files scopes are internal");
}

#[tokio::test]
async fn authorization_code_flow_issues_tokens_for_the_signed_in_account() {
    let server = TestServer::new().await;
    let alice = email("alice");
    let client = server
        .register_client("http://127.0.0.1:4321/callback")
        .await;
    let browser = server.signed_in_browser(&alice).await;

    let pkce = Pkce::generate();
    let request_id = server
        .authorize_request(&client, "account:read offline_access", &pkce)
        .await;
    let context = browser
        .get(format!("/auth/requests/{request_id}"))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(context["kind"], "consent");
    assert_eq!(context["client_source"], "dcr");
    assert_eq!(context["client_name"], "Third party");
    assert_eq!(context["signed_in"]["email"], alice.as_str());
    assert_eq!(context["state"], "xyz");

    let decision = browser
        .decide(&request_id, "approve")
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    let redirect_to = decision["redirect_to"].as_str().unwrap();
    assert!(redirect_to.starts_with("http://127.0.0.1:4321/callback?"));
    assert_eq!(query_param(redirect_to, "state").as_deref(), Some("xyz"));
    assert_eq!(
        query_param(redirect_to, "iss").as_deref(),
        Some("http://mattrax.test")
    );
    let code = query_param(redirect_to, "code").unwrap();

    let response = server
        .token_request(&[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("client_id", &client.client_id),
            ("redirect_uri", &client.redirect_uri),
            ("code_verifier", &pkce.verifier),
        ])
        .await;
    assert_eq!(response.header("cache-control"), Some("no-store"));
    let tokens = IssuedTokens::from_response(response);
    assert_eq!(tokens.scope, "account:read offline_access");
    assert!(tokens.refresh_token.is_some());

    let me = server
        .get("/api/v1/me")
        .bearer(&tokens.access_token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(me["account"]["email"], alice.as_str());
    assert_eq!(me["client_id"], client.client_id);
}

#[tokio::test]
async fn consent_request_is_single_use() {
    let server = TestServer::new().await;
    let browser = server.signed_in_browser(&email("alice")).await;
    let client = OAuthClient::cli();
    let request_id = server
        .authorize_request(&client, "account:read", &Pkce::generate())
        .await;

    browser
        .decide(&request_id, "approve")
        .await
        .assert_status(StatusCode::OK);
    browser
        .decide(&request_id, "approve")
        .await
        .assert_error(StatusCode::GONE, "request-expired");
    browser
        .get(format!("/auth/requests/{request_id}"))
        .send()
        .await
        .assert_error(StatusCode::GONE, "request-expired");
}

#[tokio::test]
async fn denying_consent_redirects_with_access_denied_and_state() {
    let server = TestServer::new().await;
    let browser = server.signed_in_browser(&email("alice")).await;
    let client = OAuthClient::cli();
    let request_id = server
        .authorize_request(&client, "account:read", &Pkce::generate())
        .await;

    let decision = browser
        .decide(&request_id, "deny")
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(decision["status"], "denied");
    let redirect_to = decision["redirect_to"].as_str().unwrap();
    assert_eq!(
        query_param(redirect_to, "error").as_deref(),
        Some("access_denied")
    );
    assert_eq!(query_param(redirect_to, "state").as_deref(), Some("xyz"));
    assert_eq!(query_param(redirect_to, "code"), None);
}

#[tokio::test]
async fn deciding_a_request_needs_a_session_and_csrf_token() {
    let server = TestServer::new().await;
    let client = OAuthClient::cli();
    let request_id = server
        .authorize_request(&client, "account:read", &Pkce::generate())
        .await;

    let anonymous = server.browser().await;
    anonymous
        .decide(&request_id, "approve")
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "not-signed-in");

    let browser = server.signed_in_browser(&email("alice")).await;
    server
        .post(format!("/auth/requests/{request_id}"))
        .header("cookie", browser.cookie_header())
        .json(json!({ "decision": "approve" }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "csrf-failed");
    server
        .post(format!("/auth/requests/{request_id}"))
        .header("cookie", browser.cookie_header())
        .header("x-csrf-token", "not-the-cookie")
        .json(json!({ "decision": "approve" }))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "csrf-failed");

    browser
        .decide(&request_id, "approve")
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn authorize_rejects_bad_client_or_redirect_without_redirecting() {
    let server = TestServer::new().await;
    let dcr = server.register_client("https://app.example/callback").await;
    let challenge = Pkce::generate().challenge;
    let cases = [
        OAuthClient {
            client_id: "no-such-client".to_owned(),
            redirect_uri: "https://app.example/callback".to_owned(),
        },
        OAuthClient {
            redirect_uri: "https://evil.example/callback".to_owned(),
            ..dcr.clone()
        },
        OAuthClient {
            redirect_uri: "https://app.example/callback/extra".to_owned(),
            ..dcr.clone()
        },
        OAuthClient {
            redirect_uri: "https://app.example/callback?x=1".to_owned(),
            ..dcr.clone()
        },
        // The CLI only uses loopback redirects to /callback.
        OAuthClient {
            client_id: "mttx-cli".to_owned(),
            redirect_uri: "http://127.0.0.1:4321/other".to_owned(),
        },
        OAuthClient {
            client_id: "mttx-cli".to_owned(),
            redirect_uri: "http://localhost.evil.example:4321/callback".to_owned(),
        },
        OAuthClient {
            client_id: "mttx-cli".to_owned(),
            redirect_uri: "https://127.0.0.1:4321/callback".to_owned(),
        },
        // The web client only redirects to the server's own callback.
        OAuthClient {
            client_id: "mttx-web".to_owned(),
            redirect_uri: "https://evil.example/oauth/callback".to_owned(),
        },
    ];
    for client in cases {
        let response = server
            .get(authorize_path(&client, "account:read", &challenge, &[]))
            .send()
            .await;
        assert_eq!(
            response.status,
            StatusCode::BAD_REQUEST,
            "{client:?}: {}",
            response.text()
        );
        assert_eq!(response.header("location"), None, "{client:?}");
    }
}

#[tokio::test]
async fn loopback_redirect_may_use_any_port() {
    let server = TestServer::new().await;
    let registered = server
        .register_client("http://127.0.0.1:4321/callback")
        .await;
    let other_port = OAuthClient {
        redirect_uri: "http://127.0.0.1:50123/callback".to_owned(),
        ..registered
    };
    let browser = server.signed_in_browser(&email("alice")).await;

    let code = browser.authorize(&other_port, "account:read").await;
    assert!(
        code.redirect_to
            .starts_with("http://127.0.0.1:50123/callback?")
    );
    IssuedTokens::from_response(server.exchange_code(&other_port, &code).await);
}

#[tokio::test]
async fn authorize_reports_request_errors_to_the_client_redirect() {
    let server = TestServer::new().await;
    let client = OAuthClient::cli();
    let challenge = Pkce::generate().challenge;
    let path = |scope: &str, challenge: &str, extra: &[(&str, &str)]| {
        authorize_path(&client, scope, challenge, extra)
    };
    let cases = [
        (
            path("account:read", &challenge, &[])
                .replace("response_type=code", "response_type=token"),
            "unsupported_response_type",
        ),
        (
            path("account:read", &challenge, &[])
                .replace("code_challenge_method=S256", "code_challenge_method=plain"),
            "invalid_request",
        ),
        (path("account:read", "too-short", &[]), "invalid_request"),
        (
            path("account:read no:such-scope", &challenge, &[]),
            "invalid_scope",
        ),
        (
            path("account:read", &challenge, &[("prompt", "bogus")]),
            "invalid_request",
        ),
    ];
    for (path, expected) in cases {
        let response = server
            .get(&path)
            .send()
            .await
            .assert_status(StatusCode::FOUND);
        let location = response.header("location").unwrap();
        assert!(
            location.starts_with("http://127.0.0.1:4321/callback?"),
            "{path} -> {location}"
        );
        assert_eq!(
            query_param(location, "error").as_deref(),
            Some(expected),
            "{path} -> {location}"
        );
        assert_eq!(query_param(location, "state").as_deref(), Some("xyz"));
    }
}

#[tokio::test]
async fn code_exchange_checks_verifier_client_and_redirect_uri() {
    let server = TestServer::new().await;
    let browser = server.signed_in_browser(&email("alice")).await;
    let client = OAuthClient::cli();
    let code = browser.authorize(&client, "account:read").await;

    let attempt = |client_id: &'static str, redirect_uri: &'static str, verifier: String| {
        let code = code.code.clone();
        let server = &server;
        async move {
            server
                .token_request(&[
                    ("grant_type", "authorization_code"),
                    ("code", &code),
                    ("client_id", client_id),
                    ("redirect_uri", redirect_uri),
                    ("code_verifier", &verifier),
                ])
                .await
        }
    };
    let callback = "http://127.0.0.1:4321/callback";
    for response in [
        attempt("mttx-cli", callback, "wrong-verifier".to_owned()).await,
        attempt("mttx-desktop", callback, code.pkce.verifier.clone()).await,
        attempt(
            "mttx-cli",
            "http://127.0.0.1:9999/callback",
            code.pkce.verifier.clone(),
        )
        .await,
    ] {
        let body = response.assert_status(StatusCode::BAD_REQUEST).json_value();
        assert_eq!(oauth_error(&body), "invalid_grant", "{body}");
    }

    let unknown = server
        .token_request(&[
            ("grant_type", "authorization_code"),
            ("code", "not-a-code"),
            ("client_id", "mttx-cli"),
            ("redirect_uri", callback),
            ("code_verifier", &code.pkce.verifier),
        ])
        .await
        .assert_status(StatusCode::BAD_REQUEST)
        .json_value();
    assert_eq!(oauth_error(&unknown), "invalid_grant");
}

#[tokio::test]
async fn replaying_a_code_fails_and_revokes_the_tokens_it_issued() {
    let server = TestServer::new().await;
    let browser = server.signed_in_browser(&email("alice")).await;
    let client = OAuthClient::cli();
    let code = browser
        .authorize(&client, "account:read offline_access")
        .await;
    let tokens = IssuedTokens::from_response(server.exchange_code(&client, &code).await);
    assert_eq!(
        me_status(&server, &tokens.access_token).await,
        StatusCode::OK
    );

    let replay = server
        .exchange_code(&client, &code)
        .await
        .assert_status(StatusCode::BAD_REQUEST)
        .json_value();
    assert_eq!(oauth_error(&replay), "invalid_grant");

    assert_eq!(
        me_status(&server, &tokens.access_token).await,
        StatusCode::UNAUTHORIZED
    );
    let refresh = server
        .refresh("mttx-cli", tokens.refresh_token.as_deref().unwrap())
        .await
        .assert_status(StatusCode::BAD_REQUEST)
        .json_value();
    assert_eq!(oauth_error(&refresh), "invalid_grant");
}

#[tokio::test]
async fn token_scopes_limit_api_access() {
    let server = TestServer::new().await;
    let tokens = server.oauth_tokens(&email("alice"), "account:read").await;
    assert_eq!(
        tokens.refresh_token, None,
        "no offline_access, no refresh token"
    );

    server
        .get("/api/v1/me")
        .bearer(&tokens.access_token)
        .send()
        .await
        .assert_status(StatusCode::OK);
    let denied = server
        .get("/api/v1/tenants")
        .bearer(&tokens.access_token)
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "insufficient-scope");
    assert!(
        denied
            .header("www-authenticate")
            .unwrap()
            .contains("Bearer")
    );
}

#[tokio::test]
async fn refresh_rotates_both_tokens_and_keeps_scopes() {
    let server = TestServer::new().await;
    let tokens = server
        .oauth_tokens(&email("alice"), "account:read offline_access")
        .await;

    let refreshed = IssuedTokens::from_response(
        server
            .refresh("mttx-cli", tokens.refresh_token.as_deref().unwrap())
            .await,
    );
    assert_ne!(refreshed.access_token, tokens.access_token);
    assert_ne!(refreshed.refresh_token, tokens.refresh_token);
    assert_eq!(refreshed.scope, "account:read offline_access");
    assert_eq!(
        me_status(&server, &refreshed.access_token).await,
        StatusCode::OK
    );

    IssuedTokens::from_response(
        server
            .refresh("mttx-cli", refreshed.refresh_token.as_deref().unwrap())
            .await,
    );
}

#[tokio::test]
async fn reusing_a_rotated_refresh_token_revokes_the_whole_session() {
    let server = TestServer::new().await;
    let tokens = server
        .oauth_tokens(&email("alice"), "account:read offline_access")
        .await;
    let first_refresh = tokens.refresh_token.clone().unwrap();
    let refreshed = IssuedTokens::from_response(server.refresh("mttx-cli", &first_refresh).await);

    let reuse = server
        .refresh("mttx-cli", &first_refresh)
        .await
        .assert_status(StatusCode::BAD_REQUEST)
        .json_value();
    assert_eq!(oauth_error(&reuse), "invalid_grant");

    let newer = server
        .refresh("mttx-cli", refreshed.refresh_token.as_deref().unwrap())
        .await
        .assert_status(StatusCode::BAD_REQUEST)
        .json_value();
    assert_eq!(oauth_error(&newer), "invalid_grant");
    assert_eq!(
        me_status(&server, &refreshed.access_token).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        me_status(&server, &tokens.access_token).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn refresh_rejects_another_client_and_the_wrong_token_kind() {
    let server = TestServer::new().await;
    let tokens = server
        .oauth_tokens(&email("alice"), "account:read offline_access")
        .await;
    let refresh_token = tokens.refresh_token.clone().unwrap();

    for (client_id, token) in [
        ("mttx-desktop", refresh_token.as_str()),
        ("mttx-cli", tokens.access_token.as_str()),
        ("mttx-cli", "mttx_rt_garbage"),
    ] {
        let body = server
            .refresh(client_id, token)
            .await
            .assert_status(StatusCode::BAD_REQUEST)
            .json_value();
        assert_eq!(oauth_error(&body), "invalid_grant", "{client_id} {token}");
    }

    // A refresh token is not a bearer credential.
    server
        .get("/api/v1/me")
        .bearer(&refresh_token)
        .send()
        .await
        .assert_status(StatusCode::UNAUTHORIZED);

    IssuedTokens::from_response(server.refresh("mttx-cli", &refresh_token).await);
}

#[tokio::test]
async fn revoking_an_access_token_ends_its_session() {
    let server = TestServer::new().await;
    let tokens = server
        .oauth_tokens(&email("alice"), "account:read offline_access")
        .await;

    server
        .post("/oauth/revoke")
        .form(&[("token", &tokens.access_token), ("client_id", "mttx-cli")])
        .send()
        .await
        .assert_status(StatusCode::OK);

    assert_eq!(
        me_status(&server, &tokens.access_token).await,
        StatusCode::UNAUTHORIZED
    );
    server
        .refresh("mttx-cli", tokens.refresh_token.as_deref().unwrap())
        .await
        .assert_status(StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn revoking_a_refresh_token_ends_its_session() {
    let server = TestServer::new().await;
    let tokens = server
        .oauth_tokens(&email("alice"), "account:read offline_access")
        .await;

    server
        .post("/oauth/revoke")
        .form(&[("token", tokens.refresh_token.as_deref().unwrap())])
        .send()
        .await
        .assert_status(StatusCode::OK);

    assert_eq!(
        me_status(&server, &tokens.access_token).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn revoke_ignores_unknown_tokens_and_other_clients_tokens() {
    let server = TestServer::new().await;
    let tokens = server.oauth_tokens(&email("alice"), "account:read").await;

    for token in ["garbage", "mttx_at_01ARZ3NDEKTSV4RRFFQ69G5FAV_nope"] {
        server
            .post("/oauth/revoke")
            .form(&[("token", token)])
            .send()
            .await
            .assert_status(StatusCode::OK);
    }
    server
        .post("/oauth/revoke")
        .form(&[
            ("token", &tokens.access_token),
            ("client_id", "mttx-desktop"),
        ])
        .send()
        .await
        .assert_status(StatusCode::OK);

    assert_eq!(
        me_status(&server, &tokens.access_token).await,
        StatusCode::OK
    );
}

async fn start_device_flow(server: &TestServer, client_id: &str, scope: &str) -> Value {
    server
        .post("/oauth/device_authorization")
        .form(&[("client_id", client_id), ("scope", scope)])
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value()
}

async fn poll_device(
    server: &TestServer,
    client_id: &str,
    device_code: &str,
) -> (StatusCode, Value) {
    let response = server
        .token_request(&[
            ("grant_type", DEVICE_GRANT),
            ("device_code", device_code),
            ("client_id", client_id),
        ])
        .await;
    (response.status, response.json_value())
}

#[tokio::test]
async fn device_flow_polls_until_approved_and_then_issues_tokens_once() {
    let server = TestServer::new().await;
    let alice = email("alice");
    let device = start_device_flow(&server, "mttx-cli", "account:read offline_access").await;
    let device_code = device["device_code"].as_str().unwrap();
    let user_code = device["user_code"].as_str().unwrap();
    assert_eq!(device["interval"], 5);
    assert_eq!(device["verification_uri"], "http://mattrax.test/device");
    assert_eq!(user_code.len(), 9, "XXXX-XXXX: {user_code}");

    let (status, body) = poll_device(&server, "mttx-cli", device_code).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(oauth_error(&body), "authorization_pending");
    let (_, body) = poll_device(&server, "mttx-cli", device_code).await;
    assert_eq!(oauth_error(&body), "slow_down");

    // People type the code in any case and without the dash.
    let browser = server.signed_in_browser(&alice).await;
    let typed = user_code.replace('-', "").to_lowercase();
    let context = browser
        .get(format!("/auth/requests/{typed}"))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(context["kind"], "device");
    assert_eq!(context["user_code"], user_code);
    browser
        .decide(&typed, "approve")
        .await
        .assert_status(StatusCode::OK);

    let (status, body) = poll_device(&server, "mttx-cli", device_code).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let access_token = body["access_token"].as_str().unwrap();
    assert!(body["refresh_token"].is_string());
    let me = server
        .get("/api/v1/me")
        .bearer(access_token)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(me["account"]["email"], alice.as_str());

    let (status, body) = poll_device(&server, "mttx-cli", device_code).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(oauth_error(&body), "invalid_grant");
}

#[tokio::test]
async fn denied_device_request_reports_access_denied() {
    let server = TestServer::new().await;
    let device = start_device_flow(&server, "mttx-cli", "account:read").await;
    let browser = server.signed_in_browser(&email("alice")).await;
    let decision = browser
        .decide(device["user_code"].as_str().unwrap(), "deny")
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(decision["redirect_to"], Value::Null);

    let (_, body) = poll_device(&server, "mttx-cli", device["device_code"].as_str().unwrap()).await;
    assert_eq!(oauth_error(&body), "access_denied");
}

#[tokio::test]
async fn a_used_device_code_looks_like_an_unknown_one() {
    let server = TestServer::new().await;
    let device = start_device_flow(&server, "mttx-cli", "account:read").await;
    let user_code = device["user_code"].as_str().unwrap();
    let browser = server.signed_in_browser(&email("alice")).await;
    let request_id = browser
        .get(format!("/auth/requests/{user_code}"))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    browser
        .decide(user_code, "approve")
        .await
        .assert_status(StatusCode::OK);

    browser
        .get(format!("/auth/requests/{user_code}"))
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "request-not-found");
    browser
        .decide(user_code, "deny")
        .await
        .assert_error(StatusCode::NOT_FOUND, "request-not-found");
    browser
        .get(format!("/auth/requests/{request_id}"))
        .send()
        .await
        .assert_error(StatusCode::GONE, "request-expired");
}

#[tokio::test]
async fn device_code_lookups_are_rate_limited_per_address() {
    let server = TestServer::new().await;
    let browser = server.signed_in_browser(&email("alice")).await;
    let lookup = |code: &str, ip: &'static str| {
        browser
            .get(format!("/auth/requests/{code}"))
            .header("x-forwarded-for", ip)
            .send()
    };
    for attempt in 0..15 {
        lookup(&format!("GUES-{attempt:04}"), "198.51.100.1")
            .await
            .assert_error(StatusCode::NOT_FOUND, "request-not-found");
        browser
            .post(format!("/auth/requests/GUES-{attempt:04}"))
            .header("x-forwarded-for", "198.51.100.1")
            .json(json!({ "decision": "approve" }))
            .send()
            .await
            .assert_error(StatusCode::NOT_FOUND, "request-not-found");
    }
    lookup("GUES-9999", "198.51.100.1")
        .await
        .assert_error(StatusCode::TOO_MANY_REQUESTS, "too-many-requests");
    lookup("oar_01ARZ3NDEKTSV4RRFFQ69G5FAV", "198.51.100.1")
        .await
        .assert_error(StatusCode::NOT_FOUND, "request-not-found");
    lookup("GUES-9999", "198.51.100.2")
        .await
        .assert_error(StatusCode::NOT_FOUND, "request-not-found");
}

#[tokio::test]
async fn device_code_only_works_for_the_client_that_requested_it() {
    let server = TestServer::new().await;
    let device = start_device_flow(&server, "mttx-cli", "account:read").await;
    let browser = server.signed_in_browser(&email("alice")).await;
    browser
        .decide(device["user_code"].as_str().unwrap(), "approve")
        .await
        .assert_status(StatusCode::OK);

    let device_code = device["device_code"].as_str().unwrap();
    let (status, body) = poll_device(&server, "mttx-desktop", device_code).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(oauth_error(&body), "invalid_grant");
    let (status, _) = poll_device(&server, "mttx-cli", device_code).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn device_authorization_rejects_unknown_clients_and_scopes() {
    let server = TestServer::new().await;
    for (client_id, scope, error) in [
        ("no-such-client", "account:read", "invalid_client"),
        ("mttx-cli", "account:read nope", "invalid_scope"),
        ("", "account:read", "invalid_request"),
    ] {
        let body = server
            .post("/oauth/device_authorization")
            .form(&[("client_id", client_id), ("scope", scope)])
            .send()
            .await
            .assert_status(StatusCode::BAD_REQUEST)
            .json_value();
        assert_eq!(oauth_error(&body), error, "{client_id} {scope}");
    }
}

#[tokio::test]
async fn token_endpoint_rejects_unknown_or_missing_grant_types() {
    let server = TestServer::new().await;
    let body = server
        .token_request(&[("grant_type", "password")])
        .await
        .assert_status(StatusCode::BAD_REQUEST)
        .json_value();
    assert_eq!(oauth_error(&body), "unsupported_grant_type");
    let body = server
        .token_request(&[("code", "x")])
        .await
        .assert_status(StatusCode::BAD_REQUEST)
        .json_value();
    assert_eq!(oauth_error(&body), "invalid_request");
    let body = server
        .post("/oauth/token")
        .header("content-type", "application/x-www-form-urlencoded")
        .body("grant_type=refresh_token&refresh_token=%zz")
        .send()
        .await
        .assert_status(StatusCode::BAD_REQUEST)
        .json_value();
    assert_eq!(oauth_error(&body), "invalid_request");
}

#[tokio::test]
async fn client_registration_accepts_public_clients_only() {
    let server = TestServer::new().await;
    let register = |body: Value| {
        let server = &server;
        async move {
            // A fresh address each time keeps clear of the rate limit.
            server
                .post("/oauth/register")
                .header("x-forwarded-for", ulid::Ulid::generate().to_string())
                .json(&body)
                .send()
                .await
        }
    };

    let created = register(json!({
        "redirect_uris": ["https://app.example/cb", "https://app.example/cb", "com.example.app:/cb"],
    }))
    .await
    .assert_status(StatusCode::CREATED)
    .json_value();
    assert_eq!(created["client_name"], "OAuth client");
    assert_eq!(created["token_endpoint_auth_method"], "none");
    assert_eq!(
        created["redirect_uris"],
        json!(["https://app.example/cb", "com.example.app:/cb"]),
        "duplicates are dropped"
    );

    for (body, error) in [
        (
            json!({ "redirect_uris": ["https://app.example/cb"], "client_secret": "s" }),
            "invalid_client_metadata",
        ),
        (
            json!({ "redirect_uris": ["https://app.example/cb"], "token_endpoint_auth_method": "client_secret_basic" }),
            "invalid_client_metadata",
        ),
        (
            json!({ "redirect_uris": ["https://app.example/cb"], "grant_types": ["client_credentials"] }),
            "invalid_client_metadata",
        ),
        (
            json!({ "redirect_uris": ["https://app.example/cb"], "response_types": ["token"] }),
            "invalid_client_metadata",
        ),
        (json!({ "redirect_uris": [] }), "invalid_redirect_uri"),
        (json!({}), "invalid_redirect_uri"),
        (
            json!({ "redirect_uris": ["http://app.example/cb"] }),
            "invalid_redirect_uri",
        ),
        (
            json!({ "redirect_uris": ["https://app.example/cb#frag"] }),
            "invalid_redirect_uri",
        ),
        (
            json!({ "redirect_uris": ["https://user:pw@app.example/cb"] }),
            "invalid_redirect_uri",
        ),
        (
            json!({ "redirect_uris": ["javascript:alert(1)//"] }),
            "invalid_redirect_uri",
        ),
        (
            json!({ "redirect_uris": ["JavaScript:alert(1)//"] }),
            "invalid_redirect_uri",
        ),
        (
            json!({ "redirect_uris": ["data:text/html,hi"] }),
            "invalid_redirect_uri",
        ),
        (
            json!({ "redirect_uris": ["vbscript:msgbox"] }),
            "invalid_redirect_uri",
        ),
        (
            json!({ "redirect_uris": ["file:///etc/passwd"] }),
            "invalid_redirect_uri",
        ),
        (json!(["https://app.example/cb"]), "invalid_client_metadata"),
    ] {
        let response = register(body.clone()).await;
        assert_eq!(
            response.status,
            StatusCode::BAD_REQUEST,
            "{body}: {}",
            response.text()
        );
        assert_eq!(oauth_error(&response.json_value()), error, "{body}");
    }
}

#[tokio::test]
async fn client_registration_is_rate_limited_per_address() {
    let server = TestServer::new().await;
    let register = |ip: &'static str| {
        let server = &server;
        async move {
            server
                .post("/oauth/register")
                .header("x-forwarded-for", ip)
                .json(json!({ "redirect_uris": ["https://app.example/cb"] }))
                .send()
                .await
        }
    };
    for _ in 0..10 {
        register("203.0.113.1")
            .await
            .assert_status(StatusCode::CREATED);
    }
    let limited = register("203.0.113.1")
        .await
        .assert_status(StatusCode::TOO_MANY_REQUESTS);
    assert!(limited.header("retry-after").is_some());
    register("203.0.113.2")
        .await
        .assert_status(StatusCode::CREATED);
}

#[tokio::test]
async fn unknown_scopes_on_a_stored_grant_are_ignored() {
    let server = TestServer::new().await;
    let alice = email("alice");
    let token_id = TokenId::generate();
    let now = Timestamp::now();
    server
        .depot()
        .session_create(NewSession {
            email: alice.clone(),
            session_id: SessionId::generate(),
            kind: SessionKind::OAuth,
            principal: SessionPrincipal::Account,
            client_id: "mttx-cli".to_owned(),
            scopes: "account:read retired:scope".to_owned(),
            idp: None,
            refresh_id: None,
            refresh_secret_sha256: None,
            access_id: Some(token_id.clone()),
            access_secret_sha256: Some(hash_secret("secret")),
            created_at: now,
            session_expires_at: now.add_days(1),
            access_expires_at: Some(now.add_minutes(60)),
        })
        .await
        .unwrap();

    let me = server
        .get("/api/v1/me")
        .bearer(&format_token(TokenPrefix::Access, &token_id, "secret"))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(me["scopes"], json!(["account:read"]));
}
