//! Encoding and retry helpers for the Android management engine.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use mttx_domain::Entropy;

/// Encode bytes as standard base64.
pub fn b64_encode(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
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
