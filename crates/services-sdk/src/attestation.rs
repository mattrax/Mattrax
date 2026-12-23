//! The platform attestation Cloud Services checks on hosted link completions.
//!
//! Cloud Services knows each platform origin's ML-DSA-65 public key, and verifies
//! apps/landing/src/services/attestation.ts over the same message built here.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_domain::Entropy;

use crate::generated::types;
use crate::signing::{SigningError, SigningKey};

/// Separates attestations from every other use of the platform key.
pub const ATTESTATION_DOMAIN: &str = "MATTRAX-PLATFORM-ATTEST-V1";

/// The fields a platform attestation covers, exactly as sent in the complete body.
#[derive(Clone, Copy, Debug)]
pub struct AttestedFields<'a> {
    pub code: &'a str,
    pub origin: &'a str,
    pub tenant_id: &'a str,
    /// Standard base64 of the link's raw public key, as sent in the body.
    pub public_key: &'a str,
}

/// The message the platform key signs: the domain and fields, one per line.
pub fn attestation_message(fields: AttestedFields<'_>) -> String {
    [
        ATTESTATION_DOMAIN,
        fields.code,
        fields.origin,
        fields.tenant_id,
        fields.public_key,
    ]
    .join("\n")
}

/// Sign the fields with the platform key. The key ID is the key's fingerprint, which
/// the platform's PLATFORM_KEYS binds to its origin.
pub fn attest(
    platform: &SigningKey,
    fields: AttestedFields<'_>,
    entropy: &dyn Entropy,
) -> Result<types::CompleteBodyAttestation, SigningError> {
    let signature = platform.sign(attestation_message(fields).as_bytes(), entropy)?;
    Ok(types::CompleteBodyAttestation {
        key_id: platform.fingerprint(),
        signature: URL_SAFE_NO_PAD.encode(signature),
    })
}
