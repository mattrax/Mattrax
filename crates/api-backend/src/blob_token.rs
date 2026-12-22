//! Signed URLs for blob transfers and multipart uploads.

use mttx_domain::{Sha256, TenantId, Timestamp};
use serde::{Deserialize, Serialize};

use crate::crypto::SecretCrypto;

const BLOB_KEY_INFO: &[u8] = b"mattrax blob url v1";

/// The operation a blob token authorises.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlobOp {
    Put,
    Get,
}

/// The payload of a signed blob URL token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlobPayload {
    #[serde(rename = "typ")]
    pub kind: String,
    pub op: BlobOp,
    pub tenant: TenantId,
    pub sha256: Sha256,
    pub size: u64,
    pub exp: i64,
}

/// The payload of a multipart upload token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UploadPayload {
    #[serde(rename = "typ")]
    pub kind: String,
    pub tenant: TenantId,
    pub sha256: Sha256,
    pub size: u64,
    pub upload_id: String,
    pub key: String,
    pub part_size: u64,
    pub exp: i64,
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

pub fn sign_blob(crypto: &SecretCrypto, payload: &BlobPayload) -> Result<String, String> {
    crypto
        .sign_envelope(BLOB_KEY_INFO, payload)
        .map_err(|error| error.to_string())
}

/// Verify and decode a blob URL token.
pub fn verify_blob(
    crypto: &SecretCrypto,
    token: &str,
    now: Timestamp,
) -> Result<BlobPayload, TokenError> {
    let payload: BlobPayload = crypto
        .verify_envelope(BLOB_KEY_INFO, token)
        .ok_or(TokenError::Invalid)?;
    if payload.kind != "blob" {
        return Err(TokenError::Invalid);
    }
    if now.unix_timestamp() > payload.exp {
        return Err(TokenError::Expired);
    }
    Ok(payload)
}

pub fn sign_upload(crypto: &SecretCrypto, payload: &UploadPayload) -> Result<String, String> {
    crypto
        .sign_envelope(BLOB_KEY_INFO, payload)
        .map_err(|error| error.to_string())
}

/// Verify and decode a multipart upload token.
pub fn verify_upload(
    crypto: &SecretCrypto,
    token: &str,
    now: Timestamp,
) -> Result<UploadPayload, TokenError> {
    let payload: UploadPayload = crypto
        .verify_envelope(BLOB_KEY_INFO, token)
        .ok_or(TokenError::Invalid)?;
    if payload.kind != "upload" {
        return Err(TokenError::Invalid);
    }
    if now.unix_timestamp() > payload.exp {
        return Err(TokenError::Expired);
    }
    Ok(payload)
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

    fn blob(exp: i64) -> BlobPayload {
        BlobPayload {
            kind: "blob".to_owned(),
            op: BlobOp::Get,
            tenant: TenantId::parse("tnt_01HZ000000000000000000000A").unwrap(),
            sha256: Sha256::from_bytes(b"file"),
            size: 4,
            exp,
        }
    }

    fn upload(exp: i64) -> UploadPayload {
        UploadPayload {
            kind: "upload".to_owned(),
            tenant: TenantId::parse("tnt_01HZ000000000000000000000A").unwrap(),
            sha256: Sha256::from_bytes(b"file"),
            size: 4,
            upload_id: "upload-1".to_owned(),
            key: "tenants/x/files/y".to_owned(),
            part_size: 4,
            exp,
        }
    }

    fn in_a_minute() -> i64 {
        now().unix_timestamp() + 60
    }

    #[test]
    fn signed_tokens_verify_with_the_same_key() {
        let payload = blob(in_a_minute());
        let token = sign_blob(&crypto(), &payload).unwrap();
        assert_eq!(verify_blob(&crypto(), &token, now()), Ok(payload));
        assert_eq!(
            verify_blob(
                &SecretCrypto::new([2; 32], Arc::new(mttx_domain::SystemEntropy)),
                &token,
                now()
            ),
            Err(TokenError::Invalid)
        );
    }

    #[test]
    fn changing_any_part_of_a_token_invalidates_it() {
        let token = sign_blob(&crypto(), &blob(in_a_minute())).unwrap();
        let (payload, mac) = token.split_once('.').unwrap();

        let mut changed: BlobPayload =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap();
        changed.op = BlobOp::Put;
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
                verify_blob(&crypto(), &token, now()),
                Err(TokenError::Invalid),
                "{token}"
            );
        }
    }

    #[test]
    fn expired_tokens_are_rejected_as_expired() {
        let past = now().unix_timestamp() - 1;
        assert_eq!(
            verify_blob(
                &crypto(),
                &sign_blob(&crypto(), &blob(past)).unwrap(),
                now()
            ),
            Err(TokenError::Expired)
        );
        assert_eq!(
            verify_upload(
                &crypto(),
                &sign_upload(&crypto(), &upload(past)).unwrap(),
                now()
            ),
            Err(TokenError::Expired)
        );
    }

    #[test]
    fn blob_and_upload_tokens_are_not_interchangeable() {
        let upload_token = sign_upload(&crypto(), &upload(in_a_minute())).unwrap();
        let blob_token = sign_blob(&crypto(), &blob(in_a_minute())).unwrap();
        assert_eq!(
            verify_blob(&crypto(), &upload_token, now()),
            Err(TokenError::Invalid)
        );
        assert_eq!(
            verify_upload(&crypto(), &blob_token, now()),
            Err(TokenError::Invalid)
        );

        // The type tag is checked, not just the shape.
        let mismatched = BlobPayload {
            kind: "upload".to_owned(),
            ..blob(in_a_minute())
        };
        assert_eq!(
            verify_blob(
                &crypto(),
                &sign_blob(&crypto(), &mismatched).unwrap(),
                now()
            ),
            Err(TokenError::Invalid)
        );
    }
}
