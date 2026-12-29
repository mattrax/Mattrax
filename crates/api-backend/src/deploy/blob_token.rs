//! Signed URLs for blob transfers and multipart uploads.

use mttx_domain::{Sha256, TenantId, Timestamp};
use serde::{Deserialize, Serialize};

use crate::crypto::SecretCrypto;

const BLOB_KEY_INFO: &[u8] = b"mattrax blob url v1";

/// A signed token that authorises one blob transfer or multipart upload until `exp`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "typ", rename_all = "lowercase")]
pub enum Token {
    /// Store the file `sha256` of `size` bytes.
    Put {
        tenant: TenantId,
        sha256: Sha256,
        size: u64,
        exp: i64,
    },
    /// Read the stored file `sha256`.
    Get {
        tenant: TenantId,
        sha256: Sha256,
        exp: i64,
    },
    /// Store part `part_number` of `part_size` bytes of the multipart upload
    /// `upload_id` of the file `sha256` of `size` bytes.
    Part {
        tenant: TenantId,
        sha256: Sha256,
        size: u64,
        upload_id: String,
        part_number: u32,
        part_size: u64,
        exp: i64,
    },
}

impl Token {
    pub fn tenant(&self) -> &TenantId {
        match self {
            Self::Put { tenant, .. } | Self::Get { tenant, .. } | Self::Part { tenant, .. } => {
                tenant
            }
        }
    }

    fn exp(&self) -> i64 {
        match self {
            Self::Put { exp, .. } | Self::Get { exp, .. } | Self::Part { exp, .. } => *exp,
        }
    }
}

/// Why a signed token was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenError {
    Invalid,
    Expired,
}

impl TokenError {
    pub fn detail(self) -> &'static str {
        match self {
            Self::Invalid => "the token is not valid",
            Self::Expired => "the token has expired",
        }
    }
}

pub fn sign(crypto: &SecretCrypto, token: &Token) -> Result<String, String> {
    crypto
        .sign_envelope(BLOB_KEY_INFO, token)
        .map_err(|error| error.to_string())
}

/// Verify and decode a blob or upload token.
pub fn verify(crypto: &SecretCrypto, token: &str, now: Timestamp) -> Result<Token, TokenError> {
    let token: Token = crypto
        .verify_envelope(BLOB_KEY_INFO, token)
        .ok_or(TokenError::Invalid)?;
    if now.unix_timestamp() > token.exp() {
        return Err(TokenError::Expired);
    }
    Ok(token)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    use super::*;
    use std::sync::Arc;

    fn now() -> Timestamp {
        Timestamp::from_unix_timestamp(1_800_000_000).unwrap()
    }

    fn crypto() -> SecretCrypto {
        SecretCrypto::new([1; 32], Arc::new(mttx_domain::SystemEntropy))
    }

    fn tenant() -> TenantId {
        TenantId::parse("tnt_01HZ000000000000000000000A").unwrap()
    }

    fn get(exp: i64) -> Token {
        Token::Get {
            tenant: tenant(),
            sha256: Sha256::from_bytes(b"file"),
            exp,
        }
    }

    fn part(exp: i64) -> Token {
        Token::Part {
            tenant: tenant(),
            sha256: Sha256::from_bytes(b"file"),
            size: 8,
            upload_id: "upload-1".to_owned(),
            part_number: 2,
            part_size: 4,
            exp,
        }
    }

    fn in_a_minute() -> i64 {
        now().unix_timestamp() + 60
    }

    #[test]
    fn signed_tokens_verify_with_the_same_key() {
        for token in [get(in_a_minute()), part(in_a_minute())] {
            let signed = sign(&crypto(), &token).unwrap();
            assert_eq!(verify(&crypto(), &signed, now()), Ok(token));
            assert_eq!(
                verify(
                    &SecretCrypto::new([2; 32], Arc::new(mttx_domain::SystemEntropy)),
                    &signed,
                    now()
                ),
                Err(TokenError::Invalid)
            );
        }
    }

    #[test]
    fn changing_any_part_of_a_token_invalidates_it() {
        let token = sign(&crypto(), &get(in_a_minute())).unwrap();
        let (payload, mac) = token.split_once('.').unwrap();

        let mut changed: serde_json::Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap();
        changed["typ"] = "put".into();
        let forged = format!(
            "{}.{mac}",
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&changed).unwrap())
        );
        let mut mac_bytes = URL_SAFE_NO_PAD.decode(mac).unwrap();
        mac_bytes[0] ^= 1;
        let bad_mac = format!("{payload}.{}", URL_SAFE_NO_PAD.encode(mac_bytes));

        for token in [
            forged,
            bad_mac,
            payload.to_owned(),
            format!("{payload}."),
            format!("{token}.extra"),
            String::new(),
            "!.!".to_owned(),
        ] {
            assert_eq!(
                verify(&crypto(), &token, now()),
                Err(TokenError::Invalid),
                "{token}"
            );
        }
    }

    #[test]
    fn expired_tokens_are_rejected_as_expired() {
        let past = now().unix_timestamp() - 1;
        for token in [get(past), part(past)] {
            assert_eq!(
                verify(&crypto(), &sign(&crypto(), &token).unwrap(), now()),
                Err(TokenError::Expired)
            );
        }
    }
}

/// How long a multipart upload's part URLs stay valid, and how long an unfinished
/// upload is kept before the purge discards it.
pub(crate) const UPLOAD_LIFETIME_DAYS: i64 = 1;
