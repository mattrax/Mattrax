#![allow(clippy::unwrap_used)]

mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http::StatusCode;
use mttx_api::Registration;
use mttx_config_schema::{ConfigAccount, OidcConfig, SsoConfig, SsoProtocol, SsoProvider, Text};
use mttx_depot::NewSession;
use mttx_domain::{Email, SessionId, SessionKind, SessionPrincipal, TenantId, TokenId};
use pkcs1::der::Decode as _;
use serde_json::{Value, json};
use url::Url;

use common::*;

const IDP_KEY_PEM: &[u8] = b"-----BEGIN PRIVATE KEY-----
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQDaqL2wBXPWOtBq
KErO58ddEa8L9r7OlI1Gh+SseXo1ZYYH/cISplLMqch8SWk0rH4Aeg1/dcGYATVH
YisToko785FphNiAVN3Mz4sL99lUG7kogP88Beoe0N0s5o8Q53OXD2mHiLwkds0S
oH5p8ghlM+Spw1gSq70+MJGKnaBSO1XocupxARVb1MYhGnDDbJYAip2P2/eg0M7T
Pi4Kwe6yRndRbcTzKltTOECKaUBURbdE6fkwegMNOZ7vivQYsNUkrrgDYjEIKh8b
mSsI61vNNhYJpdgja0UHnfguKinXvF0GlFdtAWn9N8i+d7BfHyaj4TWjqRL8xM5T
hM7Cts7BAgMBAAECggEABncvn7czjwm/bKorFx3lqF/73PbTesyL9mJRjdOMPGy3
d0BGxzIll+Fr2Rf7HUh989HoGQUgf7gGbSlPFIYrm4T232fDFp1bzyDyb7zJD3p/
4b2Zvnq+yuE6bwfUwmdTpMt6/3vYs1vTccnu3v9eBe8QQ4BQGAI9xutc/Fwvl8rV
FZ+/Ze07Mbbxk9f+PROFI/xCopwup1/rMBuN5CEgaL1uZmZPl9snVADjMkn2TluV
XeS01xq7ahpJxjr/tIl5XgFC/214DpLLUxgxGPvKnvPOaUsSwnWZ0S2Se8VJsa7p
i/jM4R/VXa5j52kIDOf8gojg+7BxoRxCqxTzSJl9CQKBgQD/cO2rbHA/bj81xebh
Th5DzJHFdDQJEjPqg8E2jBKrUKli0LsH0WmtNozVjv2RrB4VU5dJmGINJu26i5p/
rbkhtoCfZqoCyWnz1pbHPHoe2OSQhIUv2Srd/VhbvqNTjAMdebnFH+s/ewrxlh9S
kpY8leANhIRJfYzkHylkHocNSQKBgQDbIzYMFd7oywEj3IE+LCLQXHEbwxrPfR23
rC0gfR0RseupxNosMTnHNRjF7bXg+qKO6AQ8MZaYgfyUjELDgpLrKhBOc84HgAvD
HuUz3xVlWIdOQS3LcReHjN7tyFjR+SUYywuRiPNskyZOfWlt8LnvjPy2Xx/bcHht
Vooqe2WNuQKBgBUmEmdo+PondJBNLEpnH1ZZr4/7iPtfSHEYK30Kp9kLOpr10SZa
jjdLFunvhsryxyLY4uOy/Bs+p9wUBtyfU36ZD5ki9Nx6NI19rMoeFbZMGtBkSGqn
vkbW3OPrqrYWF4PvOhQ6Ck4dL9DErx81B79IYV59JD65aFrSwaiKZoARAoGBANmE
DfXZD7ZLKwqJqdAoxzXDTJKeC1LBgmn6gaCqD9ysmpudRmJvSkauMbTly49RuWHY
c7u8DRu8ixZ4Uxz10xeSXTVCRdO0CfjYBfKDER3TzhqjH+28h/qIng+wullR0LzX
btg69EVlmrR2T9xNAoMBkycDLQAIl8EQEX0xlxAhAoGAWNKS/mkM7OTHp1sOzcZ+
3qNoH4s30zdYQAmSwdgZDe+LcCnvZn8IsxsR5aaJYbYFeziAeB+PVMfTdcW89/Qn
72b0KDgBZ9FpLMzYg86nuAZ0moDgg2hY49e+XD6VYVwiPWO5VL4CE+HGyfOsqgDx
K0dYsJzrrDnL23ajO1yzAak=
-----END PRIVATE KEY-----
";

struct FakeOidcState {
    base: String,
    nonce: Option<String>,
    email: String,
    email_verified: bool,
    token_status: u16,
    discovery_status: u16,
    token_forms: Vec<String>,
}

struct FakeOidc {
    url: String,
    state: Arc<Mutex<FakeOidcState>>,
    _server: FakeHttpServer,
}

impl FakeOidc {
    fn set_identity(&self, nonce: Option<&str>, email: &str, email_verified: bool) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.nonce = nonce.map(str::to_owned);
        state.email = email.to_owned();
        state.email_verified = email_verified;
    }
}

async fn spawn_fake_oidc() -> FakeOidc {
    let key_pem = String::from_utf8_lossy(IDP_KEY_PEM).into_owned();
    let key = apple_certs::PrivateKey::from_pem(&key_pem).expect("oidc signing key");
    let spki_der = key.public_key_spki_der().expect("public key");
    let spki = spki::SubjectPublicKeyInfoRef::from_der(&spki_der).expect("parse SPKI");
    let rsa = pkcs1::RsaPublicKeyRef::from_der(spki.subject_public_key.raw_bytes())
        .expect("parse RSA public key");
    let jwks = json!({
        "keys": [{
            "kty": "RSA",
            "use": "sig",
            "alg": "RS256",
            "kid": "test-key",
            "n": URL_SAFE_NO_PAD.encode(rsa.modulus.as_bytes()),
            "e": URL_SAFE_NO_PAD.encode(rsa.public_exponent.as_bytes())
        }]
    })
    .to_string();
    let state = Arc::new(Mutex::new(FakeOidcState {
        base: String::new(),
        nonce: None,
        email: String::new(),
        email_verified: true,
        token_status: 200,
        discovery_status: 200,
        token_forms: Vec::new(),
    }));
    let captured = Arc::clone(&state);
    let server = spawn_fake_json_server(move |request| {
        if request.method == "GET" && request.path == "/.well-known/openid-configuration" {
            let state = captured.lock().unwrap_or_else(|e| e.into_inner());
            if state.discovery_status != 200 {
                (state.discovery_status, json!({ "error": "unavailable" }))
            } else {
                (
                    200,
                    json!({
                        "issuer": state.base,
                        "authorization_endpoint": format!("{}/authorize", state.base),
                        "token_endpoint": format!("{}/token", state.base),
                        "jwks_uri": format!("{}/jwks", state.base),
                        "response_types_supported": ["code"],
                        "subject_types_supported": ["public"],
                        "id_token_signing_alg_values_supported": ["RS256"]
                    }),
                )
            }
        } else if request.method == "GET" && request.path == "/jwks" {
            let value: Value = serde_json::from_str(&jwks).unwrap_or(Value::Null);
            (200, value)
        } else if request.method == "POST" && request.path == "/token" {
            let mut state = captured.lock().unwrap_or_else(|e| e.into_inner());
            state.token_forms.push(request.body);
            if state.token_status != 200 {
                (state.token_status, json!({ "error": "server_error" }))
            } else {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .expect("system time")
                    .as_secs();
                let claims = json!({
                    "iss": state.base,
                    "aud": "client-123",
                    "sub": "subject-1",
                    "iat": now,
                    "exp": now + 3600,
                    "nonce": state.nonce.clone().unwrap_or_default(),
                    "email": state.email,
                    "email_verified": state.email_verified,
                    "name": "OIDC User"
                });
                let header = URL_SAFE_NO_PAD.encode(
                    serde_json::to_vec(&json!({
                        "alg": "RS256",
                        "typ": "JWT",
                        "kid": "test-key"
                    }))
                    .expect("header json"),
                );
                let payload =
                    URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).expect("claims json"));
                let signing_input = format!("{header}.{payload}");
                let key = apple_certs::PrivateKey::from_pem(&key_pem).expect("signing key");
                let signature = key
                    .sign_pkcs1v15_sha256(signing_input.as_bytes())
                    .expect("sign id_token");
                let token = format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(signature));
                (
                    200,
                    json!({
                        "access_token": "access-token",
                        "token_type": "Bearer",
                        "expires_in": 3600,
                        "id_token": token
                    }),
                )
            }
        } else {
            (404, json!({ "error": "not_found", "path": request.target }))
        }
    })
    .await;
    state.lock().unwrap_or_else(|e| e.into_inner()).base = server.url.clone();
    FakeOidc {
        url: server.url.clone(),
        state,
        _server: server,
    }
}

fn encode_pairs(pairs: &[(&str, &str)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in pairs {
        serializer.append_pair(key, value);
    }
    serializer.finish()
}

async fn oidc_setup(fake: &FakeOidc) -> (TestApp, TenantId, String) {
    let app = setup(Registration::Disabled, None, false, fixed_time()).await;
    let tenant = TenantId::generate();
    let owner = Email::parse("owner@acme.example").unwrap();
    let mut config = resolved_config(&tenant, "Acme");
    config.tenant.sso = Some(SsoConfig {
        providers: vec![SsoProvider {
            id: "oidc".to_owned(),
            name: Some(Text::Plain("Acme OIDC".to_owned())),
            protocol: SsoProtocol::Oidc,
            allowed_domains: vec!["acme.example".to_owned()],
            saml: None,
            oidc: Some(OidcConfig {
                issuer: Text::Plain(fake.url.clone()),
                client_id: Text::Plain("client-123".to_owned()),
                client_secret: Some(Text::Plain("super-secret".to_owned())),
                scopes: vec![
                    "openid".to_owned(),
                    "email".to_owned(),
                    "profile".to_owned(),
                ],
                email_claim: None,
                name_claim: None,
            }),
        }],
    });
    config.accounts = vec![ConfigAccount {
        name: None,
        email: Text::Plain("owner@acme.example".to_owned()),
    }];
    create_tenant_with_config(&app, &tenant, "Acme", &owner, &config).await;
    let key = format!("{tenant}~oidc");
    (app, tenant, key)
}

struct Started {
    state: String,
    nonce: String,
    challenge: String,
    cookie: String,
    login_hint: Option<String>,
}

async fn start_oidc(app: &TestApp, key: &str, query: &str) -> Started {
    let path = if query.is_empty() {
        format!("/auth/sso/{key}/start")
    } else {
        format!("/auth/sso/{key}/start?{query}")
    };
    let (status, headers, body) = get(app, &path).await;
    assert_eq!(status, StatusCode::FOUND, "{body}");
    let location = header(&headers, "location").expect("authorization redirect");
    let url = Url::parse(location).expect("authorization url");
    let params: HashMap<String, String> = url
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    assert_eq!(
        params.get("response_type").map(String::as_str),
        Some("code")
    );
    assert_eq!(
        params.get("client_id").map(String::as_str),
        Some("client-123")
    );
    assert_eq!(
        params.get("redirect_uri").map(String::as_str),
        Some(format!("http://mattrax.test/auth/sso/{key}/callback").as_str())
    );
    assert_eq!(
        params.get("scope").map(String::as_str),
        Some("openid email profile")
    );
    assert_eq!(
        params.get("code_challenge_method").map(String::as_str),
        Some("S256")
    );
    Started {
        cookie: set_cookie_pair(&headers, "mttx_sso").expect("browser binding cookie"),
        state: params.get("state").cloned().expect("state"),
        nonce: params.get("nonce").cloned().expect("nonce"),
        challenge: params.get("code_challenge").cloned().expect("challenge"),
        login_hint: params.get("login_hint").cloned(),
    }
}

async fn callback(
    app: &TestApp,
    key: &str,
    query: &str,
    cookie: &str,
) -> (StatusCode, http::HeaderMap, String) {
    get_headers(
        app,
        &format!("/auth/sso/{key}/callback?{query}"),
        &[("cookie", cookie)],
    )
    .await
}

#[tokio::test]
async fn oidc_discovery_start_callback_and_principal_flows() {
    let fake = spawn_fake_oidc().await;
    let (app, _tenant, key) = oidc_setup(&fake).await;

    let (status, _, body) = get(&app, "/auth/sso/providers?email=owner%40acme.example").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let providers = json(&body);
    assert_eq!(providers["providers"].as_array().unwrap().len(), 1);
    let provider = &providers["providers"][0];
    assert_eq!(provider["key"], key);
    assert_eq!(provider["id"], "oidc");
    assert_eq!(provider["name"], "Acme OIDC");
    assert_eq!(provider["protocol"], "oidc");
    assert!(provider.get("tenant_id").is_none(), "{provider}");
    assert!(provider.get("tenant_name").is_none(), "{provider}");
    let (status, _, body) = get(&app, "/auth/sso/providers?email=outsider%40evil.example").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(json(&body)["providers"].as_array().unwrap().is_empty());
    let (status, _, body) = get(&app, "/auth/sso/providers").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(json(&body)["providers"].as_array().unwrap().is_empty());

    let started = start_oidc(&app, &key, "next=%2Fdashboard").await;
    fake.set_identity(Some(&started.nonce), "owner@acme.example", true);
    let query = encode_pairs(&[("code", "oidc-code-1"), ("state", &started.state)]);
    let (status, headers, body) = callback(&app, &key, &query, &started.cookie).await;
    assert_eq!(status, StatusCode::FOUND, "{body}");
    assert_eq!(header(&headers, "location"), Some("/dashboard"));
    assert_eq!(header(&headers, "cache-control"), Some("no-store"));
    let session_pair = set_cookie_pair(&headers, "mttx_session").expect("session cookie");
    let session_id = SessionId::parse(cookie_value(&session_pair)).expect("session id");
    let session = app
        .state
        .depot
        .session_get(&session_id)
        .await
        .unwrap()
        .expect("browser session");
    assert_eq!(session.kind, SessionKind::Browser);
    assert_eq!(session.principal, SessionPrincipal::Account);
    assert_eq!(session.email, Email::parse("owner@acme.example").unwrap());
    assert_eq!(session.idp, Some(key.clone()));
    assert_eq!(session.expires_at, fixed_time().add_days(30));

    let (status, _, body) = get_headers(&app, "/auth/session", &[("cookie", &session_pair)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["account"]["email"], "owner@acme.example");

    let token_form = fake
        .state
        .lock()
        .unwrap()
        .token_forms
        .last()
        .cloned()
        .expect("token form");
    let form: HashMap<String, String> = url::form_urlencoded::parse(token_form.as_bytes())
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    assert_eq!(
        form.get("grant_type").map(String::as_str),
        Some("authorization_code")
    );
    assert_eq!(form.get("code").map(String::as_str), Some("oidc-code-1"));
    assert_eq!(
        form.get("client_id").map(String::as_str),
        Some("client-123")
    );
    assert_eq!(
        form.get("client_secret").map(String::as_str),
        Some("super-secret")
    );
    assert_eq!(
        form.get("redirect_uri").map(String::as_str),
        Some(format!("http://mattrax.test/auth/sso/{key}/callback").as_str())
    );
    let verifier = form.get("code_verifier").expect("PKCE verifier");
    assert_eq!(pkce(verifier), started.challenge);

    // A user who is not a tenant account gets a user-principal session, which
    // auth_ui treats as signed out for account administration; enrollment
    // redirects pass through.
    let started = start_oidc(&app, &key, "enrollment=ens_abc123").await;
    assert_eq!(started.login_hint, None);
    fake.set_identity(Some(&started.nonce), "user@acme.example", true);
    let query = encode_pairs(&[("code", "oidc-code-2"), ("state", &started.state)]);
    let (status, headers, body) = callback(&app, &key, &query, &started.cookie).await;
    assert_eq!(status, StatusCode::FOUND, "{body}");
    assert_eq!(header(&headers, "location"), Some("/enroll/ens_abc123"));
    let user_pair = set_cookie_pair(&headers, "mttx_session").expect("user session cookie");
    let user_id = SessionId::parse(cookie_value(&user_pair)).unwrap();
    let user_session = app
        .state
        .depot
        .session_get(&user_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(user_session.principal, SessionPrincipal::User);
    assert_eq!(
        user_session.email,
        Email::parse("user@acme.example").unwrap()
    );
    let (status, _, body) = get_headers(&app, "/auth/session", &[("cookie", &user_pair)]).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(json(&body)["account"], Value::Null);

    let started = start_oidc(&app, &key, "next=%2F%2Fevil.example").await;
    fake.set_identity(Some(&started.nonce), "user@acme.example", true);
    let query = encode_pairs(&[("code", "oidc-code-3"), ("state", &started.state)]);
    let (status, headers, body) = callback(&app, &key, &query, &started.cookie).await;
    assert_eq!(status, StatusCode::FOUND, "{body}");
    assert_eq!(header(&headers, "location"), Some("/"));
}

#[tokio::test]
async fn oidc_start_passes_the_login_hint_to_the_identity_provider() {
    let fake = spawn_fake_oidc().await;
    let (app, _tenant, key) = oidc_setup(&fake).await;
    let started = start_oidc(&app, &key, "login_hint=alice%40acme.example").await;
    assert_eq!(started.login_hint.as_deref(), Some("alice@acme.example"));
}

#[tokio::test]
async fn oidc_callback_rejects_provider_claim_state_and_token_failures() {
    let fake = spawn_fake_oidc().await;
    let (app, _tenant, key) = oidc_setup(&fake).await;

    let (status, _, body) = callback(
        &app,
        &key,
        "error=access_denied&error_description=denied",
        "",
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(
        body.contains("identity provider returned an error: access_denied"),
        "{body}"
    );

    let (status, _, body) = callback(&app, &key, "code=abc", "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("missing OIDC state"), "{body}");

    let (status, _, body) = callback(&app, &key, "code=abc&state=not-a-state", "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("invalid or expired SSO state"), "{body}");

    let started = start_oidc(&app, &key, "").await;
    let query = encode_pairs(&[("code", "abc"), ("state", &started.state)]);
    let (status, _, body) = callback(&app, "wrong-provider", &query, &started.cookie).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("does not match provider"), "{body}");

    let query = encode_pairs(&[("state", &started.state)]);
    let (status, _, body) = callback(&app, &key, &query, &started.cookie).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("missing authorization code"), "{body}");

    let started = start_oidc(&app, &key, "").await;
    fake.set_identity(Some("different-nonce"), "owner@acme.example", true);
    let query = encode_pairs(&[("code", "abc"), ("state", &started.state)]);
    let (status, _, body) = callback(&app, &key, &query, &started.cookie).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("nonce did not match"), "{body}");

    let started = start_oidc(&app, &key, "").await;
    fake.set_identity(Some(&started.nonce), "owner@acme.example", false);
    let query = encode_pairs(&[("code", "abc"), ("state", &started.state)]);
    let (status, _, body) = callback(&app, &key, &query, &started.cookie).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("email is not verified"), "{body}");

    let started = start_oidc(&app, &key, "").await;
    fake.set_identity(Some(&started.nonce), "outsider@evil.example", true);
    let query = encode_pairs(&[("code", "abc"), ("state", &started.state)]);
    let (status, _, body) = callback(&app, &key, &query, &started.cookie).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("domain is not allowed"), "{body}");

    let started = start_oidc(&app, &key, "").await;
    fake.state.lock().unwrap().token_status = 500;
    let query = encode_pairs(&[("code", "abc"), ("state", &started.state)]);
    let (status, _, body) = callback(&app, &key, &query, &started.cookie).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("OIDC token exchange failed"), "{body}");
    fake.state.lock().unwrap().token_status = 200;

    fake.state.lock().unwrap().discovery_status = 503;
    let (status, _, body) = get(&app, &format!("/auth/sso/{key}/start")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("OIDC discovery returned an error"), "{body}");
    fake.state.lock().unwrap().discovery_status = 200;

    let started = start_oidc(&app, &key, "").await;
    fake.set_identity(Some(&started.nonce), "owner@acme.example", true);
    app.clock.advance_seconds(601);
    let query = encode_pairs(&[("code", "abc"), ("state", &started.state)]);
    let (status, _, body) = callback(&app, &key, &query, &started.cookie).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(body.contains("invalid or expired SSO state"), "{body}");
}

fn set_cookie_header<'a>(headers: &'a http::HeaderMap, name: &str) -> &'a str {
    headers
        .get_all(http::header::SET_COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with(&format!("{name}=")))
        .expect("set-cookie header")
}

#[tokio::test]
async fn oidc_callback_must_come_from_the_browser_that_started_sign_in() {
    let fake = spawn_fake_oidc().await;
    let (app, _tenant, key) = oidc_setup(&fake).await;
    let (_, headers, _) = get(&app, &format!("/auth/sso/{key}/start")).await;
    let binding = set_cookie_header(&headers, "mttx_sso");
    for attribute in ["HttpOnly", "Secure", "SameSite=Lax", "Path=/auth/sso/"] {
        assert!(binding.contains(attribute), "{binding}");
    }

    let victim = start_oidc(&app, &key, "").await;
    let attacker = start_oidc(&app, &key, "").await;
    fake.set_identity(Some(&attacker.nonce), "owner@acme.example", true);
    let query = encode_pairs(&[("code", "attacker-code"), ("state", &attacker.state)]);
    for cookie in ["", victim.cookie.as_str()] {
        let (status, headers, body) = callback(&app, &key, &query, cookie).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body.contains("started in a different browser"), "{body}");
        assert!(set_cookie_pair(&headers, "mttx_session").is_none());
    }
    assert!(fake.state.lock().unwrap().token_forms.is_empty());

    let (status, headers, body) = callback(&app, &key, &query, &attacker.cookie).await;
    assert_eq!(status, StatusCode::FOUND, "{body}");
    assert!(set_cookie_pair(&headers, "mttx_session").is_some());
    assert!(set_cookie_header(&headers, "mttx_sso").contains("Max-Age=0"));
}

#[tokio::test]
async fn sso_bound_access_tokens_are_revoked_when_the_provider_is_removed() {
    let fake = spawn_fake_oidc().await;
    let (app, tenant, key) = oidc_setup(&fake).await;
    let owner = Email::parse("owner@acme.example").expect("owner email");
    let now = app.state.now();
    let session_id = SessionId::generate();
    let access_id = TokenId::generate();
    let secret = mttx_api_backend::crypto::generate_secret();
    app.state
        .depot
        .session_create(NewSession {
            email: owner.clone(),
            session_id,
            kind: SessionKind::OAuth,
            principal: SessionPrincipal::Account,
            client_id: "mttx-cli".to_owned(),
            scopes: "tenants:read".to_owned(),
            idp: Some(key.clone()),
            refresh_id: None,
            refresh_secret_sha256: None,
            access_id: Some(access_id.clone()),
            access_secret_sha256: Some(mttx_api_backend::crypto::hash_secret(&secret)),
            created_at: now,
            session_expires_at: now.add_days(30),
            access_expires_at: Some(now.add_minutes(15)),
        })
        .await
        .expect("create SSO oauth session");
    let token = mttx_api_backend::crypto::format_token(
        mttx_api_backend::crypto::TokenPrefix::Access,
        &access_id,
        &secret,
    );

    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant}"),
        &[("authorization", &format!("Bearer {token}"))],
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let mut config = resolved_config(&tenant, "Acme");
    config.accounts = vec![ConfigAccount {
        name: None,
        email: Text::Plain("owner@acme.example".to_owned()),
    }];
    deploy_config(
        &app,
        &tenant,
        &owner,
        &config,
        "remove SSO",
        Vec::new(),
        vec![owner.clone()],
    )
    .await;

    let (status, _, body) = get_headers(
        &app,
        &format!("/api/v1/tenants/{tenant}"),
        &[("authorization", &format!("Bearer {token}"))],
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(json(&body)["code"], "tenant-not-found");
}
