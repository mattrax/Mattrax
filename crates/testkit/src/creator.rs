use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_domain::{EntropyRng, SystemEntropy, TenantId};
use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use p256::elliptic_curve::Generate as _;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

use crate::now;

/// The JWT `typ` of a tenant creation grant.
pub const GRANT_TYPE: &str = "mattrax-tenant-grant+jwt";

/// An operator's creator key: a P-256 key whose public half goes in
/// `MATTRAX_TENANT_CREATORS`, and which signs key grants for `POST /tenants`.
#[derive(Clone, Debug)]
pub struct TestCreatorKey {
    signing_key: SigningKey,
}

impl TestCreatorKey {
    pub fn generate() -> Self {
        Self {
            signing_key: SigningKey::generate_from_rng(&mut EntropyRng::new(&SystemEntropy)),
        }
    }

    /// The 65-byte uncompressed public key.
    pub fn public_sec1(&self) -> Vec<u8> {
        self.signing_key
            .verifying_key()
            .to_sec1_point(false)
            .as_bytes()
            .to_vec()
    }

    /// The key ID: base64url SHA-256 of the public key.
    pub fn id(&self) -> String {
        URL_SAFE_NO_PAD.encode(Sha256::digest(self.public_sec1()))
    }

    /// The `MATTRAX_TENANT_CREATORS` entry for this key.
    pub fn creators_value(&self) -> String {
        format!("p256:{}", URL_SAFE_NO_PAD.encode(self.public_sec1()))
    }

    /// A valid key grant for `tenant` on the server at `audience`, for five minutes.
    pub fn grant(&self, audience: &str, tenant: &TenantId) -> String {
        let now = now().unix_timestamp();
        self.sign_grant(json!({
            "iss": format!("key:{}", self.id()),
            "aud": audience,
            "tenant_id": tenant.as_str(),
            "iat": now,
            "exp": now + 300,
        }))
    }

    /// Signs `claims` as a key grant, exactly as given.
    pub fn sign_grant(&self, claims: Value) -> String {
        sign_es256(
            &self.signing_key,
            &json!({ "alg": "ES256", "typ": GRANT_TYPE, "kid": self.id() }),
            &claims,
        )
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
