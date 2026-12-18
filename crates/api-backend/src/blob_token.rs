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

trait Payload: serde::de::DeserializeOwned {
    const KIND: &'static str;
    fn kind(&self) -> &str;
    fn exp(&self) -> i64;
}

impl Payload for BlobPayload {
    const KIND: &'static str = "blob";
    fn kind(&self) -> &str {
        &self.kind
    }
    fn exp(&self) -> i64 {
        self.exp
    }
}
impl Payload for UploadPayload {
    const KIND: &'static str = "upload";
    fn kind(&self) -> &str {
        &self.kind
    }
    fn exp(&self) -> i64 {
        self.exp
    }
}

fn verify<T: Payload>(crypto: &SecretCrypto, token: &str) -> Result<T, TokenError> {
    let payload: T = crypto
        .verify_envelope(BLOB_KEY_INFO, token)
        .ok_or(TokenError::Invalid)?;
    if payload.kind() != T::KIND {
        return Err(TokenError::Invalid);
    }
    if Timestamp::now().unix_timestamp() > payload.exp() {
        return Err(TokenError::Expired);
    }
    Ok(payload)
}

/// Sign a blob URL token.
pub fn sign_blob(crypto: &SecretCrypto, payload: &BlobPayload) -> String {
    crypto.sign_envelope(BLOB_KEY_INFO, payload)
}

/// Verify and decode a blob URL token.
pub fn verify_blob(crypto: &SecretCrypto, token: &str) -> Result<BlobPayload, TokenError> {
    verify(crypto, token)
}

/// Sign a multipart upload token.
pub fn sign_upload(crypto: &SecretCrypto, payload: &UploadPayload) -> String {
    crypto.sign_envelope(BLOB_KEY_INFO, payload)
}

/// Verify and decode a multipart upload token.
pub fn verify_upload(crypto: &SecretCrypto, token: &str) -> Result<UploadPayload, TokenError> {
    verify(crypto, token)
}
