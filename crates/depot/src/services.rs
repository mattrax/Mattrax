//! Tenant links to Mattrax Services.

use mttx_domain::{TenantId, Timestamp};

/// Where a tenant's link to Mattrax Services is. A link is only stored once
/// Services has completed it, so there is no pending state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TenantServiceLinkStatus {
    Active,
    Revoked,
}

impl TenantServiceLinkStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Revoked => "revoked",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "active" => Some(Self::Active),
            "revoked" => Some(Self::Revoked),
            _ => None,
        }
    }
}

/// The single link a tenant can have to Mattrax Services.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TenantServiceLink {
    pub tenant_id: TenantId,
    /// The identifier Services gave the link, `tl_...`.
    pub link_id: String,
    pub status: TenantServiceLinkStatus,
    /// Encrypted ML-DSA-65 PKCS#8 private key of the link.
    pub encrypted_private_key: Vec<u8>,
    /// The billing status from the last heartbeat or signed call.
    pub billing_status: Option<String>,
    /// Where to fix billing, when Services gave one.
    pub billing_url: Option<String>,
    pub last_heartbeat_at: Option<Timestamp>,
    /// The last failed signed call, as JSON `{code, message, at}`.
    pub last_error: Option<String>,
}
