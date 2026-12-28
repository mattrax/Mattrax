use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_domain::{EntropyRng, SystemEntropy, Timestamp};
use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use p256::elliptic_curve::Generate as _;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::new_ulid;

/// An ES256 key that signs DPoP proofs (RFC 9449).
#[derive(Clone, Debug)]
pub struct DpopKey {
    signing_key: SigningKey,
}

impl DpopKey {
    /// A fresh key, generated from the operating system's entropy.
    pub fn generate() -> Self {
        let entropy = SystemEntropy;
        Self {
            signing_key: SigningKey::generate_from_rng(&mut EntropyRng::new(&entropy)),
        }
    }

    /// The private scalar, base64url without padding: the form a client keeps a
    /// software DPoP key in. For presenting a testkit session from a client.
    pub fn private_scalar(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.signing_key.to_bytes().as_slice())
    }

    /// A key drawn from `entropy`, so a simulation can replay it.
    pub fn generate_from(entropy: &dyn mttx_domain::Entropy) -> Self {
        Self {
            signing_key: SigningKey::generate_from_rng(&mut EntropyRng::new(entropy)),
        }
    }

    /// The public key as a JWK, the `jwk` header of every proof.
    pub fn jwk(&self) -> Value {
        let point = self.signing_key.verifying_key().to_sec1_point(false);
        json!({
            "kty": "EC",
            "crv": "P-256",
            "x": URL_SAFE_NO_PAD.encode(point.x().expect("uncompressed point")),
            "y": URL_SAFE_NO_PAD.encode(point.y().expect("uncompressed point")),
        })
    }

    /// The RFC 7638 thumbprint of the public key, which a token binds to.
    pub fn thumbprint(&self) -> String {
        let jwk = self.jwk();
        let canonical = json!({
            "crv": jwk["crv"],
            "kty": jwk["kty"],
            "x": jwk["x"],
            "y": jwk["y"],
        });
        URL_SAFE_NO_PAD.encode(Sha256::digest(canonical.to_string()))
    }

    /// A DPoP proof for `method` on `url`, issued at `now`. With `access_token`, the proof
    /// carries its hash (`ath`), as a resource request needs.
    pub fn proof(
        &self,
        method: &str,
        url: &str,
        access_token: Option<&str>,
        now: Timestamp,
    ) -> String {
        self.proof_at(
            method,
            url,
            access_token,
            now.unix_timestamp(),
            &new_ulid().to_string(),
        )
    }

    /// A DPoP proof issued at `iat` (Unix seconds) with the given `jti`, so a
    /// caller that controls the clock and entropy can build the same proof twice.
    pub fn proof_at(
        &self,
        method: &str,
        url: &str,
        access_token: Option<&str>,
        iat: i64,
        jti: &str,
    ) -> String {
        let header = json!({ "typ": "dpop+jwt", "alg": "ES256", "jwk": self.jwk() });
        let mut claims = json!({
            "jti": jti,
            "htm": method,
            "htu": url,
            "iat": iat,
        });
        if let Some(access_token) = access_token {
            claims["ath"] = json!(URL_SAFE_NO_PAD.encode(Sha256::digest(access_token)));
        }
        let signing_input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let signature: Signature = self.signing_key.sign(signing_input.as_bytes());
        format!(
            "{signing_input}.{}",
            URL_SAFE_NO_PAD.encode(signature.to_bytes())
        )
    }
}
