//! Mattrax Cloud mode: the platform key that attests hosted link completions.
//!
//! Cloud mode is MATTRAX_CLOUD_PLATFORM_KEY being set. Every link completion then
//! carries an attestation from this key, so Cloud Services can tell a hosted link from
//! a self-hosted one. The key ID is the key's fingerprint, which PLATFORM_KEYS on Cloud
//! Services binds to this server's origin.

use mttx_domain::Entropy;
use mttx_services_sdk::attestation::{AttestedFields, attest};
use mttx_services_sdk::{SigningKey, types};

/// The platform key of Mattrax Cloud.
pub struct Cloud {
    key: SigningKey,
}

impl std::fmt::Debug for Cloud {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cloud")
            .field("key_id", &self.key.fingerprint())
            .finish_non_exhaustive()
    }
}

impl Cloud {
    /// Cloud mode from MATTRAX_CLOUD_PLATFORM_KEY (base64 PKCS#8), or `None` when it is unset.
    pub(crate) fn from_key(encoded: Option<&str>) -> Result<Option<Self>, String> {
        let Some(encoded) = encoded else {
            return Ok(None);
        };
        let key = SigningKey::from_pkcs8_base64(encoded).map_err(|error| {
            format!("MATTRAX_CLOUD_PLATFORM_KEY is not a valid base64 ML-DSA-65 PKCS#8 private key: {error}")
        })?;
        Ok(Some(Self { key }))
    }

    /// The platform key's ID, as PLATFORM_KEYS names it.
    pub fn key_id(&self) -> String {
        self.key.fingerprint()
    }

    /// Attest a completion over every field the server sends with it.
    pub fn attest(
        &self,
        code: &str,
        origin: &str,
        tenant_id: &str,
        public_key: &str,
        entropy: &dyn Entropy,
    ) -> Result<types::CompleteBodyAttestation, String> {
        attest(
            &self.key,
            AttestedFields {
                code,
                origin,
                tenant_id,
                public_key,
            },
            entropy,
        )
        .map_err(|error| error.to_string())
    }
}
