//! The server's identity provider, in process. It serves discovery, a JWKS and
//! a token endpoint through the server's [`Egress`], so sign-in and claim
//! refresh run the server's real OIDC code with no sockets. The IdP is the
//! source of truth for who its users are: actions remove and restore users or
//! take it down, and the properties compare the server against it.
#![expect(
    clippy::disallowed_types,
    reason = "the locks guard plain data and are never held across an await"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use mttx_domain::{Clock, Entropy};
use mttx_egress::{Egress, Policy, Request, Response, SendFuture};
use serde_json::{Value, json};

/// The issuer the server's provider names.
pub const ISSUER: &str = "https://sso.example.test";
/// The host the default IdP's endpoints live on.
pub const HOST: &str = "sso.example.test";
/// The client ID the server's provider is configured with.
pub const CLIENT_ID: &str = "mattrax";
/// How long an ID token is valid for, in the world's time.
const ID_TOKEN_LIFETIME: i64 = 3600;

/// One refresh token the IdP issued.
#[derive(Clone, Debug)]
struct Grant {
    subject: String,
    /// When the IdP last vouched for this grant's claims: at sign-in or at a refresh.
    confirmed_at: i64,
}

#[derive(Debug, Default)]
struct State {
    /// Claims added to every ID token for a subject, such as Mattrax SSO's
    /// organisation claim.
    extra: BTreeMap<String, Value>,
    removed: BTreeSet<String>,
    down: bool,
    grants: BTreeMap<String, Grant>,
    /// The newest refresh token granted to each subject.
    latest: BTreeMap<String, String>,
    codes: BTreeMap<String, (String, String)>,
    refreshes: u64,
    refusals: u64,
}

/// The fake IdP. Calls to any other host fail, because the world has no other network.
pub struct SimIdp {
    issuer: String,
    host: String,
    client_id: String,
    clock: Arc<dyn Clock>,
    entropy: Arc<dyn Entropy>,
    jwks: Value,
    state: Mutex<State>,
}

impl SimIdp {
    pub fn new(clock: Arc<dyn Clock>, entropy: Arc<dyn Entropy>) -> Self {
        Self::with_issuer(ISSUER, CLIENT_ID, clock, entropy)
    }

    /// An IdP answering as `issuer` for one client, such as Mattrax SSO on
    /// Cloud Services' host.
    pub fn with_issuer(
        issuer: &str,
        client_id: &str,
        clock: Arc<dyn Clock>,
        entropy: Arc<dyn Entropy>,
    ) -> Self {
        let host = url::Url::parse(issuer)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_default();
        Self {
            issuer: issuer.trim_end_matches('/').to_owned(),
            host,
            client_id: client_id.to_owned(),
            clock,
            entropy,
            jwks: mttx_testkit::test_jwks(),
            state: Mutex::new(State::default()),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) -> i64 {
        self.clock.now().to_offset_date_time().unix_timestamp()
    }

    fn random(&self, prefix: &str) -> String {
        let mut bytes = [0_u8; 16];
        self.entropy.fill_bytes(&mut bytes);
        let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        format!("{prefix}-{hex}")
    }

    /// Signs `subject` in at the IdP and returns the refresh token it grants,
    /// or `None` when the IdP refuses (the user was removed, or it's down).
    pub fn sign_in(&self, subject: &str) -> Option<String> {
        if self.is_down() || !self.is_active(subject) {
            return None;
        }
        let token = self.random("rt");
        let confirmed_at = self.now();
        let mut state = self.state();
        state.grants.insert(
            token.clone(),
            Grant {
                subject: subject.to_owned(),
                confirmed_at,
            },
        );
        state.latest.insert(subject.to_owned(), token.clone());
        Some(token)
    }

    /// The code a browser brings back from the IdP after signing in as
    /// `subject` for a sign-in carrying `nonce`, or `None` when the IdP refuses.
    pub fn authorize(&self, subject: &str, nonce: &str) -> Option<String> {
        if self.is_down() || !self.is_active(subject) {
            return None;
        }
        let code = self.random("code");
        self.state()
            .codes
            .insert(code.clone(), (subject.to_owned(), nonce.to_owned()));
        Some(code)
    }

    /// The newest refresh token the IdP granted `subject`, as a browser sign-in
    /// hands it to the server.
    pub fn latest_grant(&self, subject: &str) -> Option<String> {
        self.state().latest.get(subject).cloned()
    }

    /// When the IdP last vouched for the grant behind `token`.
    pub fn confirmed_at(&self, token: &str) -> Option<i64> {
        self.state()
            .grants
            .get(token)
            .map(|grant| grant.confirmed_at)
    }

    pub fn remove(&self, subject: &str) {
        self.state().removed.insert(subject.to_owned());
    }

    pub fn restore(&self, subject: &str) {
        self.state().removed.remove(subject);
    }

    pub fn is_active(&self, subject: &str) -> bool {
        !self.state().removed.contains(subject)
    }

    pub fn set_down(&self, down: bool) {
        self.state().down = down;
    }

    pub fn is_down(&self) -> bool {
        self.state().down
    }

    /// How many refreshes the IdP answered and refused so far.
    pub fn counts(&self) -> (u64, u64) {
        let state = self.state();
        (state.refreshes, state.refusals)
    }

    /// The issuer this IdP answers as.
    pub fn issuer(&self) -> &str {
        &self.issuer
    }

    /// Sets claims added to every ID token issued for `subject` from now on.
    /// Each key replaces the claim of the same name.
    pub fn set_extra_claims(&self, subject: &str, claims: Value) {
        self.state().extra.insert(subject.to_owned(), claims);
    }

    fn id_token(&self, subject: &str, nonce: Option<&str>) -> String {
        let now = self.now();
        let mut claims = json!({
            "iss": self.issuer,
            "sub": subject,
            "aud": self.client_id,
            "email": subject,
            "email_verified": true,
            "iat": now,
            "exp": now + ID_TOKEN_LIFETIME,
        });
        if let Some(nonce) = nonce {
            claims["nonce"] = json!(nonce);
        }
        if let Some(Value::Object(extra)) = self.state().extra.get(subject).cloned() {
            for (key, value) in extra {
                claims[key] = value;
            }
        }
        mttx_testkit::sign_test_token(&claims)
    }

    fn token(&self, form: &BTreeMap<String, String>) -> (StatusCode, Value) {
        let refused = (StatusCode::BAD_REQUEST, json!({ "error": "invalid_grant" }));
        match form.get("grant_type").map(String::as_str) {
            Some("refresh_token") => {
                let Some(token) = form.get("refresh_token") else {
                    return refused;
                };
                let now = self.now();
                let mut state = self.state();
                let removed = state.removed.clone();
                let Some(grant) = state.grants.get_mut(token) else {
                    state.refusals += 1;
                    return refused;
                };
                if removed.contains(&grant.subject) {
                    state.refusals += 1;
                    return refused;
                }
                grant.confirmed_at = now;
                let subject = grant.subject.clone();
                state.refreshes += 1;
                drop(state);
                (
                    StatusCode::OK,
                    json!({
                        "access_token": "access",
                        "token_type": "Bearer",
                        "expires_in": 3600,
                        "id_token": self.id_token(&subject, None),
                        "refresh_token": token,
                    }),
                )
            }
            Some("authorization_code") => {
                let Some(code) = form.get("code") else {
                    return refused;
                };
                let Some((subject, nonce)) = self.state().codes.remove(code) else {
                    return refused;
                };
                let Some(refresh) = self.sign_in(&subject) else {
                    return refused;
                };
                (
                    StatusCode::OK,
                    json!({
                        "access_token": "access",
                        "token_type": "Bearer",
                        "expires_in": 3600,
                        "id_token": self.id_token(&subject, Some(&nonce)),
                        "refresh_token": refresh,
                    }),
                )
            }
            _ => refused,
        }
    }

    /// Answers one request to the IdP's host.
    pub fn answer(&self, request: &Request) -> Result<(StatusCode, Value), mttx_egress::Error> {
        if request.url.host_str() != Some(self.host.as_str()) {
            return Err(mttx_egress::Error::new(format!(
                "the simulation has no network: {} {}",
                request.method, request.url
            )));
        }
        if self.is_down() {
            return Err(mttx_egress::Error::new("the identity provider is down"));
        }
        Ok(match (&request.method, request.url.path()) {
            (&Method::GET, "/.well-known/openid-configuration") => (
                StatusCode::OK,
                json!({
                    "issuer": self.issuer,
                    "authorization_endpoint": format!("{}/authorize", self.issuer),
                    "token_endpoint": format!("{}/token", self.issuer),
                    "jwks_uri": format!("{}/jwks", self.issuer),
                    "response_types_supported": ["code"],
                    "subject_types_supported": ["public"],
                    "id_token_signing_alg_values_supported": ["RS256"],
                }),
            ),
            (&Method::GET, "/jwks") => (StatusCode::OK, self.jwks.clone()),
            (&Method::POST, "/token") => {
                let form = url::form_urlencoded::parse(&request.body)
                    .map(|(key, value)| (key.into_owned(), value.into_owned()))
                    .collect();
                self.token(&form)
            }
            _ => (StatusCode::NOT_FOUND, json!({ "error": "not_found" })),
        })
    }
}

impl Egress for SimIdp {
    fn send(&self, _policy: Policy, request: Request) -> SendFuture<'_> {
        let answer = self.answer(&request);
        Box::pin(async move {
            let (status, body) = answer?;
            let mut headers = HeaderMap::new();
            headers.insert(
                http::header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            Ok(Response {
                status,
                headers,
                body: Bytes::from(body.to_string()),
            })
        })
    }
}
