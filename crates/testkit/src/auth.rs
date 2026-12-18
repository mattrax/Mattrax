//! Browser sign-in and OAuth helpers for authentication tests.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_depot::NewSession;
use mttx_domain::{Email, SessionId, SessionKind, SessionPrincipal, Timestamp};
use sha2::{Digest as _, Sha256};

use crate::request::{TestRequest, TestResponse};
use crate::server::TestServer;
use http::StatusCode;

/// A browser talking to the sign-in UI. It holds the CSRF cookie the server
/// handed out and, once signed in, the session cookie.
#[derive(Clone)]
pub struct Browser<'a> {
    server: &'a TestServer,
    pub csrf: String,
    pub session: Option<String>,
}

impl<'a> Browser<'a> {
    /// The `Cookie` header this browser sends.
    pub fn cookie_header(&self) -> String {
        let mut header = format!("mttx_csrf={}", self.csrf);
        if let Some(session) = &self.session {
            header.push_str(&format!("; mttx_session={session}"));
        }
        header
    }

    /// A GET with this browser's cookies.
    pub fn get(&self, path: impl Into<String>) -> TestRequest<'a> {
        self.server.get(path).header("cookie", self.cookie_header())
    }

    /// A POST with this browser's cookies and the matching CSRF header.
    pub fn post(&self, path: impl Into<String>) -> TestRequest<'a> {
        self.server
            .post(path)
            .header("cookie", self.cookie_header())
            .header("x-csrf-token", &self.csrf)
    }

    /// A DELETE with this browser's cookies and the matching CSRF header.
    pub fn delete(&self, path: impl Into<String>) -> TestRequest<'a> {
        self.server
            .delete(path)
            .header("cookie", self.cookie_header())
            .header("x-csrf-token", &self.csrf)
    }

    /// Request a sign-in code for `email` and return the login id.
    pub async fn start_email_login(&self, email: &str) -> String {
        let response = self
            .post("/auth/email/start")
            .json(&serde_json::json!({ "email": email }))
            .send()
            .await
            .assert_status(StatusCode::ACCEPTED);
        response.json_value()["login_id"]
            .as_str()
            .expect("login_id")
            .to_owned()
    }

    /// Submit a sign-in code. On success the browser keeps the new session.
    pub async fn verify_email_code(&mut self, login_id: &str, code: &str) -> TestResponse {
        let response = self
            .post("/auth/email/verify")
            .json(&serde_json::json!({ "login_id": login_id, "code": code }))
            .send()
            .await;
        if let Some(session) = response.cookie("mttx_session") {
            self.session = Some(session);
        }
        response
    }

    /// Sign in with an emailed code.
    pub async fn sign_in(&mut self, email: &str) {
        let login_id = self.start_email_login(email).await;
        let code = self.server.wait_for_code(email).await;
        self.verify_email_code(&login_id, &code)
            .await
            .assert_status(StatusCode::OK);
    }

    /// Approve or deny an OAuth request (consent or device) by id or user code.
    pub async fn decide(&self, request: &str, decision: &str) -> TestResponse {
        self.post(format!("/auth/requests/{request}"))
            .json(&serde_json::json!({ "decision": decision }))
            .send()
            .await
    }

    /// Run the authorization code flow for `client` up to the redirect and
    /// return the code. `scope` is space separated.
    pub async fn authorize(&self, client: &OAuthClient, scope: &str) -> AuthorizedCode {
        let pkce = Pkce::generate();
        let request_id = self.server.authorize_request(client, scope, &pkce).await;
        let decision = self
            .decide(&request_id, "approve")
            .await
            .assert_status(StatusCode::OK)
            .json_value();
        let redirect_to = decision["redirect_to"]
            .as_str()
            .expect("redirect_to")
            .to_owned();
        let code = query_param(&redirect_to, "code").expect("code in redirect");
        AuthorizedCode {
            code,
            pkce,
            redirect_to,
        }
    }
}

/// A code returned to the client's redirect URI.
#[derive(Clone, Debug)]
pub struct AuthorizedCode {
    pub code: String,
    pub pkce: Pkce,
    pub redirect_to: String,
}

/// A public OAuth client and the redirect URI it uses.
#[derive(Clone, Debug)]
pub struct OAuthClient {
    pub client_id: String,
    pub redirect_uri: String,
}

impl OAuthClient {
    /// The built-in CLI client with a loopback redirect.
    pub fn cli() -> Self {
        Self {
            client_id: "mttx-cli".to_owned(),
            redirect_uri: "http://127.0.0.1:4321/callback".to_owned(),
        }
    }
}

/// A PKCE verifier and its S256 challenge.
#[derive(Clone, Debug)]
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

impl Pkce {
    pub fn generate() -> Self {
        Self::from_verifier(&format!(
            "verifier-{}-{}",
            ulid::Ulid::generate(),
            ulid::Ulid::generate()
        ))
    }

    pub fn from_verifier(verifier: &str) -> Self {
        Self {
            verifier: verifier.to_owned(),
            challenge: URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),
        }
    }
}

/// Tokens from a successful `/oauth/token` call.
#[derive(Clone, Debug)]
pub struct IssuedTokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub scope: String,
}

impl IssuedTokens {
    #[track_caller]
    pub fn from_response(response: TestResponse) -> Self {
        let body = response.assert_status(StatusCode::OK).json_value();
        Self {
            access_token: body["access_token"]
                .as_str()
                .expect("access_token")
                .to_owned(),
            refresh_token: body["refresh_token"].as_str().map(str::to_owned),
            scope: body["scope"].as_str().unwrap_or_default().to_owned(),
        }
    }
}

/// The value of query parameter `name` in `url`, percent-decoded.
pub fn query_param(url: &str, name: &str) -> Option<String> {
    let query = url.split_once('?')?.1;
    query.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        (key == name).then(|| percent_decode(value))
    })
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let Some(byte) = value
                .get(index + 1..index + 3)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(byte);
            index += 3;
            continue;
        }
        out.push(if bytes[index] == b'+' {
            b' '
        } else {
            bytes[index]
        });
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl TestServer {
    /// A browser that has loaded the sign-in page and holds a CSRF cookie.
    pub async fn browser(&self) -> Browser<'_> {
        let response = self
            .get("/auth/session")
            .send()
            .await
            .assert_status(StatusCode::OK);
        let csrf = response.cookie("mttx_csrf").expect("csrf cookie");
        Browser {
            server: self,
            csrf,
            session: None,
        }
    }

    /// A browser signed in as `email` with an emailed code.
    pub async fn signed_in_browser(&self, email: &Email) -> Browser<'_> {
        let mut browser = self.browser().await;
        browser.sign_in(email.as_str()).await;
        browser
    }

    /// A browser with a session created directly in the depot, standing in
    /// for one an identity provider would create. `idp` is the provider key,
    /// such as `"<tenant>~okta"`.
    pub async fn browser_with_session(
        &self,
        email: &Email,
        principal: SessionPrincipal,
        idp: Option<&str>,
    ) -> Browser<'_> {
        let mut browser = self.browser().await;
        let session_id = SessionId::generate();
        let now = Timestamp::now();
        self.depot()
            .session_create(NewSession {
                email: email.clone(),
                session_id: session_id.clone(),
                kind: SessionKind::Browser,
                principal,
                client_id: "mttx-web".to_owned(),
                scopes: String::new(),
                idp: idp.map(str::to_owned),
                refresh_id: None,
                refresh_secret_sha256: None,
                access_id: None,
                access_secret_sha256: None,
                created_at: now,
                session_expires_at: now.add_days(1),
                access_expires_at: None,
            })
            .await
            .expect("create browser session");
        browser.session = Some(session_id.as_str().to_owned());
        browser
    }

    /// Wait for the sign-in code mailed to `email`. Codes are sent from a
    /// background task.
    pub async fn wait_for_code(&self, email: &str) -> String {
        crate::eventually(&format!("sign-in code for {email}"), || async {
            self.mail.code_for(email)
        })
        .await
    }

    /// Register a client with dynamic client registration.
    pub async fn register_client(&self, redirect_uri: &str) -> OAuthClient {
        let body = self
            .post("/oauth/register")
            .json(&serde_json::json!({
                "client_name": "Third party",
                "redirect_uris": [redirect_uri],
            }))
            .send()
            .await
            .assert_status(StatusCode::CREATED)
            .json_value();
        OAuthClient {
            client_id: body["client_id"].as_str().expect("client_id").to_owned(),
            redirect_uri: redirect_uri.to_owned(),
        }
    }

    /// `GET /oauth/authorize` for `client` and return the pending request id.
    pub async fn authorize_request(
        &self,
        client: &OAuthClient,
        scope: &str,
        pkce: &Pkce,
    ) -> String {
        let response = self
            .get(authorize_path(client, scope, &pkce.challenge, &[]))
            .send()
            .await
            .assert_status(StatusCode::FOUND);
        let location = response.header("location").expect("location");
        query_param(location, "request").expect("request id in consent redirect")
    }

    /// `POST /oauth/token` with `fields`.
    pub async fn token_request(&self, fields: &[(&str, &str)]) -> TestResponse {
        self.post("/oauth/token").form(fields).send().await
    }

    /// Exchange an authorization code for tokens.
    pub async fn exchange_code(&self, client: &OAuthClient, code: &AuthorizedCode) -> TestResponse {
        self.token_request(&[
            ("grant_type", "authorization_code"),
            ("code", &code.code),
            ("client_id", &client.client_id),
            ("redirect_uri", &client.redirect_uri),
            ("code_verifier", &code.pkce.verifier),
        ])
        .await
    }

    /// Exchange a refresh token.
    pub async fn refresh(&self, client_id: &str, refresh_token: &str) -> TestResponse {
        self.token_request(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("client_id", client_id),
        ])
        .await
    }

    /// Sign in as `email` and run the authorization code flow for the CLI
    /// client, returning its tokens.
    pub async fn oauth_tokens(&self, email: &Email, scope: &str) -> IssuedTokens {
        let browser = self.signed_in_browser(email).await;
        let client = OAuthClient::cli();
        let code = browser.authorize(&client, scope).await;
        IssuedTokens::from_response(self.exchange_code(&client, &code).await)
    }
}

/// The `/oauth/authorize` path for `client` with PKCE `challenge` plus `extra`
/// query parameters.
pub fn authorize_path(
    client: &OAuthClient,
    scope: &str,
    challenge: &str,
    extra: &[(&str, &str)],
) -> String {
    let mut params = vec![
        ("response_type", "code"),
        ("client_id", client.client_id.as_str()),
        ("redirect_uri", client.redirect_uri.as_str()),
        ("scope", scope),
        ("state", "xyz"),
        ("code_challenge", challenge),
        ("code_challenge_method", "S256"),
    ];
    params.extend_from_slice(extra);
    let query = params
        .iter()
        .map(|(key, value)| format!("{key}={}", encode(value)))
        .collect::<Vec<_>>()
        .join("&");
    format!("/oauth/authorize?{query}")
}

fn encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}
