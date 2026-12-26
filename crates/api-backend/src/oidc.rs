//! OpenID Connect: each issuer's discovery document and keys, and the one
//! check every token goes through: ID tokens at sign-in and refresh, bearer
//! tokens from token providers, Mattrax SSO tokens and creation grants.
//!
//! Every request goes through `Egress`. Tenant-driven requests use
//! `Policy::Safe` and the trusted server provider uses `Policy::Trusted`, so
//! a tenant naming the server's issuer can't reuse its permissive fetches.

use std::future::Future;
use std::pin::Pin;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use mttx_domain::Timestamp;
use mttx_egress::{Egress, Policy, Request};
use openidconnect::JsonWebKey as _;
use openidconnect::core::{
    CoreIdToken, CoreIdTokenVerifier, CoreJsonWebKeySet, CoreJwsSigningAlgorithm,
    CoreProviderMetadata,
};
use openidconnect::{
    AsyncHttpClient, AuthType, ClaimsVerificationError, ClientId, ClientSecret, IssuerUrl, Nonce,
};
use serde_json::Value;
use url::Url;

use crate::fetch_cache::FetchCache;

/// The algorithms a bearer token may be signed with.
pub const BEARER_ALGS: [CoreJwsSigningAlgorithm; 3] = [
    CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256,
    CoreJwsSigningAlgorithm::EcdsaP256Sha256,
    CoreJwsSigningAlgorithm::EcdsaP384Sha384,
];

/// An issuer's discovery document and signing keys, as it served them.
#[derive(Clone, Debug)]
pub struct Issuer {
    pub issuer: IssuerUrl,
    pub keys: CoreJsonWebKeySet,
    pub document: Value,
}

/// Issuers' documents and keys, by issuer and fetch policy.
pub type Issuers = FetchCache<Issuer>;

/// Why a token doesn't verify.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BearerError {
    /// The token isn't a JWT with a readable header and claims.
    Malformed,
    /// No key the issuer serves verifies the signature, even after a refetch.
    Signature,
    /// The claims don't verify: issuer, audience, times, nonce or type.
    Invalid(String),
    /// The issuer couldn't be reached.
    Unreachable(String),
}

impl std::fmt::Display for BearerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed => f.write_str("the token is malformed"),
            Self::Signature => f.write_str("the token's signature doesn't verify"),
            Self::Invalid(message) | Self::Unreachable(message) => f.write_str(message),
        }
    }
}

/// What a token must verify against.
#[derive(Clone, Copy, Debug)]
pub struct Check<'a> {
    /// The audience, which is the client ID.
    pub client_id: &'a str,
    /// The client secret of a confidential client.
    pub client_secret: Option<&'a str>,
    pub algs: &'a [CoreJwsSigningAlgorithm],
    /// The nonce the request sent, when it sent one.
    pub nonce: Option<&'a str>,
    /// The `typ` header the token must carry. `None` accepts an absent one or `JWT`.
    pub typ: Option<&'a str>,
}

impl<'a> Check<'a> {
    /// A bearer token for `audience`, verified as a public client.
    pub fn bearer(audience: &'a str) -> Self {
        Self {
            client_id: audience,
            client_secret: None,
            algs: &BEARER_ALGS,
            nonce: None,
            typ: None,
        }
    }
}

/// The HTTP client `openidconnect` uses, sending every request through `Egress`
/// with `policy`.
pub struct SafeHttp {
    pub egress: Arc<dyn Egress>,
    pub policy: Policy,
}

impl<'c> AsyncHttpClient<'c> for SafeHttp {
    type Error = std::io::Error;
    type Future =
        Pin<Box<dyn Future<Output = Result<http::Response<Vec<u8>>, std::io::Error>> + Send + 'c>>;

    fn call(&'c self, request: http::Request<Vec<u8>>) -> Self::Future {
        Box::pin(send_http(Arc::clone(&self.egress), self.policy, request))
    }
}

async fn send_http(
    egress: Arc<dyn Egress>,
    policy: Policy,
    request: http::Request<Vec<u8>>,
) -> Result<http::Response<Vec<u8>>, std::io::Error> {
    let (parts, body) = request.into_parts();
    let url = Url::parse(&parts.uri.to_string())
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let mut outgoing = Request::new(parts.method, url);
    outgoing.headers = parts.headers;
    outgoing.body = Bytes::from(body);
    let response = egress
        .send(policy, outgoing)
        .await
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    let mut out = http::Response::new(response.body.to_vec());
    *out.status_mut() = response.status;
    *out.headers_mut() = response.headers;
    Ok(out)
}

fn discovery_url(issuer: &str) -> String {
    format!(
        "{}/.well-known/openid-configuration",
        mttx_config_schema::normalise_issuer(issuer)
    )
}

async fn fetch_json(egress: &dyn Egress, policy: Policy, url: &str) -> Result<Value, BearerError> {
    let url = Url::parse(url).map_err(|error| BearerError::Unreachable(error.to_string()))?;
    let response = egress
        .send(policy, Request::new(http::Method::GET, url))
        .await
        .map_err(|error| BearerError::Unreachable(error.to_string()))?;
    if !response.status.is_success() {
        return Err(BearerError::Unreachable(format!(
            "the issuer answered {}",
            response.status
        )));
    }
    serde_json::from_slice(&response.body).map_err(|error| BearerError::Invalid(error.to_string()))
}

async fn fetch_issuer(
    egress: &dyn Egress,
    policy: Policy,
    issuer: &str,
) -> Result<Issuer, BearerError> {
    let document = fetch_json(egress, policy, &discovery_url(issuer)).await?;
    let named = document
        .get("issuer")
        .and_then(Value::as_str)
        .filter(|named| {
            mttx_config_schema::normalise_issuer(named)
                == mttx_config_schema::normalise_issuer(issuer)
        })
        .ok_or_else(|| {
            BearerError::Invalid("the discovery document names another issuer".to_owned())
        })?;
    let jwks_uri = document
        .get("jwks_uri")
        .and_then(Value::as_str)
        .ok_or_else(|| BearerError::Invalid("the discovery document has no jwks_uri".to_owned()))?;
    let keys: CoreJsonWebKeySet =
        serde_json::from_value(fetch_json(egress, policy, jwks_uri).await?)
            .map_err(|error| BearerError::Invalid(error.to_string()))?;
    Ok(Issuer {
        issuer: IssuerUrl::new(named.to_owned())
            .map_err(|error| BearerError::Invalid(error.to_string()))?,
        keys,
        document,
    })
}

async fn cached_issuer(
    issuers: &Issuers,
    egress: &dyn Egress,
    now: Timestamp,
    policy: Policy,
    issuer: &str,
) -> Result<Issuer, BearerError> {
    issuers
        .get(
            mttx_config_schema::normalise_issuer(issuer),
            policy,
            now,
            || fetch_issuer(egress, policy, issuer),
        )
        .await
}

/// One segment of a JWT as JSON, verifying nothing: 0 is the header, 1 the claims.
fn jwt_part(token: &str, index: usize) -> Option<Value> {
    let bytes = URL_SAFE_NO_PAD.decode(token.split('.').nth(index)?).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The issuer a token names, read without verifying it. Only used to choose
/// which issuer verifies it.
pub fn unverified_issuer(token: &str) -> Option<String> {
    jwt_part(token, 1)?.get("iss")?.as_str().map(str::to_owned)
}

fn typ_accepted(typ: Option<&str>, required: Option<&str>) -> bool {
    match required {
        None => typ.is_none_or(|typ| typ.eq_ignore_ascii_case("JWT")),
        Some(required) => typ == Some(required),
    }
}

/// Verifies `token` against `keys`, which `issuer` serves: its signature, issuer
/// (a trailing slash doesn't count), audience, `exp`, `nbf` at `now`, and the
/// nonce when `check` has one. Returns its claims.
pub fn verify_jwt(
    keys: &CoreJsonWebKeySet,
    issuer: &IssuerUrl,
    token: &str,
    check: Check<'_>,
    now: i64,
) -> Result<Value, BearerError> {
    let claims = jwt_part(token, 1).ok_or(BearerError::Malformed)?;
    let id_token = CoreIdToken::from_str(token).map_err(|_| BearerError::Malformed)?;
    let named = claims
        .get("iss")
        .and_then(Value::as_str)
        .ok_or_else(|| BearerError::Invalid("the token has no issuer".to_owned()))?;
    if mttx_config_schema::normalise_issuer(named)
        != mttx_config_schema::normalise_issuer(issuer.as_str())
    {
        return Err(BearerError::Invalid(
            "the token names another issuer".to_owned(),
        ));
    }
    let named = IssuerUrl::new(named.to_owned())
        .map_err(|error| BearerError::Invalid(error.to_string()))?;
    let clock = move || {
        chrono::DateTime::from_timestamp(now, 0).unwrap_or(chrono::DateTime::<chrono::Utc>::MAX_UTC)
    };
    let verifier = match check.client_secret {
        Some(secret) => CoreIdTokenVerifier::new_confidential_client(
            ClientId::new(check.client_id.to_owned()),
            ClientSecret::new(secret.to_owned()),
            named,
            keys.clone(),
        ),
        None => CoreIdTokenVerifier::new_public_client(
            ClientId::new(check.client_id.to_owned()),
            named,
            keys.clone(),
        ),
    }
    .set_allowed_algs(check.algs.iter().cloned())
    .set_time_fn(clock);
    let expected = check.nonce;
    let nonce = move |received: Option<&Nonce>| match expected {
        None => Ok(()),
        Some(expected) if received.map(|value| value.secret().as_str()) == Some(expected) => Ok(()),
        Some(_) => Err("the nonce doesn't match".to_owned()),
    };
    match id_token.claims(&verifier, nonce) {
        Ok(_) => {}
        Err(ClaimsVerificationError::SignatureVerification(_)) => {
            return Err(BearerError::Signature);
        }
        Err(error) => return Err(BearerError::Invalid(error.to_string())),
    }
    if claims
        .get("nbf")
        .and_then(Value::as_f64)
        .is_some_and(|nbf| nbf > now as f64)
    {
        return Err(BearerError::Invalid("the token isn't valid yet".to_owned()));
    }
    Ok(claims)
}

/// Runs `verify` on `issuer`'s cached keys. When `is_signature` accepts its
/// failure, the keys are refetched (at most once a minute) and `verify` runs
/// once more.
pub async fn with_keys<T, E>(
    issuers: &Issuers,
    egress: &dyn Egress,
    now: Timestamp,
    policy: Policy,
    issuer: &str,
    verify: impl Fn(&Issuer) -> Result<T, E>,
    is_signature: impl Fn(&E) -> bool,
) -> Result<T, E>
where
    E: From<BearerError>,
{
    let cached = cached_issuer(issuers, egress, now, policy, issuer).await?;
    match verify(&cached) {
        Err(error) if is_signature(&error) => {}
        outcome => return outcome,
    }
    let fresh = issuers
        .refetch(
            mttx_config_schema::normalise_issuer(issuer),
            policy,
            now,
            || fetch_issuer(egress, policy, issuer),
        )
        .await?
        .ok_or(BearerError::Signature)?;
    verify(&fresh)
}

/// Verifies `token` as an ID or bearer token of `issuer`, with its cached keys.
pub async fn verify_token(
    issuers: &Issuers,
    egress: &dyn Egress,
    now: Timestamp,
    policy: Policy,
    issuer: &str,
    token: &str,
    check: Check<'_>,
) -> Result<Value, BearerError> {
    let header = jwt_part(token, 0).ok_or(BearerError::Malformed)?;
    if !typ_accepted(header.get("typ").and_then(Value::as_str), check.typ) {
        return Err(BearerError::Invalid(
            "the token's type isn't accepted here".to_owned(),
        ));
    }
    with_keys(
        issuers,
        egress,
        now,
        policy,
        issuer,
        |cached| {
            verify_jwt(
                &cached.keys,
                &cached.issuer,
                token,
                check,
                now.unix_timestamp(),
            )
        },
        |error| matches!(error, BearerError::Signature),
    )
    .await
}

/// Checks the signature of a JWT that isn't an OpenID Connect token, with
/// `alg` and one of `keys`. Returns its header and claims; the caller checks
/// those.
pub fn verify_jws(
    keys: &CoreJsonWebKeySet,
    alg: &CoreJwsSigningAlgorithm,
    token: &str,
) -> Result<(Value, Value), BearerError> {
    let header = jwt_part(token, 0).ok_or(BearerError::Malformed)?;
    let claims = jwt_part(token, 1).ok_or(BearerError::Malformed)?;
    let (signing_input, signature) = token.rsplit_once('.').ok_or(BearerError::Malformed)?;
    let signature = URL_SAFE_NO_PAD
        .decode(signature)
        .map_err(|_| BearerError::Malformed)?;
    if keys.keys().iter().any(|key| {
        key.verify_signature(alg, signing_input.as_bytes(), &signature)
            .is_ok()
    }) {
        Ok((header, claims))
    } else {
        Err(BearerError::Signature)
    }
}

/// The issuer's discovery document, with its cached keys, for sign-in and refresh.
pub async fn provider_metadata(
    issuers: &Issuers,
    egress: &dyn Egress,
    now: Timestamp,
    policy: Policy,
    issuer: &str,
) -> Result<CoreProviderMetadata, BearerError> {
    let cached = cached_issuer(issuers, egress, now, policy, issuer).await?;
    let metadata: CoreProviderMetadata = serde_json::from_value(cached.document)
        .map_err(|error| BearerError::Invalid(error.to_string()))?;
    Ok(metadata.set_jwks(cached.keys))
}

/// Whether the provider offers the `offline_access` scope.
pub fn offers_offline_access(metadata: &CoreProviderMetadata) -> bool {
    metadata.scopes_supported().is_some_and(|scopes| {
        scopes
            .iter()
            .any(|scope| scope.as_str() == "offline_access")
    })
}

/// Client authentication follows discovery: `client_secret_basic`, else
/// `client_secret_post`. A public client (no secret) sends its client ID in
/// the body.
pub fn auth_type(metadata: &CoreProviderMetadata, has_secret: bool) -> AuthType {
    let supports = |method: &str| {
        metadata
            .token_endpoint_auth_methods_supported()
            .is_some_and(|methods| methods.iter().any(|supported| supported.as_ref() == method))
    };
    if !has_secret || (supports("client_secret_post") && !supports("client_secret_basic")) {
        AuthType::RequestBody
    } else {
        AuthType::BasicAuth
    }
}

/// How long a sign-in request may take end to end.
pub const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(30);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::BTreeMap;

    use http::{HeaderMap, StatusCode};
    use p256::ecdsa::signature::Signer as _;
    use p256::ecdsa::{Signature, SigningKey};
    use serde_json::json;
    use sha2::{Digest as _, Sha256};

    use super::*;

    const ISSUER: &str = "https://token.actions.githubusercontent.com";
    const NOW: i64 = 1_800_000_000;

    struct Served(BTreeMap<String, Value>);

    impl Egress for Served {
        fn send(&self, _: Policy, request: Request) -> mttx_egress::SendFuture<'_> {
            let answer = match self.0.get(request.url.as_str()) {
                Some(body) => (StatusCode::OK, body.to_string()),
                None => (StatusCode::NOT_FOUND, String::new()),
            };
            Box::pin(async move {
                Ok(mttx_egress::Response {
                    status: answer.0,
                    headers: HeaderMap::new(),
                    body: Bytes::from(answer.1),
                })
            })
        }
    }

    fn key() -> SigningKey {
        let bytes: [u8; 32] = Sha256::digest(b"oidc unit test key").into();
        SigningKey::from_slice(&bytes).unwrap()
    }

    /// The minimal discovery document GitHub Actions serves: no endpoints.
    fn served(key: &SigningKey) -> Served {
        let point = key.verifying_key().to_sec1_point(false);
        let jwks = json!({"keys": [{
            "kty": "EC",
            "crv": "P-256",
            "kid": "k1",
            "alg": "ES256",
            "use": "sig",
            "x": URL_SAFE_NO_PAD.encode(point.x().unwrap()),
            "y": URL_SAFE_NO_PAD.encode(point.y().unwrap()),
        }]});
        let discovery = json!({
            "issuer": ISSUER,
            "jwks_uri": format!("{ISSUER}/.well-known/jwks"),
            "subject_types_supported": ["public", "pairwise"],
            "response_types_supported": ["id_token"],
            "id_token_signing_alg_values_supported": ["RS256"],
            "scopes_supported": ["openid"],
        });
        Served(BTreeMap::from([
            (
                format!("{ISSUER}/.well-known/openid-configuration"),
                discovery,
            ),
            (format!("{ISSUER}/.well-known/jwks"), jwks),
        ]))
    }

    fn sign(key: &SigningKey, claims: &Value) -> String {
        let header =
            URL_SAFE_NO_PAD.encode(json!({"alg": "ES256", "kid": "k1", "typ": "JWT"}).to_string());
        let input = format!("{header}.{}", URL_SAFE_NO_PAD.encode(claims.to_string()));
        let signature: Signature = key.sign(input.as_bytes());
        format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature.to_bytes()))
    }

    fn claims(issuer: &str, nbf: i64) -> Value {
        json!({
            "iss": issuer,
            "aud": "mattrax",
            "sub": "repo:owner/repo:ref:refs/heads/main",
            "iat": NOW - 10,
            "exp": NOW + 300,
            "nbf": nbf,
        })
    }

    #[tokio::test]
    async fn a_token_whose_issuer_ends_in_a_slash_verifies_against_a_minimal_discovery_document() {
        let key = key();
        let now = Timestamp::from_unix_timestamp(NOW).unwrap();
        let token = sign(&key, &claims(&format!("{ISSUER}/"), NOW - 10));
        let verified = verify_token(
            &Issuers::default(),
            &served(&key),
            now,
            Policy::Safe,
            ISSUER,
            &token,
            Check::bearer("mattrax"),
        )
        .await;
        assert_eq!(
            verified.unwrap()["sub"],
            "repo:owner/repo:ref:refs/heads/main"
        );
    }

    #[tokio::test]
    async fn a_token_is_refused_until_its_not_before_time() {
        let key = key();
        let egress = served(&key);
        let now = Timestamp::from_unix_timestamp(NOW).unwrap();
        let verify = |nbf| {
            let token = sign(&key, &claims(ISSUER, nbf));
            let issuers = Issuers::default();
            let egress = &egress;
            async move {
                verify_token(
                    &issuers,
                    egress,
                    now,
                    Policy::Safe,
                    ISSUER,
                    &token,
                    Check::bearer("mattrax"),
                )
                .await
            }
        };
        assert!(verify(NOW).await.is_ok());
        assert!(matches!(
            verify(NOW + 1).await,
            Err(BearerError::Invalid(_))
        ));
    }

    #[tear_pbt::test]
    fn only_an_absent_or_jwt_type_is_accepted_unless_a_type_is_required(typ: Option<String>) {
        let accepted = typ_accepted(typ.as_deref(), None);
        let upper = typ.as_deref().map(str::to_ascii_uppercase);
        assert_eq!(accepted, matches!(upper.as_deref(), None | Some("JWT")));
        assert!(!typ_accepted(Some(crate::creation::GRANT_TYPE), None));
        assert!(typ_accepted(
            Some(crate::creation::GRANT_TYPE),
            Some(crate::creation::GRANT_TYPE)
        ));
    }

    #[test]
    fn discovery_url_ignores_a_trailing_slash() {
        assert_eq!(
            discovery_url("https://issuer.test/"),
            "https://issuer.test/.well-known/openid-configuration"
        );
    }
}
