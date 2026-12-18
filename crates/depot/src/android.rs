//! Android device management depot records and operations.

use android_dm_declarations::{Declaration, DeclarationId, DeclarationRef, DeclarationStatus};
use android_dm_policy::{DeviceFacts, ManagementMode};
use android_dm_protocol::{
    CertificateId, Command, CommandAck, CommandId, DeviceId, EnrollmentSessionId, WakeReason,
};
use mttx_domain::{Email, Sha256, TenantId, Timestamp};
use serde::{Deserialize, Serialize};

/// A hashed administrator one-time enrollment token.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentTokenRecord {
    pub token_sha256: Vec<u8>,
    pub tenant_id: TenantId,
    pub mode: Option<ManagementMode>,
    pub expires_at: Timestamp,
    pub consumed_at: Option<Timestamp>,
    pub created_at: Timestamp,
}

/// Details for creating an enrollment token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewEnrollmentToken {
    pub token_sha256: [u8; 32],
    pub tenant_id: TenantId,
    pub mode: Option<ManagementMode>,
    pub expires_at: Timestamp,
    pub created_at: Timestamp,
}

/// One enrollment session (token flow or browser authorization flow).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollmentSessionRecord {
    pub id: EnrollmentSessionId,
    pub tenant_id: TenantId,
    pub mode: ManagementMode,
    pub csr_public_key_sha256: String,
    pub pkce_challenge: String,
    pub state: String,
    pub token_sha256: Option<Vec<u8>>,
    pub email: Option<Email>,
    pub code_sha256: Option<Vec<u8>>,
    pub approver: Option<Email>,
    pub expires_at: Timestamp,
    pub approved_at: Option<Timestamp>,
    pub consumed_at: Option<Timestamp>,
    pub device_id: Option<DeviceId>,
    pub certificate_id: Option<CertificateId>,
    pub created_at: Timestamp,
}

/// Details for creating an enrollment session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewEnrollmentSession {
    pub id: EnrollmentSessionId,
    pub tenant_id: TenantId,
    pub mode: ManagementMode,
    pub csr_public_key_sha256: String,
    pub pkce_challenge: String,
    pub state: String,
    pub token_sha256: Option<[u8; 32]>,
    pub email: Option<Email>,
    pub expires_at: Timestamp,
    pub created_at: Timestamp,
}

/// Lifecycle state of an enrolled device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceState {
    Enrolled,
    Unenrolling,
    Unenrolled,
    UnenrollUnconfirmed,
    Revoked,
}

impl DeviceState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Enrolled => "enrolled",
            Self::Unenrolling => "unenrolling",
            Self::Unenrolled => "unenrolled",
            Self::UnenrollUnconfirmed => "unenroll_unconfirmed",
            Self::Revoked => "revoked",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "enrolled" => Some(Self::Enrolled),
            "unenrolling" => Some(Self::Unenrolling),
            "unenrolled" => Some(Self::Unenrolled),
            "unenroll_unconfirmed" => Some(Self::UnenrollUnconfirmed),
            "revoked" => Some(Self::Revoked),
            _ => None,
        }
    }
}

/// An enrolled Android device and its latest reported state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceRecord {
    pub id: DeviceId,
    pub tenant_id: TenantId,
    pub mode: ManagementMode,
    pub state: DeviceState,
    pub user_unenroll_allowed: bool,
    pub facts: DeviceFacts,
    pub manifest_token: Option<Sha256>,
    pub last_status_token: Option<Sha256>,
    pub statuses: Vec<DeclarationStatus>,
    pub last_error: Option<String>,
    pub current_certificate_id: Option<CertificateId>,
    pub pending_certificate_id: Option<CertificateId>,
    pub csr_public_key_sha256: Option<String>,
    pub approved_by: Option<Email>,
    pub enrolled_at: Timestamp,
    pub last_check_in_at: Option<Timestamp>,
    pub unenroll_command_id: Option<CommandId>,
    pub unenroll_factory_reset: bool,
    pub unenroll_requested_at: Option<Timestamp>,
    pub unenroll_delivered_at: Option<Timestamp>,
    pub unenroll_acknowledged_at: Option<Timestamp>,
    pub unenroll_completed_at: Option<Timestamp>,
    pub unenroll_cancelled_at: Option<Timestamp>,
    pub created_at: Timestamp,
}

/// Filter and pagination for device listings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceFilter {
    pub mode: Option<ManagementMode>,
    pub state: Option<DeviceState>,
    /// Optional case-insensitive search across device id and tenant facts.
    pub search: Option<String>,
    pub limit: u32,
    /// Start after this device id.
    pub cursor: Option<DeviceId>,
}

/// One page of devices.
#[derive(Clone, Debug, PartialEq)]
pub struct DevicePage {
    pub items: Vec<DeviceRecord>,
    pub next_cursor: Option<DeviceId>,
}

/// The kind of issued certificate record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CertificateKind {
    Device,
    PendingDevice,
    Server,
    Issuer,
    Root,
}

impl CertificateKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::PendingDevice => "pending_device",
            Self::Server => "server",
            Self::Issuer => "issuer",
            Self::Root => "root",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "device" => Some(Self::Device),
            "pending_device" => Some(Self::PendingDevice),
            "server" => Some(Self::Server),
            "issuer" => Some(Self::Issuer),
            "root" => Some(Self::Root),
            _ => None,
        }
    }
}

/// An issued certificate record. Authorisation always uses this record, never
/// certificate subject text alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssuedCertificateRecord {
    pub id: CertificateId,
    pub tenant_id: TenantId,
    pub device_id: Option<DeviceId>,
    pub serial: String,
    pub issuer_id: String,
    pub kind: CertificateKind,
    pub certificate_chain_pem: String,
    pub csr_public_key_sha256: Option<String>,
    pub issued_at: Timestamp,
    pub expires_at: Timestamp,
    pub activated_at: Option<Timestamp>,
    pub retired_at: Option<Timestamp>,
    pub revoked_at: Option<Timestamp>,
}

/// A certificate to create.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewIssuedCertificate {
    pub id: CertificateId,
    pub tenant_id: TenantId,
    pub device_id: Option<DeviceId>,
    pub serial: String,
    pub issuer_id: String,
    pub kind: CertificateKind,
    pub certificate_chain_pem: String,
    pub csr_public_key_sha256: Option<String>,
    pub issued_at: Timestamp,
    pub expires_at: Timestamp,
    pub activated_at: Option<Timestamp>,
}

/// Result of looking up a certificate by issuer and serial.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum CertificateLookup {
    Found(IssuedCertificateRecord),
    NotFound,
}

/// Result of confirming a pending certificate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CertificateActivate {
    Activated(IssuedCertificateRecord),
    AlreadyActive(IssuedCertificateRecord),
    NotFound,
    InvalidState,
}

/// Result of setting a pending certificate for renewal.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum CertificatePending {
    Set(IssuedCertificateRecord),
    NotFound,
    InvalidState,
}

/// Everything needed to complete enrollment atomically.
#[derive(Clone, Debug)]
pub struct EnrollmentCompletion {
    pub session_id: EnrollmentSessionId,
    pub device_id: DeviceId,
    pub mode: ManagementMode,
    pub csr_public_key_sha256: String,
    pub certificate: NewIssuedCertificate,
    pub approved_by: Option<Email>,
    /// Present for token-flow enrollments; consumed on first completion.
    pub token_sha256: Option<[u8; 32]>,
    pub now: Timestamp,
}

/// The outcome of completing an enrollment.
#[derive(Clone, Debug, PartialEq)]
pub enum EnrollmentCompleteOutcome {
    Enrolled {
        device: DeviceRecord,
        certificate: IssuedCertificateRecord,
    },
    /// The same token/session and key already completed; returns the same
    /// device and certificate idempotently.
    AlreadyEnrolled {
        device: DeviceRecord,
        certificate: IssuedCertificateRecord,
    },
    SessionNotFound,
    SessionExpired,
    SessionConsumed,
    CsrMismatch,
    ModeMismatch,
}

/// Device sync state changes performed atomically.
#[derive(Clone, Debug)]
pub struct DeviceSyncUpdate {
    pub tenant_id: TenantId,
    pub device_id: DeviceId,
    pub manifest_token: Option<Sha256>,
    pub status_token: Option<Sha256>,
    pub statuses: Option<Vec<DeclarationStatus>>,
    pub facts: DeviceFacts,
    pub command_acks: Vec<CommandAck>,
    pub last_error: Option<String>,
    pub now: Timestamp,
}

/// The result of applying a sync.
#[derive(Clone, Debug)]
pub struct DeviceSyncOutcome {
    pub device: DeviceRecord,
    /// Commands that are queued or delivered but not yet acknowledged.
    pub commands: Vec<Command>,
    /// The status token the server holds after the sync.
    pub stored_status_token: Option<Sha256>,
}

/// Result of queueing an unenroll command.
#[derive(Clone, Debug, PartialEq)]
pub enum UnenrollQueueOutcome {
    Queued(DeviceRecord),
    AlreadyQueued(DeviceRecord),
    NotFound,
    InvalidState(DeviceRecord),
}

/// Result of cancelling an unenroll command.
#[derive(Clone, Debug, PartialEq)]
pub enum UnenrollCancelOutcome {
    Cancelled(DeviceRecord),
    NotFound,
    InvalidState(DeviceRecord),
}

/// A wake row for SSE fan-out.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WakeRow {
    pub id: i64,
    pub tenant_id: TenantId,
    pub device_id: DeviceId,
    pub reason: WakeReason,
    pub created_at: Timestamp,
}

/// A queued command row as stored in the depot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandRow {
    pub id: CommandId,
    pub tenant_id: TenantId,
    pub device_id: DeviceId,
    pub factory_reset: bool,
    pub state: String,
    pub created_at: Timestamp,
    pub delivered_at: Option<Timestamp>,
    pub acknowledged_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
    pub detail: Option<String>,
}

/// A PKI metadata entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PkiStateRecord {
    pub key: String,
    pub value: String,
    pub updated_at: Timestamp,
}

/// Cleanup counters returned by the background cleanup routine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CleanupCounts {
    pub enrollment_sessions: u64,
    pub enrollment_tokens: u64,
    pub pending_certificates: u64,
    pub manifests: u64,
}

/// Helper for building declaration references.
pub fn declaration_ref(declaration: &Declaration) -> DeclarationRef {
    DeclarationRef {
        id: declaration.id().clone(),
        token: declaration.token().clone(),
    }
}

/// Helper for declaration id parsing in depot implementations.
pub fn parse_declaration_id(value: &str) -> Result<DeclarationId, String> {
    DeclarationId::new(value)
}
