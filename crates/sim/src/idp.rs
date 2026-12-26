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

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use mttx_domain::{Clock, Entropy};
use mttx_egress::{Egress, Policy, Request, Response, SendFuture};
use serde_json::{Value, json};

/// The issuer of the tenants' own OIDC provider, `sso`.
pub const ISSUER: &str = "https://sso.example.test";
/// The host the tenants' IdP's endpoints live on.
pub const HOST: &str = "sso.example.test";
/// The client ID the tenants' `sso` provider is configured with.
pub const CLIENT_ID: &str = "mattrax";
/// The ID of the tenants' own OIDC provider in every generated configuration.
pub const PROVIDER_ID: &str = "sso";
/// The `kid` of the IdP's ES256 key, which signs Mattrax SSO's ID tokens for
/// `mttx` and Cloud Services' creation grants.
const EC_KID: &str = "sim-ec-1";
/// How long an ID token Cloud Services mints for `mttx` lives.
const ACCOUNT_TOKEN_LIFETIME: i64 = 300;
/// How long a creation grant from Cloud Services lives.
const GRANT_LIFETIME: i64 = 600;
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
    /// The server keys the IdP issued each subject an ID token for, with when it
    /// last did: as Cloud Services, the routes its dashboard follows.
    routes: BTreeMap<(String, String), i64>,
    /// Every subject and server key the IdP ever issued an ID token for.
    issued: BTreeSet<(String, String)>,
    /// The client secret of each server key, as Cloud Services derives it.
    client_secrets: BTreeMap<String, String>,
    /// Claims added to every ID token for a subject.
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

/// Who the IdP issues ID tokens to.
#[derive(Debug)]
enum Clients {
    /// One public client, the tenants' `sso` provider.
    Public(String),
    /// Mattrax SSO: each server key, authenticated at the token endpoint with the
    /// secret Cloud Services gives it in its `hello` reply.
    ServerKeys,
}

/// The fake IdP. Calls to any other host fail, because the world has no other network.
pub struct SimIdp {
    issuer: String,
    host: String,
    clients: Clients,
    clock: Arc<dyn Clock>,
    entropy: Arc<dyn Entropy>,
    jwks: Value,
    ec_key: p256::ecdsa::SigningKey,
    state: Mutex<State>,
}

impl SimIdp {
    pub fn new(clock: Arc<dyn Clock>, entropy: Arc<dyn Entropy>) -> Self {
        Self::build(
            ISSUER,
            Clients::Public(CLIENT_ID.to_owned()),
            clock,
            entropy,
        )
    }

    /// Mattrax SSO answering as `issuer`, on Cloud Services' host.
    pub fn mattrax_sso(issuer: &str, clock: Arc<dyn Clock>, entropy: Arc<dyn Entropy>) -> Self {
        Self::build(issuer, Clients::ServerKeys, clock, entropy)
    }

    fn build(
        issuer: &str,
        clients: Clients,
        clock: Arc<dyn Clock>,
        entropy: Arc<dyn Entropy>,
    ) -> Self {
        let host = url::Url::parse(issuer)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_default();
        let ec_key = p256::ecdsa::SigningKey::from_slice(&[0x5A; 32])
            .unwrap_or_else(|_| unreachable!("0x5A.. is a valid P-256 scalar"));
        let mut jwks = mttx_testkit::test_jwks();
        let point = ec_key.verifying_key().to_sec1_point(false);
        if let Some(keys) = jwks["keys"].as_array_mut() {
            keys.push(json!({
                "kty": "EC",
                "use": "sig",
                "alg": "ES256",
                "crv": "P-256",
                "kid": EC_KID,
                "x": URL_SAFE_NO_PAD.encode(point.x().map(|x| x.to_vec()).unwrap_or_default()),
                "y": URL_SAFE_NO_PAD.encode(point.y().map(|y| y.to_vec()).unwrap_or_default()),
            }));
        }
        Self {
            issuer: issuer.trim_end_matches('/').to_owned(),
            host,
            clients,
            clock,
            entropy,
            jwks,
            ec_key,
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

    fn sign_es256(&self, typ: &str, claims: &Value) -> String {
        mttx_testkit::sign_es256(
            &self.ec_key,
            &json!({ "alg": "ES256", "typ": typ, "kid": EC_KID }),
            claims,
        )
    }

    /// The client secret of the server key `key`, as Cloud Services derives it.
    pub fn client_secret(&self, key: &str) -> String {
        let fresh = self.random("secret");
        self.state()
            .client_secrets
            .entry(key.to_owned())
            .or_insert(fresh)
            .clone()
    }

    /// An ID token for `subject` whose audience is the server key ID `audience`,
    /// bound to the key whose thumbprint is `jkt`, as Cloud Services mints it
    /// for `mttx`.
    pub fn account_token(&self, subject: &str, audience: &str, jkt: &str) -> String {
        let now = self.now();
        let mut claims = json!({
            "iss": self.issuer,
            "aud": audience,
            "sub": subject,
            "email": subject,
            "email_verified": true,
            "cnf": { "jkt": jkt },
            "iat": now,
            "exp": now + ACCOUNT_TOKEN_LIFETIME,
        });
        if let Some(Value::Object(extra)) = self.state().extra.get(subject).cloned() {
            for (key, value) in extra {
                claims[key] = value;
            }
        }
        self.issue(subject, audience, now);
        self.sign_es256("JWT", &claims)
    }

    /// A creation grant for `tenant` on the server whose key ID is `server_key`,
    /// naming the Mattrax account `subject`, as Cloud Services signs it.
    pub fn creation_grant(&self, subject: &str, server_key: &str, tenant: &str) -> String {
        let now = self.now();
        self.sign_es256(
            mttx_testkit::GRANT_TYPE,
            &json!({
                "iss": self.issuer,
                "aud": server_key,
                "tenant_id": tenant,
                "sub": subject,
                "email": subject,
                "email_verified": true,
                "iat": now,
                "exp": now + GRANT_LIFETIME,
            }),
        )
    }

    fn id_token(&self, subject: &str, client_id: &str, nonce: Option<&str>) -> String {
        let now = self.now();
        let mut claims = json!({
            "iss": self.issuer,
            "sub": subject,
            "aud": client_id,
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
        self.issue(subject, client_id, now);
        mttx_testkit::sign_test_token(&claims)
    }

    /// Routes `subject` to the server key `audience`, as Cloud Services does each
    /// time it issues Mattrax SSO an ID token for a key.
    fn issue(&self, subject: &str, audience: &str, issued_at: i64) {
        if !matches!(self.clients, Clients::ServerKeys) {
            return;
        }
        let route = (subject.to_owned(), audience.to_owned());
        let mut state = self.state();
        state.issued.insert(route.clone());
        state.routes.insert(route, issued_at);
    }

    /// The server keys `subject` is routed to.
    pub fn routes_of(&self, subject: &str) -> Vec<String> {
        self.state()
            .routes
            .keys()
            .filter(|(routed, _)| routed == subject)
            .map(|(_, key)| key.clone())
            .collect()
    }

    /// Whether the IdP ever issued `subject` an ID token for the server key `key`.
    pub fn issued(&self, subject: &str, key: &str) -> bool {
        self.state()
            .issued
            .contains(&(subject.to_owned(), key.to_owned()))
    }

    /// Forgets `subject`'s route to `key`, as the dashboard does when its server
    /// answers with no tenants.
    pub fn unroute(&self, subject: &str, key: &str) {
        self.state()
            .routes
            .remove(&(subject.to_owned(), key.to_owned()));
    }

    /// The client a token request authenticated as: the public client, or a server
    /// key with its secret in HTTP Basic or the form.
    fn client(&self, request: &Request, form: &BTreeMap<String, String>) -> Option<String> {
        match &self.clients {
            Clients::Public(client_id) => Some(client_id.clone()),
            Clients::ServerKeys => {
                let basic = request
                    .headers
                    .get(http::header::AUTHORIZATION)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.strip_prefix("Basic "))
                    .and_then(|encoded| {
                        base64::engine::general_purpose::STANDARD
                            .decode(encoded)
                            .ok()
                    })
                    .and_then(|decoded| String::from_utf8(decoded).ok());
                let (id, secret) = match basic {
                    Some(pair) => {
                        let (id, secret) = pair.split_once(':')?;
                        let decode = |part: &str| {
                            url::form_urlencoded::parse(format!("v={part}").as_bytes())
                                .next()
                                .map(|(_, value)| value.into_owned())
                        };
                        (decode(id)?, decode(secret)?)
                    }
                    None => (
                        form.get("client_id")?.clone(),
                        form.get("client_secret")?.clone(),
                    ),
                };
                let known = self.state().client_secrets.get(&id).cloned()?;
                (known == secret).then_some(id)
            }
        }
    }

    fn token(&self, request: &Request, form: &BTreeMap<String, String>) -> (StatusCode, Value) {
        let refused = (StatusCode::BAD_REQUEST, json!({ "error": "invalid_grant" }));
        let Some(client_id) = self.client(request, form) else {
            return (
                StatusCode::UNAUTHORIZED,
                json!({ "error": "invalid_client" }),
            );
        };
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
                        "id_token": self.id_token(&subject, &client_id, None),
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
                        "id_token": self.id_token(&subject, &client_id, Some(&nonce)),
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
                    "scopes_supported": ["openid", "email", "profile", "offline_access"],
                    "id_token_signing_alg_values_supported": ["RS256", "ES256"],
                }),
            ),
            (&Method::GET, "/jwks") => (StatusCode::OK, self.jwks.clone()),
            (&Method::POST, "/token") => {
                let form = url::form_urlencoded::parse(&request.body)
                    .map(|(key, value)| (key.into_owned(), value.into_owned()))
                    .collect();
                self.token(request, &form)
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
