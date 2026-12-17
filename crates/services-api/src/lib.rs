//! Shared request and response types for the hosted Mattrax services API.

use serde::{Deserialize, Serialize};

/// Header Cloudflare sets with the connecting client's IP address.
pub const CF_CONNECTING_IP_HEADER: &str = "cf-connecting-ip";
/// Query parameter used to poll an APNs link.
pub const POLL_TOKEN_QUERY: &str = "poll_token";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateLinkRequest {
    /// Base64-encoded PKCS#10 CSR DER.
    pub csr_der: String,
    pub tenant_name: String,
    pub server_origin: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateLinkResponse {
    pub link_id: String,
    pub poll_token: String,
    pub verification_url: String,
    pub expires_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendEmailRequest {
    pub email: String,
    pub turnstile_token: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendEmailResponse {
    pub ok: bool,
    pub expires_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyCodeRequest {
    pub email: String,
    pub code: String,
    pub turnstile_token: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifyCodeResponse {
    pub session_token: String,
    pub expires_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApproveRequest {
    pub session_token: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApproveResponse {
    pub state: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkStatusResponse {
    pub id: String,
    pub state: String,
    pub tenant_name: String,
    pub server_origin: String,
    pub csr_fingerprint: String,
    pub verified_email: Option<String>,
    pub expires_at: i64,
    /// Base64-encoded signed Apple Push CSR plist once signed.
    pub plist: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorResponse {
    pub code: String,
    pub message: String,
}

impl ErrorResponse {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}
