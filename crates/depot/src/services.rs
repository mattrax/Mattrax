//! Tenant links to Mattrax Services and the service outbox.

use mttx_domain::{TenantId, Timestamp};

/// Where a tenant's link to Mattrax Services is in its lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TenantServiceLinkStatus {
    Pending,
    Active,
    Revoked,
    Replaced,
}

impl TenantServiceLinkStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Active => "active",
            Self::Revoked => "revoked",
            Self::Replaced => "replaced",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "active" => Some(Self::Active),
            "revoked" => Some(Self::Revoked),
            "replaced" => Some(Self::Replaced),
            _ => None,
        }
    }
}

/// The single service link row a tenant can have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TenantServiceLink {
    pub tenant_id: TenantId,
    pub link_id: String,
    pub status: TenantServiceLinkStatus,
    /// Encrypted ML-DSA-65 PKCS#8 private key. Cleared once the link is replaced.
    pub encrypted_private_key: Option<Vec<u8>>,
    /// New key while re-keying the tenant's own active link in place.
    pub next_private_key: Option<Vec<u8>>,
    pub billing_status: Option<String>,
    pub last_success_at: Option<Timestamp>,
    pub last_error_code: Option<String>,
    pub last_error_message: Option<String>,
    pub last_error_at: Option<Timestamp>,
    /// The last APNs expiry threshold notice queued, as `<not_after>:<days>`.
    pub apns_expiry_notice: Option<String>,
    pub created_at: Timestamp,
}

/// A queued Services write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceOutboxKind {
    Email,
    ApnsSign,
}

impl ServiceOutboxKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Email => "email",
            Self::ApnsSign => "apns_sign",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "email" => Some(Self::Email),
            "apns_sign" => Some(Self::ApnsSign),
            _ => None,
        }
    }
}

/// Where a queued Services write is in its lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceOutboxState {
    Pending,
    Done,
    Failed,
}

impl ServiceOutboxState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "done" => Some(Self::Done),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// One row of the service outbox.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceOutboxRow {
    pub id: String,
    pub tenant_id: TenantId,
    pub kind: ServiceOutboxKind,
    pub payload: String,
    pub state: ServiceOutboxState,
    pub attempts: u32,
    pub next_attempt_at: Timestamp,
    pub locked_until: Option<Timestamp>,
    pub expires_at: Timestamp,
    pub last_error: Option<String>,
    pub result: Option<String>,
    pub completed_at: Option<Timestamp>,
    pub created_at: Timestamp,
}

/// A new service outbox row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewServiceOutboxRow {
    pub id: String,
    pub tenant_id: TenantId,
    pub kind: ServiceOutboxKind,
    pub payload: String,
    pub next_attempt_at: Timestamp,
    pub expires_at: Timestamp,
    pub created_at: Timestamp,
}
