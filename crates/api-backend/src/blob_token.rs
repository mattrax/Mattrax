//! Signed URLs for blob transfers and multipart uploads.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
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

fn sign_json<T: Serialize>(crypto: &SecretCrypto, value: &T) -> Result<String, String> {
    let payload = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    let mac = crypto.hmac(BLOB_KEY_INFO, &payload);
    Ok(format!(
        "{}.{}",
        URL_SAFE_NO_PAD.encode(&payload),
        URL_SAFE_NO_PAD.encode(mac)
    ))
}

fn verify_json<T: for<'de> Deserialize<'de>>(
    crypto: &SecretCrypto,
    token: &str,
) -> Result<T, TokenError> {
    let (payload_b64, mac_b64) = token.split_once('.').ok_or(TokenError::Invalid)?;
    let payload = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .map_err(|_| TokenError::Invalid)?;
    let mac = URL_SAFE_NO_PAD
        .decode(mac_b64)
        .map_err(|_| TokenError::Invalid)?;
    if !crypto.hmac_verify(BLOB_KEY_INFO, &payload, &mac) {
        return Err(TokenError::Invalid);
    }
    serde_json::from_slice(&payload).map_err(|_| TokenError::Invalid)
}

/// Sign a blob URL token.
pub fn sign_blob(crypto: &SecretCrypto, payload: &BlobPayload) -> Result<String, String> {
    sign_json(crypto, payload)
}

/// Verify and decode a blob URL token.
pub fn verify_blob(
    crypto: &SecretCrypto,
    token: &str,
    now: Timestamp,
) -> Result<BlobPayload, TokenError> {
    let payload: BlobPayload = verify_json(crypto, token)?;
    if payload.kind != "blob" {
        return Err(TokenError::Invalid);
    }
    if now.unix_timestamp() > payload.exp {
        return Err(TokenError::Expired);
    }
    Ok(payload)
}

/// Sign a multipart upload token.
pub fn sign_upload(crypto: &SecretCrypto, payload: &UploadPayload) -> Result<String, String> {
    sign_json(crypto, payload)
}

/// Verify and decode a multipart upload token.
pub fn verify_upload(
    crypto: &SecretCrypto,
    token: &str,
    now: Timestamp,
) -> Result<UploadPayload, TokenError> {
    let payload: UploadPayload = verify_json(crypto, token)?;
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

    use super::*;

    fn crypto() -> SecretCrypto {
        SecretCrypto::new([1; 32])
    }

    fn blob(exp: i64) -> BlobPayload {
        BlobPayload {
            kind: "blob".to_owned(),
            op: BlobOp::Get,
            tenant: TenantId::generate(),
            sha256: Sha256::from_bytes(b"file"),
            size: 4,
            exp,
        }
    }

    fn upload(exp: i64) -> UploadPayload {
        UploadPayload {
            kind: "upload".to_owned(),
            tenant: TenantId::generate(),
            sha256: Sha256::from_bytes(b"file"),
            size: 4,
            upload_id: "upload-1".to_owned(),
            key: "tenants/x/files/y".to_owned(),
            part_size: 4,
            exp,
        }
    }

    fn in_a_minute() -> i64 {
        Timestamp::now().unix_timestamp() + 60
    }

    #[test]
    fn signed_tokens_verify_with_the_same_key() {
        let payload = blob(in_a_minute());
        let token = sign_blob(&crypto(), &payload).unwrap();
        assert_eq!(
            verify_blob(&crypto(), &token, Timestamp::now()),
            Ok(payload)
        );
        assert_eq!(
            verify_blob(&SecretCrypto::new([2; 32]), &token, Timestamp::now()),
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
                verify_blob(&crypto(), &token, Timestamp::now()),
                Err(TokenError::Invalid),
                "{token}"
            );
        }
    }

    #[test]
    fn expired_tokens_are_rejected_as_expired() {
        let past = Timestamp::now().unix_timestamp() - 1;
        assert_eq!(
            verify_blob(
                &crypto(),
                &sign_blob(&crypto(), &blob(past)).unwrap(),
                Timestamp::now()
            ),
            Err(TokenError::Expired)
        );
        assert_eq!(
            verify_upload(
                &crypto(),
                &sign_upload(&crypto(), &upload(past)).unwrap(),
                Timestamp::now()
            ),
            Err(TokenError::Expired)
        );
    }

    #[test]
    fn blob_and_upload_tokens_are_not_interchangeable() {
        let upload_token = sign_upload(&crypto(), &upload(in_a_minute())).unwrap();
        let blob_token = sign_blob(&crypto(), &blob(in_a_minute())).unwrap();
        assert_eq!(
            verify_blob(&crypto(), &upload_token, Timestamp::now()),
            Err(TokenError::Invalid)
        );
        assert_eq!(
            verify_upload(&crypto(), &blob_token, Timestamp::now()),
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
                Timestamp::now()
            ),
            Err(TokenError::Invalid)
        );
    }
}
