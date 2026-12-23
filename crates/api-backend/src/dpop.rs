//! DPoP proofs (RFC 9449). A proof is an ES256 JWT signed by the key a token
//! is bound to. It names the request's method and URL, and the token's hash.
//!
//! Stateless: the proof's `iat` must be within `DPOP_MAX_AGE_SECONDS` of now,
//! and there is no nonce or `jti` cache.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jsonwebtoken::{Algorithm, DecodingKey, Validation};
use mttx_domain::Timestamp;
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

/// How far a proof's `iat` may be from the server's clock.
pub const DPOP_MAX_AGE_SECONDS: i64 = 60;

#[derive(Debug, Deserialize)]
struct ProofClaims {
    htm: String,
    htu: String,
    iat: i64,
    #[serde(default)]
    ath: Option<String>,
}

/// A verified proof: the thumbprint of the key that signed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proof {
    /// RFC 7638 thumbprint of the proof's public key, base64url.
    pub jkt: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProofError {
    /// Not an ES256 `dpop+jwt` with an EC P-256 key in its header.
    Malformed,
    /// The signature doesn't verify with the key in the header.
    BadSignature,
    /// `htm` isn't the request method.
    WrongMethod,
    /// `htu` isn't the request URL.
    WrongUri,
    /// `iat` is more than a minute from now.
    Stale,
    /// `ath` isn't the hash of the access token presented with it.
    WrongAccessToken,
}

impl std::fmt::Display for ProofError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Malformed => "the DPoP proof is malformed",
            Self::BadSignature => "the DPoP proof's signature is invalid",
            Self::WrongMethod => "the DPoP proof is for a different method",
            Self::WrongUri => "the DPoP proof is for a different URL",
            Self::Stale => "the DPoP proof is too old or from the future",
            Self::WrongAccessToken => "the DPoP proof is for a different access token",
        })
    }
}

/// Verifies `proof` for a request with `method` to `url`, presenting
/// `access_token` when there is one.
pub fn verify(
    proof: &str,
    method: &str,
    url: &str,
    access_token: Option<&str>,
    now: Timestamp,
) -> Result<Proof, ProofError> {
    let header = jsonwebtoken::decode_header(proof).map_err(|_| ProofError::Malformed)?;
    if header.alg != Algorithm::ES256 || header.typ.as_deref() != Some("dpop+jwt") {
        return Err(ProofError::Malformed);
    }
    let jwk = header.jwk.ok_or(ProofError::Malformed)?;
    let jwk_value = serde_json::to_value(&jwk).map_err(|_| ProofError::Malformed)?;
    let thumbprint = thumbprint(&jwk_value).ok_or(ProofError::Malformed)?;
    let key = DecodingKey::from_jwk(&jwk).map_err(|_| ProofError::Malformed)?;

    let mut validation = Validation::new(Algorithm::ES256);
    validation.validate_exp = false;
    validation.validate_nbf = false;
    validation.validate_aud = false;
    validation.required_spec_claims.clear();
    let claims = jsonwebtoken::decode::<ProofClaims>(proof, &key, &validation)
        .map_err(|_| ProofError::BadSignature)?
        .claims;

    if !claims.htm.eq_ignore_ascii_case(method) {
        return Err(ProofError::WrongMethod);
    }
    if normalize_uri(&claims.htu).as_deref() != normalize_uri(url).as_deref()
        || normalize_uri(url).is_none()
    {
        return Err(ProofError::WrongUri);
    }
    if (now.unix_timestamp() - claims.iat).abs() > DPOP_MAX_AGE_SECONDS {
        return Err(ProofError::Stale);
    }
    if let Some(token) = access_token {
        let expected = URL_SAFE_NO_PAD.encode(Sha256::digest(token.as_bytes()));
        if claims.ath.as_deref() != Some(expected.as_str()) {
            return Err(ProofError::WrongAccessToken);
        }
    }
    Ok(Proof { jkt: thumbprint })
}

/// The URL without its query and fragment, with scheme and host lowercased
/// and default ports dropped.
pub fn normalize_uri(value: &str) -> Option<String> {
    let mut url = url::Url::parse(value).ok()?;
    url.set_query(None);
    url.set_fragment(None);
    Some(url.to_string())
}

/// RFC 7638 thumbprint of an EC P-256 public JWK.
pub fn thumbprint(jwk: &serde_json::Value) -> Option<String> {
    if jwk.get("kty")?.as_str()? != "EC" || jwk.get("crv")?.as_str()? != "P-256" {
        return None;
    }
    let required = serde_json::json!({
        "crv": jwk.get("crv")?,
        "kty": "EC",
        "x": jwk.get("x")?,
        "y": jwk.get("y")?,
    });
    let canonical = serde_json::to_string(&required).ok()?;
    Some(URL_SAFE_NO_PAD.encode(Sha256::digest(canonical.as_bytes())))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn thumbprint_of_an_rfc_7638_style_key_is_stable() {
        let jwk = serde_json::json!({
            "kty": "EC", "crv": "P-256", "x": "abc", "y": "def", "d": "secret-must-not-matter"
        });
        let first = thumbprint(&jwk).unwrap();
        let without_private =
            serde_json::json!({ "kty": "EC", "crv": "P-256", "x": "abc", "y": "def" });
        assert_eq!(thumbprint(&without_private).unwrap(), first);
        assert_eq!(
            thumbprint(&serde_json::json!({"kty": "RSA", "n": "x", "e": "y"})),
            None
        );
    }

    #[test]
    fn uris_compare_without_their_query_or_fragment() {
        assert_eq!(
            normalize_uri("https://Mdm.Example.com:443/oauth/token?x=1#f"),
            normalize_uri("https://mdm.example.com/oauth/token")
        );
        assert_ne!(
            normalize_uri("https://mdm.example.com/oauth/token"),
            normalize_uri("https://mdm.example.com/api/v1/tenants")
        );
    }
}
