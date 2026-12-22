//! Encoding, PKCE and retry helpers for the Android management engine.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use mttx_domain::Entropy;
use sha2::{Digest, Sha256};

/// Encode bytes as unpadded base64url.
pub fn b64url_encode(bytes: &[u8]) -> String {
    android_dm_protocol::b64url::encode(bytes)
}

/// Encode bytes as standard base64.
pub fn b64_encode(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

/// Random bytes encoded as unpadded base64url.
pub fn random_token(entropy: &dyn Entropy, bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    entropy.fill_bytes(&mut buffer);
    b64url_encode(&buffer)
}

/// Generate a PKCE verifier and S256 challenge.
pub fn pkce_pair(entropy: &dyn Entropy) -> (String, String) {
    let verifier = random_token(entropy, 32);
    let digest = Sha256::digest(verifier.as_bytes());
    (verifier, b64url_encode(&digest))
}

/// Jittered exponential backoff for transport retries.
pub fn retry_backoff_seconds(entropy: &dyn Entropy, attempt: u32) -> i64 {
    let exponent = attempt.min(6);
    let base = 60i64.saturating_mul(1i64 << exponent).min(3600);
    let jitter_bound = (base / 2).max(1);
    let mut draw = [0u8; 8];
    entropy.fill_bytes(&mut draw);
    let jitter = (u64::from_le_bytes(draw) % (jitter_bound as u64 + 1)) as i64;
    base + jitter
}
