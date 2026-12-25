//! OpenID Connect: discovery and JWKS per issuer, bearer tokens from token
//! providers, and the `openidconnect` client used for sign-in.
//!
//! Every request goes through `Egress`. Tenant-driven requests use
//! `Policy::Safe` and the trusted server provider uses `Policy::Trusted`, so
//! a tenant naming the server's issuer can't reuse its permissive fetches.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use bytes::Bytes;
use jsonwebtoken::jwk::{AlgorithmParameters, JwkSet};
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use mttx_domain::Timestamp;
use mttx_egress::{Egress, Policy, Request};
use openidconnect::AsyncHttpClient;
use openidconnect::core::{CoreJsonWebKeySet, CoreProviderMetadata};
use serde_json::Value;
use tokio::sync::RwLock;
use url::Url;

/// How long discovery and JWKS documents are reused.
pub const DOCUMENT_TTL_SECONDS: i64 = 600;
/// The shortest gap between refetches for an unknown `kid`.
pub const REFETCH_SECONDS: i64 = 60;

/// The outcome of checking a bearer token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BearerError {
    /// The token is malformed, or its header names an unsupported algorithm.
    Malformed,
    /// No key in the issuer's JWKS verifies the token.
    NoKey,
    /// The token's signature, issuer, audience or times don't verify.
    Invalid,
    /// The issuer couldn't be reached.
    Unreachable(String),
}

/// A cached discovery document and JWKS, as the issuer served them.
#[derive(Clone, Debug)]
struct Documents {
    fetched_at: Timestamp,
    discovery: Value,
    jwks: Value,
    last_refetch: Timestamp,
}

/// The per-issuer cache, keyed by issuer and whether it was fetched with the
/// trusted policy (the server's own provider) or the safe one (tenants).
#[derive(Debug, Default)]
pub struct Issuers {
    entries: RwLock<BTreeMap<(String, bool), Documents>>,
}

fn cache_key(issuer: &str, policy: Policy) -> (String, bool) {
    (
        mttx_config_schema::normalise_issuer(issuer).to_owned(),
        policy == Policy::Trusted,
    )
}

/// An HTTP error from `Egress`, as `openidconnect` sees it.
#[derive(Debug)]
pub struct HttpError(pub String);

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for HttpError {}

/// The HTTP client `openidconnect` uses, sending every request through `Egress`
/// with `policy`.
pub struct SafeHttp {
    pub egress: Arc<dyn Egress>,
    pub policy: Policy,
}

impl<'c> AsyncHttpClient<'c> for SafeHttp {
    type Error = HttpError;
    type Future = std::pin::Pin<
        Box<dyn Future<Output = Result<http::Response<Vec<u8>>, HttpError>> + Send + 'c>,
    >;

    fn call(&'c self, request: http::Request<Vec<u8>>) -> Self::Future {
        let egress = Arc::clone(&self.egress);
        let policy = self.policy;
        Box::pin(async move { send_http(egress, policy, request).await })
    }
}

/// Sends an `http` request through `Egress`, for `openidconnect`'s async client.
pub async fn send_http(
    egress: Arc<dyn Egress>,
    policy: Policy,
    request: http::Request<Vec<u8>>,
) -> Result<http::Response<Vec<u8>>, HttpError> {
    let (parts, body) = request.into_parts();
    let url = Url::parse(&parts.uri.to_string()).map_err(|error| HttpError(error.to_string()))?;
    let mut outgoing = Request::new(parts.method, url);
    outgoing.headers = parts.headers;
    outgoing.body = Bytes::from(body);
    let response = egress
        .send(policy, outgoing)
        .await
        .map_err(|error| HttpError(error.to_string()))?;
    let mut out = http::Response::new(response.body.to_vec());
    *out.status_mut() = response.status;
    *out.headers_mut() = response.headers;
    Ok(out)
}

impl Issuers {
    /// The discovery document for `issuer`, cached for `DOCUMENT_TTL_SECONDS`.
    async fn documents(
        &self,
        egress: &dyn Egress,
        now: Timestamp,
        issuer: &str,
        policy: Policy,
    ) -> Result<Documents, BearerError> {
        let key = cache_key(issuer, policy);
        if let Some(found) = self.entries.read().await.get(&key)
            && now.unix_timestamp() - found.fetched_at.unix_timestamp() < DOCUMENT_TTL_SECONDS
        {
            return Ok(found.clone());
        }
        let discovery = fetch_json(egress, policy, &discovery_url(issuer))
            .await
            .map_err(BearerError::Unreachable)?;
        let named = discovery
            .get("issuer")
            .and_then(Value::as_str)
            .map(mttx_config_schema::normalise_issuer);
        if named != Some(mttx_config_schema::normalise_issuer(issuer)) {
            return Err(BearerError::Invalid);
        }
        let jwks_uri = discovery
            .get("jwks_uri")
            .and_then(Value::as_str)
            .ok_or(BearerError::Invalid)?
            .to_owned();
        let jwks = fetch_json(egress, policy, &jwks_uri)
            .await
            .map_err(BearerError::Unreachable)?;
        let documents = Documents {
            fetched_at: now,
            discovery,
            jwks,
            last_refetch: now,
        };
        self.entries.write().await.insert(key, documents.clone());
        Ok(documents)
    }

    /// Refetches the JWKS for an unknown `kid`, at most once a minute.
    async fn refresh_jwks(
        &self,
        egress: &dyn Egress,
        now: Timestamp,
        issuer: &str,
        policy: Policy,
    ) -> Result<Option<Value>, BearerError> {
        let key = cache_key(issuer, policy);
        let jwks_uri = {
            let entries = self.entries.read().await;
            let Some(found) = entries.get(&key) else {
                return Ok(None);
            };
            if now.unix_timestamp() - found.last_refetch.unix_timestamp() < REFETCH_SECONDS {
                return Ok(None);
            }
            found
                .discovery
                .get("jwks_uri")
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let Some(jwks_uri) = jwks_uri else {
            return Ok(None);
        };
        let jwks = fetch_json(egress, policy, &jwks_uri)
            .await
            .map_err(BearerError::Unreachable)?;
        let mut entries = self.entries.write().await;
        if let Some(found) = entries.get_mut(&key) {
            found.jwks = jwks.clone();
            found.last_refetch = now;
            found.fetched_at = now;
        }
        Ok(Some(jwks))
    }
}

fn discovery_url(issuer: &str) -> String {
    format!(
        "{}/.well-known/openid-configuration",
        mttx_config_schema::normalise_issuer(issuer)
    )
}

async fn fetch_json(egress: &dyn Egress, policy: Policy, url: &str) -> Result<Value, String> {
    let url = Url::parse(url).map_err(|error| error.to_string())?;
    let response = egress
        .send(policy, Request::new(http::Method::GET, url))
        .await
        .map_err(|error| error.to_string())?;
    if !response.status.is_success() {
        return Err(format!("the issuer answered {}", response.status));
    }
    serde_json::from_slice(&response.body).map_err(|error| error.to_string())
}

/// Verifies a bearer token against an issuer's keys, for `audience`.
///
/// Accepts RS256, ES256 and ES384. The key is chosen by `kid`, and its type
/// must match the token's algorithm family, so an RSA key can't verify an EC
/// token or the reverse.
pub async fn verify_bearer(
    issuers: &Issuers,
    egress: &dyn Egress,
    now: Timestamp,
    policy: Policy,
    issuer: &str,
    audience: &str,
    token: &str,
) -> Result<Value, BearerError> {
    verify_typed(
        issuers,
        egress,
        now,
        policy,
        (issuer, audience),
        token,
        bearer_type_allowed,
    )
    .await
}

/// Verifies a token like `verify_bearer`, accepting only the `typ` headers `allowed` admits.
pub async fn verify_typed(
    issuers: &Issuers,
    egress: &dyn Egress,
    now: Timestamp,
    policy: Policy,
    (issuer, audience): (&str, &str),
    token: &str,
    allowed: fn(Option<&str>) -> bool,
) -> Result<Value, BearerError> {
    let header = jsonwebtoken::decode_header(token).map_err(|_| BearerError::Malformed)?;
    if !matches!(
        header.alg,
        Algorithm::RS256 | Algorithm::ES256 | Algorithm::ES384
    ) {
        return Err(BearerError::Malformed);
    }
    if !allowed(header.typ.as_deref()) {
        return Err(BearerError::Invalid);
    }
    let jwk = issuer_key(
        issuers,
        egress,
        now,
        policy,
        issuer,
        header.kid.as_deref(),
        header.alg,
    )
    .await?;
    let decoding = DecodingKey::from_jwk(&jwk).map_err(|_| BearerError::NoKey)?;

    let mut validation = Validation::new(header.alg);
    validation.set_issuer(&[mttx_config_schema::normalise_issuer(issuer)]);
    validation.set_audience(&[audience]);
    validation.set_required_spec_claims(&["exp", "iss", "aud"]);
    validation.leeway = 0;
    validation.validate_exp = false;
    let claims = jsonwebtoken::decode::<Value>(token, &decoding, &validation)
        .map(|data| data.claims)
        .map_err(|_| BearerError::Invalid)?;
    let expires = claims
        .get("exp")
        .and_then(Value::as_f64)
        .ok_or(BearerError::Invalid)?;
    if expires < now.unix_timestamp() as f64 {
        return Err(BearerError::Invalid);
    }
    Ok(claims)
}

/// Whether a bearer or ID token's `typ` header is one this server accepts:
/// absent or `JWT`, so a creation grant is never taken for an ID token.
pub fn bearer_type_allowed(typ: Option<&str>) -> bool {
    typ.is_none_or(|typ| typ.eq_ignore_ascii_case("JWT"))
}

/// Whether a token's `typ` header makes it one Cloud Services sends in `authorize`.
pub fn authorize_type_allowed(typ: Option<&str>) -> bool {
    typ == Some(mttx_services_sdk::AUTHORIZE_TOKEN_TYPE)
}

/// The issuer's key that `kid` names, of `alg`'s type. An unknown `kid`
/// refetches the JWKS, at most once a minute.
pub async fn issuer_key(
    issuers: &Issuers,
    egress: &dyn Egress,
    now: Timestamp,
    policy: Policy,
    issuer: &str,
    kid: Option<&str>,
    alg: Algorithm,
) -> Result<jsonwebtoken::jwk::Jwk, BearerError> {
    let documents = issuers.documents(egress, now, issuer, policy).await?;
    let mut key = find_key(&documents.jwks, kid, alg);
    if key.is_none()
        && let Some(refreshed) = issuers.refresh_jwks(egress, now, issuer, policy).await?
    {
        key = find_key(&refreshed, kid, alg);
    }
    key.ok_or(BearerError::NoKey)
}

/// The key a token names, if the JWKS has one of the algorithm's type.
fn find_key(jwks: &Value, kid: Option<&str>, alg: Algorithm) -> Option<jsonwebtoken::jwk::Jwk> {
    let set: JwkSet = serde_json::from_value(jwks.clone()).ok()?;
    set.keys.into_iter().find(|jwk| {
        let kid_matches = match kid {
            Some(kid) => jwk.common.key_id.as_deref() == Some(kid),
            None => set_len_is_one(jwks),
        };
        kid_matches && family_matches(&jwk.algorithm, alg)
    })
}

fn set_len_is_one(jwks: &Value) -> bool {
    jwks.get("keys")
        .and_then(Value::as_array)
        .is_some_and(|keys| keys.len() == 1)
}

fn family_matches(parameters: &AlgorithmParameters, alg: Algorithm) -> bool {
    match (parameters, alg) {
        (AlgorithmParameters::RSA(_), Algorithm::RS256) => true,
        (AlgorithmParameters::EllipticCurve(curve), Algorithm::ES256) => {
            matches!(curve.curve, jsonwebtoken::jwk::EllipticCurve::P256)
        }
        (AlgorithmParameters::EllipticCurve(curve), Algorithm::ES384) => {
            matches!(curve.curve, jsonwebtoken::jwk::EllipticCurve::P384)
        }
        _ => false,
    }
}

/// An issuer's discovery document and keys for sign-in, from the same
/// per-issuer cache bearer tokens use.
pub async fn provider_metadata(
    issuers: &Issuers,
    egress: &dyn Egress,
    now: Timestamp,
    policy: Policy,
    issuer: &str,
) -> Result<CoreProviderMetadata, BearerError> {
    let documents = issuers.documents(egress, now, issuer, policy).await?;
    metadata_from(&documents.discovery, &documents.jwks)
}

/// The issuer's metadata with a refetched JWKS, for an ID token no cached key
/// verifies. `None` when the keys were fetched less than a minute ago.
pub async fn rotated_metadata(
    issuers: &Issuers,
    egress: &dyn Egress,
    now: Timestamp,
    policy: Policy,
    issuer: &str,
) -> Result<Option<CoreProviderMetadata>, BearerError> {
    let Some(jwks) = issuers.refresh_jwks(egress, now, issuer, policy).await? else {
        return Ok(None);
    };
    let discovery = issuers
        .entries
        .read()
        .await
        .get(&cache_key(issuer, policy))
        .map(|found| found.discovery.clone())
        .ok_or(BearerError::Invalid)?;
    metadata_from(&discovery, &jwks).map(Some)
}

fn metadata_from(discovery: &Value, jwks: &Value) -> Result<CoreProviderMetadata, BearerError> {
    let metadata: CoreProviderMetadata =
        serde_json::from_value(discovery.clone()).map_err(|_| BearerError::Invalid)?;
    let jwks: CoreJsonWebKeySet =
        serde_json::from_value(jwks.clone()).map_err(|_| BearerError::Invalid)?;
    Ok(metadata.set_jwks(jwks))
}

/// The token endpoint of a provider, which sign-in and refresh need set on the client.
pub fn token_endpoint(metadata: &CoreProviderMetadata) -> Result<openidconnect::TokenUrl, String> {
    metadata
        .token_endpoint()
        .cloned()
        .ok_or_else(|| "the identity provider has no token endpoint".to_owned())
}

/// The client authentication methods the provider supports.
pub fn auth_methods(metadata: &CoreProviderMetadata) -> Vec<String> {
    metadata
        .token_endpoint_auth_methods_supported()
        .map(|methods| {
            methods
                .iter()
                .map(|method| method.as_ref().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// Client authentication follows discovery: `client_secret_basic`, else
/// `client_secret_post`. A public client (no secret) sends its client ID in
/// the body.
pub fn auth_type(methods: &[String], has_secret: bool) -> openidconnect::AuthType {
    if !has_secret
        || (methods.iter().any(|method| method == "client_secret_post")
            && !methods.iter().any(|method| method == "client_secret_basic"))
    {
        openidconnect::AuthType::RequestBody
    } else {
        openidconnect::AuthType::BasicAuth
    }
}

/// The issuer a bearer token names, read without verifying it. Only used to
/// choose which token provider verifies it.
pub fn unverified_issuer(token: &str) -> Option<String> {
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .ok()?;
    let claims: Value = serde_json::from_slice(&bytes).ok()?;
    claims.get("iss")?.as_str().map(str::to_owned)
}

/// How long a sign-in request may take end to end.
pub const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(30);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn the_key_family_must_match_the_token_algorithm() {
        let jwks = serde_json::json!({"keys": [
            {"kty": "RSA", "kid": "rsa", "n": "AQAB", "e": "AQAB"},
            {"kty": "EC", "kid": "p256", "crv": "P-256", "x": "AQAB", "y": "AQAB"}
        ]});
        assert!(find_key(&jwks, Some("rsa"), Algorithm::RS256).is_some());
        assert!(find_key(&jwks, Some("rsa"), Algorithm::ES256).is_none());
        assert!(find_key(&jwks, Some("p256"), Algorithm::ES256).is_some());
        assert!(find_key(&jwks, Some("p256"), Algorithm::ES384).is_none());
        assert!(find_key(&jwks, Some("missing"), Algorithm::RS256).is_none());
    }

    #[tear_pbt::test]
    fn only_an_absent_or_jwt_type_is_accepted_as_a_bearer_token(typ: Option<String>) {
        let accepted = bearer_type_allowed(typ.as_deref());
        let upper = typ.as_deref().map(str::to_ascii_uppercase);
        assert_eq!(accepted, matches!(upper.as_deref(), None | Some("JWT")));
        assert!(!bearer_type_allowed(Some(crate::creation::GRANT_TYPE)));
        assert!(!bearer_type_allowed(Some(
            mttx_services_sdk::AUTHORIZE_TOKEN_TYPE
        )));
        assert!(bearer_type_allowed(Some("jwt")));
    }

    #[tear_pbt::test]
    fn no_token_is_both_a_bearer_and_an_authorize_token(typ: Option<String>) {
        assert!(!(bearer_type_allowed(typ.as_deref()) && authorize_type_allowed(typ.as_deref())));
        assert_eq!(
            authorize_type_allowed(typ.as_deref()),
            typ.as_deref() == Some(mttx_services_sdk::AUTHORIZE_TOKEN_TYPE)
        );
    }

    #[test]
    fn discovery_url_ignores_a_trailing_slash() {
        assert_eq!(
            discovery_url("https://issuer.test/"),
            "https://issuer.test/.well-known/openid-configuration"
        );
    }
}
