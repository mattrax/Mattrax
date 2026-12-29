//! Key material and the credentials built from it: the DPoP keys sessions are
//! bound to, the session credentials, setup secrets, the signing used for
//! creation grants, and the fake Apple CA.

use std::sync::OnceLock;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_domain::{Entropy as _, EntropyRng, SystemEntropy, Timestamp};
use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use p256::elliptic_curve::Generate as _;
use ruse::test::TestRequest;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::util::{new_ulid, now, test_rng};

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

pub const GRANT_TYPE: &str = "mattrax-tenant-grant+jwt";

/// An operator's setup secret, whose hash goes in `MATTRAX_TENANT_CREATORS`.
#[derive(Clone, Debug)]
pub struct TestSetupSecret {
    secret: String,
}

impl TestSetupSecret {
    pub fn generate() -> Self {
        let mut bytes = [0u8; 32];
        SystemEntropy.fill_bytes(&mut bytes);
        Self {
            secret: URL_SAFE_NO_PAD.encode(bytes),
        }
    }

    pub fn secret(&self) -> &str {
        &self.secret
    }

    /// The SHA-256 of the secret in hex, which the server records as the creator's subject.
    pub fn hash(&self) -> String {
        hex::encode(Sha256::digest(self.secret.as_bytes()))
    }

    /// The `MATTRAX_TENANT_CREATORS` entry for this secret.
    pub fn creators_value(&self) -> String {
        format!("secret:{}", self.hash())
    }
}

/// Signs `claims` under `header` as an ES256 JWT.
pub fn sign_es256(key: &SigningKey, header: &Value, claims: &Value) -> String {
    let input = format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(header.to_string()),
        URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    let signature: Signature = key.sign(input.as_bytes());
    format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature.to_bytes()))
}

/// A CA standing in for Apple's iPhone Device CA. Every [`TestServer`] trusts
/// it.
pub fn fake_apple_device_ca() -> &'static (apple_certs::Certificate, apple_certs::PrivateKey) {
    static CA: OnceLock<(apple_certs::Certificate, apple_certs::PrivateKey)> = OnceLock::new();
    CA.get_or_init(|| {
        let key =
            apple_certs::PrivateKey::generate_rsa_2048(&mut test_rng()).expect("fake Apple CA key");
        let now = now().unix_timestamp();
        let cert = apple_certs::Certificate::self_signed_ca(
            &mut test_rng(),
            &key,
            "Fake Apple iPhone Device CA",
            now - 60,
            now + 86_400,
        )
        .expect("fake Apple CA certificate");
        (cert, key)
    })
}

/// A session secret and the DPoP key it is bound to. Every request needs a
/// proof for its exact method and URL.
#[derive(Clone, Debug)]
pub struct Credential {
    pub secret: String,
    pub key: DpopKey,
}

impl Credential {
    /// Sign `request` as this session for `method` on `url`, with a proof issued at `now`.
    pub fn apply<'a>(
        &self,
        request: TestRequest<'a>,
        method: &str,
        url: &str,
        now: Timestamp,
    ) -> TestRequest<'a> {
        let proof = self.key.proof(method, url, Some(&self.secret), now);
        request
            .header("authorization", format!("DPoP {}", self.secret))
            .header("dpop", &proof)
    }
}
