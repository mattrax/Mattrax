use sha2::{Digest, Sha256};

/// Compare two byte strings without data-dependent early exits.
pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

pub fn hash_token(token: &str) -> String {
    sha256_hex(token.as_bytes())
}

/// Hash a verification code bound to its link and email.
pub fn hash_code(link_id: &str, email: &str, code: &str) -> String {
    sha256_hex(format!("{link_id}\n{email}\n{code}").as_bytes())
}
