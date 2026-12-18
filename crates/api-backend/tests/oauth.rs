//! The OAuth authorization server: authorize, token, refresh, revoke, device
//! flow and dynamic client registration.

#![allow(clippy::unwrap_used)]

use mttx_api_backend::crypto::{TokenPrefix, format_token, hash_secret};
use mttx_depot::NewSession;
use mttx_domain::{Email, SessionId, SessionKind, SessionPrincipal, Timestamp, TokenId};
use mttx_testkit::{
    IssuedTokens, OAuthClient, Pkce, StatusCode as Code, TestResponse, TestServer, authorize_path,
    basic_session, query_param, unique_email,
};
use serde_json::{Value, json};

const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

fn email(tag: &str) -> Email {
    unique_email(tag)
}

async fn me_status(s: &TestServer, token: &str) -> Code {
    s.get("/api/v1/me").bearer(token).send().await.status
}

fn oauth_error(res: &Value) -> &str {
    res["error"].as_str().unwrap_or_default()
}

fn c(client_id: &str, redirect_uri: &str) -> OAuthClient {
    OAuthClient {
        client_id: client_id.to_owned(),
        redirect_uri: redirect_uri.to_owned(),
    }
}

async fn register_client(s: &TestServer, res: Value) -> TestResponse {
    // A fresh address each time keeps clear of the rate limit.
    s.post("/oauth/register")
        .header("x-forwarded-for", ulid::Ulid::generate().to_string())
        .json(&res)
        .send()
        .await
}

async fn expect_registration_error(s: &TestServer, res: Value, error: &str) {
    let r = register_client(s, res.clone()).await;
    assert_eq!(r.status, Code::BAD_REQUEST, "{res}: {}", r.text());
    assert_eq!(oauth_error(&r.json_value()), error, "{res}");
}

async fn token_error(s: &TestServer, fields: &[(&str, &str)]) -> String {
    let res = s
        .token_request(fields)
        .await
        .assert_status(Code::BAD_REQUEST)
        .json_value();
    oauth_error(&res).to_owned()
}

async fn refresh_error(s: &TestServer, client_id: &str, token: &str) {
    let res = s
        .refresh(client_id, token)
        .await
        .assert_status(Code::BAD_REQUEST)
        .json_value();
    assert_eq!(oauth_error(&res), "invalid_grant");
}

#[tokio::test]
async fn metadata_advertises_s256_pkce_and_only_grantable_scopes() {
    let s = TestServer::new().await;
    let metadata = s
        .get("/.well-known/oauth-authorization-server")
        .value_status(Code::OK)
        .await;
    assert_eq!(metadata["issuer"], "http://mattrax.test");
    assert!(metadata["code_challenge_methods_supported"] == json!(["S256"]));
    assert!(metadata["token_endpoint_auth_methods_supported"] == json!(["none"]));
    let scopes: Vec<&str> = metadata["scopes_supported"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(scopes.contains(&"deployments:approve") && scopes.contains(&"offline_access"));
    assert!(!scopes.contains(&"files:read"), "files scopes are internal");
}

#[tokio::test]
async fn authorization_code_flow_issues_tokens_for_the_signed_in_account() {
    let s = TestServer::new().await;
    let alice = email("alice");
    let c = s.register_client("http://127.0.0.1:4321/callback").await;
    let b = s.signed_in_browser(&alice).await;
    let pkce = Pkce::generate();
    let rid = s
        .authorize_request(&c, "account:read offline_access", &pkce)
        .await;
    let ctx = b
        .get(format!("/auth/requests/{rid}"))
        .value_status(Code::OK)
        .await;
    assert_eq!(ctx["kind"], "consent");
    assert_eq!(ctx["client_source"], "dcr");
    assert_eq!(ctx["client_name"], "Third party");
    assert_eq!(ctx["signed_in"]["email"], alice.as_str());
    assert_eq!(ctx["state"], "xyz");

    let dec = b.decide(&rid, "approve").await.ok().json_value();
    let redir = dec["redirect_to"].as_str().unwrap();
    assert!(redir.starts_with("http://127.0.0.1:4321/callback?"));
    assert_eq!(query_param(redir, "state").as_deref(), Some("xyz"));
    let r2 = query_param(redir, "iss");
    assert_eq!(r2.as_deref(), Some("http://mattrax.test"));
    let code = query_param(redir, "code").unwrap();

    let r = s
        .token_request(&[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("client_id", &c.client_id),
            ("redirect_uri", &c.redirect_uri),
            ("code_verifier", &pkce.verifier),
        ])
        .await;
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let t = IssuedTokens::from_response(r);
    assert_eq!(t.scope, "account:read offline_access");
    assert!(t.refresh_token.is_some());

    let me = s
        .get("/api/v1/me")
        .bearer(&t.access_token)
        .value_status(Code::OK)
        .await;
    assert_eq!(me["account"]["email"], alice.as_str());
    assert_eq!(me["client_id"], c.client_id);
}

#[tokio::test]
async fn consent_request_is_single_use() {
    let s = TestServer::new().await;
    let b = s.signed_in_browser(&email("alice")).await;
    let rid = s
        .authorize_request(&OAuthClient::cli(), "account:read", &Pkce::generate())
        .await;
    b.decide(&rid, "approve").await.ok();
    b.decide(&rid, "approve")
        .await
        .assert_error(Code::GONE, "request-expired");
    b.get(format!("/auth/requests/{rid}"))
        .error(Code::GONE, "request-expired")
        .await;
}

#[tokio::test]
async fn denying_consent_redirects_with_access_denied_and_state() {
    let s = TestServer::new().await;
    let b = s.signed_in_browser(&email("alice")).await;
    let rid = s
        .authorize_request(&OAuthClient::cli(), "account:read", &Pkce::generate())
        .await;
    let dec = b.decide(&rid, "deny").await.ok().json_value();
    assert_eq!(dec["status"], "denied");
    let redir = dec["redirect_to"].as_str().unwrap();
    let r3 = query_param(redir, "error");
    assert_eq!(r3.as_deref(), Some("access_denied"));
    assert_eq!(query_param(redir, "state").as_deref(), Some("xyz"));
    assert_eq!(query_param(redir, "code"), None);
}

#[tokio::test]
async fn deciding_a_request_needs_a_session_and_csrf_token() {
    let s = TestServer::new().await;
    let rid = s
        .authorize_request(&OAuthClient::cli(), "account:read", &Pkce::generate())
        .await;
    let anonymous = s.browser().await;
    anonymous
        .decide(&rid, "approve")
        .await
        .assert_error(Code::UNAUTHORIZED, "not-signed-in");

    let b = s.signed_in_browser(&email("alice")).await;
    let path = format!("/auth/requests/{rid}");
    for csrf in [None, Some("not-the-cookie")] {
        let mut request = s.post(&path).header("cookie", b.cookie_header());
        if let Some(csrf) = csrf {
            request = request.header("x-csrf-token", csrf);
        }
        request
            .json(&json!({ "decision": "approve" }))
            .error(Code::FORBIDDEN, "csrf-failed")
            .await;
    }
    b.decide(&rid, "approve").await.ok();
}

#[tokio::test]
async fn authorize_rejects_bad_client_or_redirect_without_redirecting() {
    let s = TestServer::new().await;
    let dcr = s.register_client("https://app.example/callback").await;
    let chal = Pkce::generate().challenge;
    let dcr_cb = |uri: &str| OAuthClient {
        redirect_uri: uri.to_owned(),
        ..dcr.clone()
    };
    let cases = [
        c("no-such-client", "https://app.example/callback"),
        dcr_cb("https://evil.example/callback"),
        dcr_cb("https://app.example/callback/extra"),
        dcr_cb("https://app.example/callback?x=1"),
        // The CLI only uses loopback redirects to /callback.
        c("mttx-cli", "http://127.0.0.1:4321/other"),
        c("mttx-cli", "http://localhost.evil.example:4321/callback"),
        c("mttx-cli", "https://127.0.0.1:4321/callback"),
        // The web client only redirects to the server's own callback.
        c("mttx-web", "https://evil.example/oauth/callback"),
    ];
    for c in cases {
        let r = s
            .get(authorize_path(&c, "account:read", &chal, &[]))
            .send()
            .await;
        assert_eq!(r.status, Code::BAD_REQUEST, "{c:?}: {}", r.text());
        assert_eq!(r.header("location"), None, "{c:?}");
    }
}

#[tokio::test]
async fn loopback_redirect_may_use_any_port() {
    let s = TestServer::new().await;
    let reg = s.register_client("http://127.0.0.1:4321/callback").await;
    let port = OAuthClient {
        redirect_uri: "http://127.0.0.1:50123/callback".to_owned(),
        ..reg
    };
    let b = s.signed_in_browser(&email("alice")).await;
    let code = b.authorize(&port, "account:read").await;
    assert!(
        code.redirect_to
            .starts_with("http://127.0.0.1:50123/callback?")
    );
    IssuedTokens::from_response(s.exchange_code(&port, &code).await);
}

#[tokio::test]
async fn authorize_reports_request_errors_to_the_client_redirect() {
    let s = TestServer::new().await;
    let c = OAuthClient::cli();
    let chal = Pkce::generate().challenge;
    let path = |scope: &str, chal: &str| authorize_path(&c, scope, chal, &[]);
    let cases = [
        (
            path("account:read", &chal).replace("response_type=code", "response_type=token"),
            "unsupported_response_type",
        ),
        (
            path("account:read", &chal)
                .replace("code_challenge_method=S256", "code_challenge_method=plain"),
            "invalid_request",
        ),
        (path("account:read", "too-short"), "invalid_request"),
        (path("account:read no:such-scope", &chal), "invalid_scope"),
        (
            authorize_path(&c, "account:read", &chal, &[("prompt", "bogus")]),
            "invalid_request",
        ),
    ];
    for (path, expected) in cases {
        let r = s.get(&path).status(Code::FOUND).await;
        let location = r.header("location").unwrap();
        assert!(
            location.starts_with("http://127.0.0.1:4321/callback?"),
            "{path} -> {location}"
        );
        let r5 = query_param(location, "error");
        assert_eq!(r5.as_deref(), Some(expected), "{path} -> {location}");
        assert_eq!(query_param(location, "state").as_deref(), Some("xyz"));
    }
}

#[tokio::test]
async fn code_exchange_checks_verifier_client_and_redirect_uri() {
    let s = TestServer::new().await;
    let b = s.signed_in_browser(&email("alice")).await;
    let c = OAuthClient::cli();
    let code = b.authorize(&c, "account:read").await;
    let cb = "http://127.0.0.1:4321/callback";
    for (client_id, redirect_uri, ver) in [
        ("mttx-cli", cb, "wrong-verifier".to_owned()),
        ("mttx-desktop", cb, code.pkce.verifier.clone()),
        (
            "mttx-cli",
            "http://127.0.0.1:9999/callback",
            code.pkce.verifier.clone(),
        ),
    ] {
        let fields = [
            ("grant_type", "authorization_code"),
            ("code", &code.code),
            ("client_id", client_id),
            ("redirect_uri", redirect_uri),
            ("code_verifier", &ver),
        ];
        assert_eq!(token_error(&s, &fields).await, "invalid_grant");
    }
    let fields = [
        ("grant_type", "authorization_code"),
        ("code", "not-a-code"),
        ("client_id", "mttx-cli"),
        ("redirect_uri", cb),
        ("code_verifier", &code.pkce.verifier),
    ];
    assert_eq!(token_error(&s, &fields).await, "invalid_grant");
}

#[tokio::test]
async fn replaying_a_code_fails_and_revokes_the_tokens_it_issued() {
    let s = TestServer::new().await;
    let b = s.signed_in_browser(&email("alice")).await;
    let c = OAuthClient::cli();
    let code = b.authorize(&c, "account:read offline_access").await;
    let t = IssuedTokens::from_response(s.exchange_code(&c, &code).await);
    assert_eq!(me_status(&s, &t.access_token).await, Code::OK);

    let replay = s
        .exchange_code(&c, &code)
        .await
        .assert_status(Code::BAD_REQUEST)
        .json_value();
    assert_eq!(oauth_error(&replay), "invalid_grant");
    assert_eq!(me_status(&s, &t.access_token).await, Code::UNAUTHORIZED);
    refresh_error(&s, "mttx-cli", t.refresh_token.as_deref().unwrap()).await;
}

#[tokio::test]
async fn token_scopes_limit_api_access() {
    let s = TestServer::new().await;
    let t = s.oauth_tokens(&email("alice"), "account:read").await;
    assert_eq!(t.refresh_token, None, "no offline_access, no refresh token");
    s.get("/api/v1/me")
        .bearer(&t.access_token)
        .status(Code::OK)
        .await;
    let denied = s
        .get("/api/v1/tenants")
        .bearer(&t.access_token)
        .error(Code::FORBIDDEN, "insufficient-scope")
        .await;
    assert!(
        denied
            .header("www-authenticate")
            .unwrap()
            .contains("Bearer")
    );
}

#[tokio::test]
async fn refresh_rotates_both_tokens_and_keeps_scopes() {
    let s = TestServer::new().await;
    let t = s
        .oauth_tokens(&email("alice"), "account:read offline_access")
        .await;
    let refreshed = IssuedTokens::from_response(
        s.refresh("mttx-cli", t.refresh_token.as_deref().unwrap())
            .await,
    );
    assert_ne!(refreshed.access_token, t.access_token);
    assert_ne!(refreshed.refresh_token, t.refresh_token);
    assert_eq!(refreshed.scope, "account:read offline_access");
    assert_eq!(me_status(&s, &refreshed.access_token).await, Code::OK);
    // The rotated token works again.
    IssuedTokens::from_response(
        s.refresh("mttx-cli", refreshed.refresh_token.as_deref().unwrap())
            .await,
    );
}

#[tokio::test]
async fn reusing_a_rotated_refresh_token_revokes_the_whole_session() {
    let s = TestServer::new().await;
    let t = s
        .oauth_tokens(&email("alice"), "account:read offline_access")
        .await;
    let first_refresh = t.refresh_token.clone().unwrap();
    let refreshed = IssuedTokens::from_response(s.refresh("mttx-cli", &first_refresh).await);
    refresh_error(&s, "mttx-cli", &first_refresh).await;
    // Whoever holds the newer tokens is signed out too.
    refresh_error(&s, "mttx-cli", refreshed.refresh_token.as_deref().unwrap()).await;
    let r4 = me_status(&s, &refreshed.access_token).await;
    assert_eq!(r4, Code::UNAUTHORIZED);
    assert_eq!(me_status(&s, &t.access_token).await, Code::UNAUTHORIZED);
}

#[tokio::test]
async fn refresh_rejects_another_client_and_the_wrong_token_kind() {
    let s = TestServer::new().await;
    let t = s
        .oauth_tokens(&email("alice"), "account:read offline_access")
        .await;
    let rt = t.refresh_token.clone().unwrap();
    for (client_id, token) in [
        ("mttx-desktop", rt.as_str()),
        ("mttx-cli", t.access_token.as_str()),
        ("mttx-cli", "mttx_rt_garbage"),
    ] {
        refresh_error(&s, client_id, token).await;
    }
    // A refresh token is not a bearer credential.
    s.get("/api/v1/me")
        .bearer(&rt)
        .status(Code::UNAUTHORIZED)
        .await;
    // None of the rejected attempts used up the token.
    IssuedTokens::from_response(s.refresh("mttx-cli", &rt).await);
}

#[tokio::test]
async fn revoking_either_token_ends_its_session() {
    for kind in ["access", "refresh"] {
        let s = TestServer::new().await;
        let t = s
            .oauth_tokens(&email("alice"), "account:read offline_access")
            .await;
        let token = if kind == "access" {
            &t.access_token
        } else {
            t.refresh_token.as_deref().unwrap()
        };
        let fields: Vec<(&str, &str)> = if kind == "access" {
            vec![("token", token), ("client_id", "mttx-cli")]
        } else {
            vec![("token", token)]
        };
        s.post("/oauth/revoke").form(&fields).status(Code::OK).await;
        assert_eq!(me_status(&s, &t.access_token).await, Code::UNAUTHORIZED);
        if kind == "access" {
            s.refresh("mttx-cli", t.refresh_token.as_deref().unwrap())
                .await
                .assert_status(Code::BAD_REQUEST);
        }
    }
}

#[tokio::test]
async fn revoke_ignores_unknown_tokens_and_other_clients_tokens() {
    let s = TestServer::new().await;
    let t = s.oauth_tokens(&email("alice"), "account:read").await;
    for token in ["garbage", "mttx_at_01ARZ3NDEKTSV4RRFFQ69G5FAV_nope"] {
        s.post("/oauth/revoke")
            .form(&[("token", token)])
            .status(Code::OK)
            .await;
    }
    s.post("/oauth/revoke")
        .form(&[("token", &t.access_token), ("client_id", "mttx-desktop")])
        .status(Code::OK)
        .await;
    assert_eq!(me_status(&s, &t.access_token).await, Code::OK);
}

async fn start_device_flow(s: &TestServer, client_id: &str, scope: &str) -> Value {
    s.post("/oauth/device_authorization")
        .form(&[("client_id", client_id), ("scope", scope)])
        .value_status(Code::OK)
        .await
}

async fn poll_device(s: &TestServer, client_id: &str, dc: &str) -> (Code, Value) {
    let r = s
        .token_request(&[
            ("grant_type", DEVICE_GRANT),
            ("device_code", dc),
            ("client_id", client_id),
        ])
        .await;
    (r.status, r.json_value())
}

#[tokio::test]
async fn device_flow_polls_until_approved_and_then_issues_tokens_once() {
    let s = TestServer::new().await;
    let alice = email("alice");
    let dev = start_device_flow(&s, "mttx-cli", "account:read offline_access").await;
    let dc = dev["device_code"].as_str().unwrap();
    let uc = dev["user_code"].as_str().unwrap();
    assert_eq!(dev["interval"], 5);
    assert_eq!(dev["verification_uri"], "http://mattrax.test/device");
    assert_eq!(uc.len(), 9, "XXXX-XXXX: {uc}");

    let (status, res) = poll_device(&s, "mttx-cli", dc).await;
    assert_eq!(status, Code::BAD_REQUEST);
    assert_eq!(oauth_error(&res), "authorization_pending");
    let (_, res) = poll_device(&s, "mttx-cli", dc).await;
    assert_eq!(oauth_error(&res), "slow_down");

    // People type the code in any case and without the dash.
    let b = s.signed_in_browser(&alice).await;
    let typed = uc.replace('-', "").to_lowercase();
    let ctx = b
        .get(format!("/auth/requests/{typed}"))
        .value_status(Code::OK)
        .await;
    assert_eq!(ctx["kind"], "device");
    assert_eq!(ctx["user_code"], uc);
    b.decide(&typed, "approve").await.ok();

    let (status, res) = poll_device(&s, "mttx-cli", dc).await;
    assert_eq!(status, Code::OK, "{res}");
    let at = res["access_token"].as_str().unwrap();
    assert!(res["refresh_token"].is_string());
    let me = s.get("/api/v1/me").bearer(at).value_status(Code::OK).await;
    assert_eq!(me["account"]["email"], alice.as_str());

    let (status, res) = poll_device(&s, "mttx-cli", dc).await;
    assert_eq!(status, Code::BAD_REQUEST);
    assert_eq!(oauth_error(&res), "invalid_grant");
}

#[tokio::test]
async fn denied_device_request_reports_access_denied() {
    let s = TestServer::new().await;
    let dev = start_device_flow(&s, "mttx-cli", "account:read").await;
    let b = s.signed_in_browser(&email("alice")).await;
    let dec = b
        .decide(dev["user_code"].as_str().unwrap(), "deny")
        .await
        .ok()
        .json_value();
    assert_eq!(dec["redirect_to"], Value::Null);
    let (_, res) = poll_device(&s, "mttx-cli", dev["device_code"].as_str().unwrap()).await;
    assert_eq!(oauth_error(&res), "access_denied");
}

#[tokio::test]
async fn device_code_only_works_for_the_client_that_requested_it() {
    let s = TestServer::new().await;
    let dev = start_device_flow(&s, "mttx-cli", "account:read").await;
    let b = s.signed_in_browser(&email("alice")).await;
    b.decide(dev["user_code"].as_str().unwrap(), "approve")
        .await
        .ok();
    let dc = dev["device_code"].as_str().unwrap();
    let (status, res) = poll_device(&s, "mttx-desktop", dc).await;
    assert_eq!(status, Code::BAD_REQUEST);
    assert_eq!(oauth_error(&res), "invalid_grant");
    let (status, _) = poll_device(&s, "mttx-cli", dc).await;
    assert_eq!(status, Code::OK);
}

#[tokio::test]
async fn device_authorization_rejects_unknown_clients_and_scopes() {
    let s = TestServer::new().await;
    for (client_id, scope, error) in [
        ("no-such-client", "account:read", "invalid_client"),
        ("mttx-cli", "account:read nope", "invalid_scope"),
        ("", "account:read", "invalid_request"),
    ] {
        let res = s
            .post("/oauth/device_authorization")
            .form(&[("client_id", client_id), ("scope", scope)])
            .value_status(Code::BAD_REQUEST)
            .await;
        assert_eq!(oauth_error(&res), error, "{client_id} {scope}");
    }
}

#[tokio::test]
async fn token_endpoint_rejects_unknown_or_missing_grant_types() {
    let s = TestServer::new().await;
    let res = s
        .token_request(&[("grant_type", "password")])
        .await
        .assert_status(Code::BAD_REQUEST)
        .json_value();
    assert_eq!(oauth_error(&res), "unsupported_grant_type");
    let res = s
        .token_request(&[("code", "x")])
        .await
        .assert_status(Code::BAD_REQUEST)
        .json_value();
    assert_eq!(oauth_error(&res), "invalid_request");
    let res = s
        .post("/oauth/token")
        .header("content-type", "application/x-www-form-urlencoded")
        .body("grant_type=refresh_token&refresh_token=%zz")
        .value_status(Code::BAD_REQUEST)
        .await;
    assert_eq!(oauth_error(&res), "invalid_request");
}

#[tokio::test]
async fn client_registration_accepts_public_clients_only() {
    let s = TestServer::new().await;
    let created = register_client(&s, json!({
        "redirect_uris": ["https://app.example/cb", "https://app.example/cb", "com.example.app:/cb"],
    }))
    .await
    .created()
    .json_value();
    assert_eq!(created["client_name"], "OAuth client");
    assert_eq!(created["token_endpoint_auth_method"], "none");
    assert_eq!(
        &created["redirect_uris"],
        &json!(["https://app.example/cb", "com.example.app:/cb"]),
        "duplicates are dropped"
    );

    let cb = "https://app.example/cb";
    for (res, error) in [
        (
            json!({ "redirect_uris": [cb], "client_secret": "s" }),
            "invalid_client_metadata",
        ),
        (
            json!({ "redirect_uris": [cb], "token_endpoint_auth_method": "client_secret_basic" }),
            "invalid_client_metadata",
        ),
        (
            json!({ "redirect_uris": [cb], "grant_types": ["client_credentials"] }),
            "invalid_client_metadata",
        ),
        (
            json!({ "redirect_uris": [cb], "response_types": ["token"] }),
            "invalid_client_metadata",
        ),
        (json!(["https://app.example/cb"]), "invalid_client_metadata"),
    ] {
        expect_registration_error(&s, res, error).await;
    }
    for res in [json!({ "redirect_uris": [] }), json!({})] {
        expect_registration_error(&s, res, "invalid_redirect_uri").await;
    }
    for uri in [
        "http://app.example/cb",
        "https://app.example/cb#frag",
        "https://user:pw@app.example/cb",
        "javascript:alert(1)//",
        "JavaScript:alert(1)//",
        "data:text/html,hi",
        "vbscript:msgbox",
        "file:///etc/passwd",
    ] {
        expect_registration_error(
            &s,
            json!({ "redirect_uris": [uri] }),
            "invalid_redirect_uri",
        )
        .await;
    }
}

#[tokio::test]
async fn client_registration_is_rate_limited_per_address() {
    let s = TestServer::new().await;
    let register = |ip: &'static str| {
        let s = &s;
        async move {
            s.post("/oauth/register")
                .header("x-forwarded-for", ip)
                .json(&json!({ "redirect_uris": ["https://app.example/cb"] }))
                .send()
                .await
        }
    };
    for _ in 0..10 {
        register("203.0.113.1").await.created();
    }
    let limited = register("203.0.113.1")
        .await
        .assert_status(Code::TOO_MANY_REQUESTS);
    assert!(limited.header("retry-after").is_some());
    register("203.0.113.2").await.created();
}

#[tokio::test]
async fn unknown_scopes_on_a_stored_grant_are_ignored() {
    let s = TestServer::new().await;
    let alice = email("alice");
    let token_id = TokenId::generate();
    let now = Timestamp::now();
    s.depot()
        .session_create(NewSession {
            scopes: "account:read retired:scope".to_owned(),
            access_id: Some(token_id.clone()),
            access_secret_sha256: Some(hash_secret("secret")),
            ..basic_session(&alice, now)
        })
        .await
        .unwrap();

    let me = s
        .get("/api/v1/me")
        .bearer(&format_token(TokenPrefix::Access, &token_id, "secret"))
        .value_status(Code::OK)
        .await;
    assert_eq!(me["scopes"], json!(["account:read"]));
}
