use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http::StatusCode;
use pkcs1::der::Decode as _;
use serde_json::{Value, json};

use mttx_domain::{Clock, SystemClock};

use crate::fakes::fake_http::{FakeHttp, FakeResponse, RecordedRequest};
use crate::util::PUBLIC_URL;

const KID: &str = "test-key";
/// The client secret a test server with the fake issuer as Mattrax SSO authenticates with.
pub const CLIENT_SECRET: &str = "test-client-secret";
const EC_KID: &str = "test-ec-key";

const SIGNING_KEY_PEM: &str = "-----BEGIN PRIVATE KEY-----
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQDKeIPCo0R1Vjqb
Mf8Nd8Wmje6oWMYSeBzcx6RzLNWNd5oR9sIQKMG1GK1r9Tsiy9mDHePJBjZGH0o/
ZPspaxW3Fxw9tNyOv98ilrpld0s0Yo/aJ3hfWjKRMsAUkskRudA5sZDpsmqyef1D
g2W26yLCqGmmkPDVZ0q9usJAQACOl69o+n68RvJSK2426jJWJGfHnd1AwqxUZiB/
z2QT07BRxG9NQ5rdKEWe9Wg7RC83LXOt02gXxzBAL1CtKuvFKGTL5bJjW5XD0UjS
UU38Kd/bzFM+TgZ3uOII+dsT4fo9qDg+PMArU5jm6M31pIYieIUynY0sjkbMITbL
cc/uG0P7AgMBAAECggEAINz0G0t/eRbIkcLJBdlC7jMWDE0cbohVvErLQ8aAgw2+
ptvJHpuplUiuyARt13VZlhFBP7JlF3dMsy14zCg4G20CMHctYB4p4ZCwKyKfGkma
f8DtpiHFw2YxYdAmwrHI578NKQwZ4A4yMBshD1JAZMgLyKAN9xVk6Za+oMnCords
ugfsbge0P5Y4TFG01tILQYkc7k9bzZ5Ps0IaC8g0PocieC9OQ3DyqXbKm4lelUVu
5KEuoUHdPvTibLsNc6lq9oYy7BFQvs+HFum2UMW3pHtz1A0boU7VEKL1WxiutH/9
zyNkkDhI0189pMdtxK9Y2ZM6RibIoah0uX1w9T3ewQKBgQDyxwojXjJeMIa32qEq
qeDSjzRqkNTa3kBYL+LM/C08yeLDFuIg7nYKFeBQRRWpTS2NkN/QQAyoagcG/w1H
8q+Z5nWq2AasskTKQH046QN/dHHjhG7+Jk+fq/No0OOm6Anoknin+uc0+UlWjSJN
Whkt8h51FfEQ6akHqO/4MKkoNwKBgQDVf34Yew2HUC0XE9iQnON18cbcl6GXAVwT
fUDrNuoHS6q2sIey2uJ5iT1tQqYIauXOo5eMvuFktla35X8iuuHRggASJJyLPU+D
WzHpLraByWeVy27cEwlaw2LYOIQGpa2HlvGih+haqbj79tvAOXTmNwdP8+7vuqdk
jAaAM/GYXQKBgQCfOkn87l/shLkmxl6j460PjFrddcYVEmVzMVz4AoEM+IAgYdbH
sH58mOJ44waU9ohk69rO8+MZZgjb3tXwFUx0jMEp3utpwrX5TJiUhccEhfPYO9is
GaZpW9aWLULSCifNgJtf2OBhTwp5mLEhuHEBQGYXdt+XrxhsbLGOvyOCuwKBgFfc
Aa5dZXHcAtJObn8EsW6mMuow1GTqQFQc5YxmquSZtQU9nHp0LWNKoSbHmMA6DZx+
Ii3fl630g7dmEG3gbnHjh9fvjSSX9JLgAqgtexnqImC4uUSD6QObCKBmkZ6Sq9jy
uznhqDM3SVMXgdOXUY4z8yRqBFhPffeY0EwOFExZAoGAakWGFjNBadYqLNwkwtzH
rgeZkH3NeBAc8bkWRZJKP50OL/yKgqWFP5XLoLHpkV04YC4EfAhIv6My3c3+8r8w
oYMSTTCkfFRWCAMjzgDO1uGva/n9Y4XYW099CgHMPbcrOw3f8zZFzAEZzhT8r6gc
zJ1Pr16JsgLiO4jrV5q6DY8=
-----END PRIVATE KEY-----
";

struct Responses {
    /// Claims for the next ID token, merged over the defaults.
    claims: Value,
    refresh_token: Option<String>,
    /// The identity each granted refresh token renews, by token.
    grants: BTreeMap<String, Value>,
    /// The scopes discovery lists in `scopes_supported`.
    scopes_supported: Vec<String>,
    discovery_status: u16,
    token_status: u16,
    /// How many of the next token requests fail at the network level.
    token_disconnects: usize,
    /// Bodies of the token requests the issuer received.
    token_forms: Vec<String>,
    /// The `Authorization` header of each token request.
    token_authorizations: Vec<Option<String>>,
    /// Whether refresh-token grants are answered with an ID token.
    refresh_id_token: bool,
    /// The UserInfo response body and status.
    userinfo: Value,
    userinfo_status: u16,
}

/// A fake OpenID Connect issuer. It serves discovery and a JWKS, answers the
/// token endpoint with an ID token built from [`OidcIssuer::set_claims`] (and a
/// refresh token when one is set), and signs any claims with
/// [`OidcIssuer::sign`], for CI tokens and other callers. Tokens it issues are
/// stamped with its clock: the wall clock, or the one given to
/// [`OidcIssuer::start_with_clock`].
///
/// The issuer is the server's base URL. Point a provider at
/// [`OidcIssuer::issuer`] and its JWKS at [`OidcIssuer::jwks_url`].
pub struct OidcIssuer {
    http: FakeHttp,
    keys: Arc<IssuerKeys>,
    responses: Arc<Mutex<Responses>>,
    clock: Arc<dyn Clock>,
}

impl OidcIssuer {
    pub async fn start() -> Self {
        Self::start_with_clock(Arc::new(SystemClock)).await
    }

    pub async fn start_with_clock(clock: Arc<dyn Clock>) -> Self {
        let keys = Arc::new(IssuerKeys::fixed());
        let http = FakeHttp::start().await;
        let base = http.url().to_owned();
        let responses = Arc::new(Mutex::new(Responses {
            claims: json!({
                "aud": "client-123",
                "sub": "subject-1",
                "name": "OIDC User",
            }),
            refresh_token: Some("refresh-token".to_owned()),
            grants: BTreeMap::new(),
            scopes_supported: ["openid", "email", "profile", "offline_access"]
                .map(str::to_owned)
                .to_vec(),
            discovery_status: 200,
            token_status: 200,
            token_disconnects: 0,
            token_forms: Vec::new(),
            token_authorizations: Vec::new(),
            refresh_id_token: true,
            userinfo: json!({}),
            userinfo_status: 200,
        }));
        let shared = Arc::clone(&responses);
        let served = Arc::clone(&keys);
        let issued = Arc::clone(&clock);
        http.route(move |request: &RecordedRequest| {
            let mut responses = shared.lock().expect("issuer lock");
            match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/.well-known/openid-configuration") => {
                    if responses.discovery_status != 200 {
                        return json_response(
                            responses.discovery_status,
                            &json!({ "error": "unavailable" }),
                        );
                    }
                    json_response(200, &discovery(&base, &responses.scopes_supported))
                }
                ("GET", "/.well-known/jwks") => json_response(200, &served.jwks()),
                ("GET", "/userinfo") => {
                    if request.header("authorization") != Some("Bearer access-token") {
                        return json_response(401, &json!({ "error": "invalid_token" }));
                    }
                    json_response(responses.userinfo_status, &responses.userinfo)
                }
                ("POST", "/token") => {
                    let form = String::from_utf8_lossy(&request.body).into_owned();
                    let refreshing = form.contains("grant_type=refresh_token");
                    responses.token_forms.push(form);
                    responses
                        .token_authorizations
                        .push(request.header("authorization").map(str::to_owned));
                    if responses.token_disconnects > 0 {
                        responses.token_disconnects -= 1;
                        return FakeResponse::disconnect();
                    }
                    if responses.token_status != 200 {
                        return json_response(
                            responses.token_status,
                            &json!({ "error": "server_error" }),
                        );
                    }
                    let presented = url::form_urlencoded::parse(&request.body)
                        .find(|(name, _)| name == "refresh_token")
                        .map(|(_, token)| token.into_owned());
                    let granted = presented
                        .as_ref()
                        .and_then(|token| responses.grants.get(token).cloned());
                    let (mut claims, refresh_token) = match granted {
                        Some(claims) => (claims, presented),
                        None => (responses.claims.clone(), responses.refresh_token.clone()),
                    };
                    let now = issued.now().unix_timestamp();
                    let object = claims.as_object_mut().expect("claims are an object");
                    object.insert("iss".to_owned(), json!(base));
                    object.insert("iat".to_owned(), json!(now));
                    object.insert("exp".to_owned(), json!(now + 3600));
                    let mut body = json!({
                        "access_token": "access-token",
                        "token_type": "Bearer",
                        "expires_in": 3600,
                        "id_token": served.sign_rs256(&claims),
                    });
                    if let Some(refresh_token) = &refresh_token {
                        body["refresh_token"] = json!(refresh_token);
                    }
                    if refreshing && !responses.refresh_id_token {
                        body.as_object_mut()
                            .expect("token response is an object")
                            .remove("id_token");
                    }
                    json_response(200, &body)
                }
                _ => json_response(404, &json!({ "error": "not_found", "path": request.path })),
            }
        });
        Self {
            http,
            keys,
            responses,
            clock,
        }
    }

    /// Signs `claims` as an ES256 JWT with `typ`, exactly as given, as Cloud
    /// Services signs ID tokens and creation grants.
    pub fn sign_es256(&self, typ: &str, claims: &Value) -> String {
        self.keys.sign_es256(typ, claims)
    }

    /// Signs the claims `claims` builds from the issuer's time, as an ES256 JWT with `typ`.
    pub fn sign_es256_stamped(&self, typ: &str, claims: impl FnOnce(i64) -> Value) -> String {
        self.sign_es256(typ, &claims(self.clock.now().unix_timestamp()))
    }

    /// Signs the claims `claims` builds from the issuer's time, as an RS256 JWT.
    pub fn sign_stamped(&self, claims: impl FnOnce(i64) -> Value) -> String {
        self.sign(&claims(self.clock.now().unix_timestamp()))
    }

    /// A services grant for `tenant` on the server whose key ID is `server_key`,
    /// naming the Mattrax account `subject` with a verified `email`.
    pub fn services_grant(
        &self,
        server_key: &str,
        tenant: &mttx_domain::TenantId,
        subject: &str,
        email: &str,
    ) -> String {
        self.sign_es256_stamped(crate::keys::GRANT_TYPE, |now| {
            json!({
                "iss": self.issuer(),
                "aud": server_key,
                "tenant_id": tenant.as_str(),
                "sub": subject,
                "email": email,
                "email_verified": true,
                "iat": now,
                "exp": now + 300,
            })
        })
    }

    /// A Mattrax SSO ID token for the server whose key ID is `audience`, bound to the key
    /// whose thumbprint is `jkt`, as Cloud Services mints it for `mttx`.
    pub fn id_token(&self, audience: &str, subject: &str, email: &str, jkt: &str) -> String {
        self.sign_es256_stamped("JWT", |now| {
            json!({
                "iss": self.issuer(),
                "aud": audience,
                "sub": subject,
                "email": email,
                "email_verified": true,
                "cnf": { "jkt": jkt },
                "iat": now,
                "exp": now + 300,
            })
        })
    }

    /// The issuer identifier, which is also the base URL.
    pub fn issuer(&self) -> &str {
        self.http.url()
    }

    pub fn jwks_url(&self) -> String {
        format!("{}/.well-known/jwks", self.issuer())
    }

    /// Sign `claims` as an RS256 JWT, exactly as given.
    pub fn sign(&self, claims: &Value) -> String {
        self.keys.sign_rs256(claims)
    }

    /// The ID token claims issued from the token endpoint. `iss`, `iat` and
    /// `exp` are filled in when a token is issued.
    pub fn set_claims(&self, claims: Value) {
        self.responses.lock().expect("issuer lock").claims = claims;
    }

    /// Grants `refresh_token` to the identity `claims` describes. A refresh grant with it
    /// answers with an ID token for those claims, and the issuer never expires a grant.
    pub fn grant(&self, refresh_token: &str, claims: Value) {
        self.responses
            .lock()
            .expect("issuer lock")
            .grants
            .insert(refresh_token.to_owned(), claims);
    }

    /// Set the identity the token endpoint signs in: the nonce to echo, the
    /// email and whether it is verified.
    pub fn set_identity(&self, nonce: Option<&str>, email: &str, email_verified: bool) {
        let mut responses = self.responses.lock().expect("issuer lock");
        let object = responses
            .claims
            .as_object_mut()
            .expect("claims are an object");
        object.insert("nonce".to_owned(), json!(nonce.unwrap_or_default()));
        object.insert("email".to_owned(), json!(email));
        object.insert("email_verified".to_owned(), json!(email_verified));
    }

    /// Lists `scopes` in discovery's `scopes_supported`. Without
    /// `offline_access` listed, a real IdP doesn't grant refresh tokens.
    pub fn set_scopes_supported(&self, scopes: &[&str]) {
        self.responses.lock().expect("issuer lock").scopes_supported =
            scopes.iter().map(|scope| (*scope).to_owned()).collect();
    }

    /// Return this refresh token from the token endpoint, or none.
    pub fn set_refresh_token(&self, refresh_token: Option<&str>) {
        self.responses.lock().expect("issuer lock").refresh_token =
            refresh_token.map(str::to_owned);
    }

    /// Close the connection on the next `count` token requests without
    /// answering, as a network failure. They are still recorded.
    pub fn disconnect_token_requests(&self, count: usize) {
        self.responses
            .lock()
            .expect("issuer lock")
            .token_disconnects = count;
    }

    pub fn set_token_status(&self, status: u16) {
        self.responses.lock().expect("issuer lock").token_status = status;
    }

    /// Whether refresh-token grants are answered with an ID token. Without
    /// one, the server reads UserInfo.
    pub fn set_refresh_id_token(&self, issue: bool) {
        self.responses.lock().expect("issuer lock").refresh_id_token = issue;
    }

    /// The UserInfo endpoint's answer to the access token it issued.
    pub fn set_userinfo(&self, status: u16, body: Value) {
        let mut responses = self.responses.lock().expect("issuer lock");
        responses.userinfo_status = status;
        responses.userinfo = body;
    }

    /// How many requests the issuer received for `path`.
    pub fn requests_to(&self, path: &str) -> usize {
        self.http
            .requests()
            .iter()
            .filter(|request| request.path == path)
            .count()
    }

    pub fn set_discovery_status(&self, status: u16) {
        self.responses.lock().expect("issuer lock").discovery_status = status;
    }

    /// The `Authorization` header of every token request received so far.
    pub fn token_authorizations(&self) -> Vec<Option<String>> {
        self.responses
            .lock()
            .expect("issuer lock")
            .token_authorizations
            .clone()
    }

    /// The bodies of every token request received so far.
    pub fn token_forms(&self) -> Vec<String> {
        self.responses
            .lock()
            .expect("issuer lock")
            .token_forms
            .clone()
    }
}

/// The keys every fake issuer signs with, and the JWKS that verifies them. The
/// RS256 key signs ID tokens; the ES256 key signs Cloud Services' tokens and
/// creation grants.
pub struct IssuerKeys {
    rsa: apple_certs::PrivateKey,
    ec: p256::ecdsa::SigningKey,
    jwks: Value,
}

impl IssuerKeys {
    /// The fixed test keys, so every issuer and in-process verifier agrees.
    pub fn fixed() -> Self {
        let rsa = apple_certs::PrivateKey::from_pem(SIGNING_KEY_PEM).expect("signing key");
        let ec = p256::ecdsa::SigningKey::from_slice(&[0x5A; 32]).expect("a valid P-256 scalar");
        let point = ec.verifying_key().to_sec1_point(false);
        let ec_jwk = json!({
            "kty": "EC",
            "use": "sig",
            "alg": "ES256",
            "crv": "P-256",
            "kid": EC_KID,
            "x": URL_SAFE_NO_PAD.encode(point.x().expect("uncompressed point")),
            "y": URL_SAFE_NO_PAD.encode(point.y().expect("uncompressed point")),
        });
        let jwks = json!({ "keys": [rsa_jwk(&rsa), ec_jwk] });
        Self { rsa, ec, jwks }
    }

    /// The JWKS that verifies every token these keys sign.
    pub fn jwks(&self) -> Value {
        self.jwks.clone()
    }

    /// Signs `claims` as an RS256 JWT, exactly as given.
    pub fn sign_rs256(&self, claims: &Value) -> String {
        sign(&self.rsa, claims)
    }

    /// Signs `claims` as an ES256 JWT with `typ`, exactly as given.
    pub fn sign_es256(&self, typ: &str, claims: &Value) -> String {
        crate::keys::sign_es256(
            &self.ec,
            &json!({ "alg": "ES256", "typ": typ, "kid": EC_KID }),
            claims,
        )
    }
}

/// The discovery document of an issuer whose base URL is `issuer`.
pub fn discovery(issuer: &str, scopes_supported: &[String]) -> Value {
    json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/authorize"),
        "token_endpoint": format!("{issuer}/token"),
        "jwks_uri": format!("{issuer}/.well-known/jwks"),
        "userinfo_endpoint": format!("{issuer}/userinfo"),
        "response_types_supported": ["code"],
        "subject_types_supported": ["public"],
        "scopes_supported": scopes_supported,
        "id_token_signing_alg_values_supported": ["RS256", "ES256"],
    })
}

/// The JWKS that verifies [`sign_test_token`] and the other fixed test keys, for
/// in-process issuers that serve it without a socket.
pub fn test_jwks() -> Value {
    IssuerKeys::fixed().jwks()
}

/// Sign `claims` as an RS256 JWT with the fixed test key, exactly as given.
pub fn sign_test_token(claims: &Value) -> String {
    IssuerKeys::fixed().sign_rs256(claims)
}

fn json_response(status: u16, body: &Value) -> FakeResponse {
    FakeResponse::json(StatusCode::from_u16(status).expect("status"), body)
}

fn rsa_jwk(key: &apple_certs::PrivateKey) -> Value {
    let spki_der = key.public_key_spki_der().expect("public key");
    let spki = spki::SubjectPublicKeyInfoRef::from_der(&spki_der).expect("parse SPKI");
    let rsa = pkcs1::RsaPublicKeyRef::from_der(spki.subject_public_key.raw_bytes())
        .expect("parse RSA public key");
    json!({
        "kty": "RSA",
        "use": "sig",
        "alg": "RS256",
        "kid": KID,
        "n": URL_SAFE_NO_PAD.encode(rsa.modulus.as_bytes()),
        "e": URL_SAFE_NO_PAD.encode(rsa.public_exponent.as_bytes()),
    })
}

fn sign(key: &apple_certs::PrivateKey, claims: &Value) -> String {
    let header = json!({ "alg": "RS256", "typ": "JWT", "kid": KID });
    let signing_input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let signature = key
        .sign_pkcs1v15_sha256(signing_input.as_bytes())
        .expect("sign token");
    format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(signature))
}

/// The claims of one GitHub Actions job.
#[derive(Clone, Debug)]
pub struct GithubJob {
    pub repository: String,
    pub git_ref: String,
    pub environment: Option<String>,
}

impl GithubJob {
    pub fn new(repository: &str, git_ref: &str) -> Self {
        Self {
            repository: repository.to_owned(),
            git_ref: git_ref.to_owned(),
            environment: None,
        }
    }

    pub fn environment(mut self, environment: &str) -> Self {
        self.environment = Some(environment.to_owned());
        self
    }
}

/// Stands in for GitHub Actions: an [`OidcIssuer`] that issues CI tokens with
/// GitHub's claims. Point a server at it with [`crate::TestServerBuilder::github`].
pub struct GithubActions {
    issuer: OidcIssuer,
}

impl GithubActions {
    pub async fn start() -> Self {
        Self {
            issuer: OidcIssuer::start().await,
        }
    }

    pub fn jwks_url(&self) -> String {
        self.issuer.jwks_url()
    }

    /// A signed OIDC token for `job`, as `mttx` requests it inside a workflow.
    pub fn token(&self, job: &GithubJob) -> String {
        self.issuer.sign_stamped(|now| {
            json!({
                "iss": "https://token.actions.githubusercontent.com",
                "aud": PUBLIC_URL,
                "iat": now,
                "exp": now + 300,
                "repository": job.repository,
                "ref": job.git_ref,
                "environment": job.environment,
                "workflow": "Mattrax",
                "run_id": "1",
                "sha": "0000000000000000000000000000000000000000",
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use jsonwebtoken::jwk::JwkSet;
    use jsonwebtoken::{Algorithm, DecodingKey, Validation};

    use super::*;

    /// Every token the issuer signs verifies, by its `kid`, against the JWKS it serves.
    #[tear_pbt::test]
    fn every_signed_token_verifies_against_the_served_jwks(
        subject: String,
        email: String,
        es256: bool,
    ) {
        let keys = IssuerKeys::fixed();
        let claims = json!({ "sub": subject, "email": email });
        let token = if es256 {
            keys.sign_es256("JWT", &claims)
        } else {
            keys.sign_rs256(&claims)
        };
        let header = jsonwebtoken::decode_header(&token).expect("a JWT header");
        let jwks: JwkSet = serde_json::from_value(keys.jwks()).expect("a JWKS");
        let jwk = jwks
            .find(&header.kid.expect("a kid"))
            .expect("the JWKS serves the token's key");
        let key = DecodingKey::from_jwk(jwk).expect("a usable key");
        let mut validation = Validation::new(header.alg);
        validation.required_spec_claims.clear();
        validation.validate_exp = false;
        validation.validate_aud = false;
        let decoded = jsonwebtoken::decode::<Value>(&token, &key, &validation)
            .expect("the token verifies against the served key");
        assert_eq!(decoded.claims, claims);
        assert_eq!(
            header.alg,
            if es256 {
                Algorithm::ES256
            } else {
                Algorithm::RS256
            }
        );
    }
}
