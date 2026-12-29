//! Bearer secrets and login codes: how they are generated, stored and compared.

use mttx_domain::Entropy;
use sha2::{Digest, Sha256};

use crate::crypto::random_bytes;

pub fn generate_secret(entropy: &dyn Entropy) -> String {
    base32_encode(&random_bytes::<32>(entropy))
}

pub fn hash_secret(secret: &str) -> [u8; 32] {
    Sha256::digest(secret.as_bytes()).into()
}

/// Generate a six-digit login code.
pub fn generate_login_code(entropy: &dyn Entropy) -> String {
    let value = u32::from_le_bytes(random_bytes::<4>(entropy)) % 1_000_000;
    format!("{value:06}")
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for index in 0..a.len().max(b.len()) {
        let left = a.get(index).copied().unwrap_or(0);
        let right = b.get(index).copied().unwrap_or(0);
        diff |= usize::from(left ^ right);
    }
    diff == 0
}

fn base32_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut out = String::with_capacity(bytes.len().div_ceil(5) * 8);
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    for byte in bytes {
        buffer = (buffer << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// Whether an identity's credential has expired by `now`: it stops at its `exp` instant.
pub fn is_expired(identity: &mttx_authz::Identity, now: mttx_domain::Timestamp) -> bool {
    identity
        .expires_at
        .is_some_and(|expires_at| now >= expires_at)
}

#[cfg(test)]
mod tests {
    use super::constant_time_eq;

    #[test]
    fn constant_time_eq_needs_equal_length_and_bytes() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(constant_time_eq(b"", b""));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
        assert!(!constant_time_eq(b"", b"a"));
    }
}
