use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_domain::{Entropy as _, SystemEntropy};
use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

/// The JWT `typ` of a tenant creation grant.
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
