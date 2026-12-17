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
