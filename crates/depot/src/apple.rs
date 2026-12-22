//! Apple MDM depot records and operations.

use mttx_domain::{Actor, Sha256, TenantId, Timestamp};
use serde::{Deserialize, Serialize};

/// Lifecycle state of an Apple device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppleDeviceState {
    Enrolling,
    Enrolled,
    Unenrolling,
    Unenrolled,
    Revoked,
}

impl AppleDeviceState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Enrolling => "enrolling",
            Self::Enrolled => "enrolled",
            Self::Unenrolling => "unenrolling",
            Self::Unenrolled => "unenrolled",
            Self::Revoked => "revoked",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "enrolling" => Some(Self::Enrolling),
            "enrolled" => Some(Self::Enrolled),
            "unenrolling" => Some(Self::Unenrolling),
            "unenrolled" => Some(Self::Unenrolled),
            "revoked" => Some(Self::Revoked),
            _ => None,
        }
    }
}

impl AppleDeviceState {
    /// Devices in these states count as managed and may be unenrolled.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Enrolling | Self::Enrolled)
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Unenrolled | Self::Revoked)
    }

    /// Explicit lifecycle edges. Re-authentication is handled separately and
    /// may reset an existing device to `Enrolling`.
    pub fn can_transition_to(self, next: Self) -> bool {
        if self == next {
            return true;
        }
        matches!(
            (self, next),
            (Self::Enrolling, Self::Enrolled | Self::Unenrolling)
                | (Self::Enrolled, Self::Unenrolling)
                | (Self::Enrolled | Self::Unenrolling, Self::Enrolled)
                | (
                    Self::Enrolling | Self::Enrolled | Self::Unenrolling,
                    Self::Unenrolled
                )
                | (
                    Self::Enrolling | Self::Enrolled | Self::Unenrolling,
                    Self::Revoked
                )
        )
    }
}

/// The outcome of setting an Apple device's lifecycle state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppleDeviceStateUpdate {
    Updated(AppleDeviceRecord),
    NotFound,
    InvalidTransition(AppleDeviceRecord),
}

/// A managed Apple device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleDeviceRecord {
    pub id: String,
    pub tenant_id: TenantId,
    pub udid: String,
    pub enrollment_id: Option<String>,
    pub serial_number: Option<String>,
    pub device_name: Option<String>,
    pub model: Option<String>,
    pub model_identifier: Option<String>,
    pub product_name: Option<String>,
    pub os_version: Option<String>,
    pub build_version: Option<String>,
    pub supervised: Option<bool>,
    pub state: AppleDeviceState,
    pub certificate_id: Option<String>,
    pub topic: Option<String>,
    pub push_token: Option<Vec<u8>>,
    pub push_magic: Option<String>,
    pub unlock_token: Option<Vec<u8>>,
    pub bootstrap_token: Option<Vec<u8>>,
    pub facts: String,
    pub manifest_token: Option<Sha256>,
    pub last_check_in_at: Option<Timestamp>,
    pub enrolled_at: Option<Timestamp>,
    pub unenrolled_at: Option<Timestamp>,
    pub created_at: Timestamp,
}

/// Details for creating an Apple device row directly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAppleDevice {
    pub id: String,
    pub tenant_id: TenantId,
    pub udid: String,
    pub enrollment_id: Option<String>,
    pub certificate_id: Option<String>,
    pub created_at: Timestamp,
}

/// Input to an MDM Authenticate message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleAuthenticateInput {
    pub tenant_id: TenantId,
    /// Used as the device id when this UDID has not been seen before.
    pub new_device_id: String,
    pub udid: String,
    pub certificate_id: String,
    /// The enrollment link the certificate was issued through.
    pub enrollment_link_id: String,
    /// The tenant's device limit. A new device is refused once the tenant has
    /// this many enrolling or enrolled devices, or once its enrollment link has
    /// as many as the link's own limit.
    pub tenant_max_devices: Option<u32>,
    pub enrollment_id: Option<String>,
    pub device_name: Option<String>,
    pub model: Option<String>,
    pub model_identifier: Option<String>,
    pub product_name: Option<String>,
    pub os_version: Option<String>,
    pub build_version: Option<String>,
    pub serial_number: Option<String>,
    pub now: Timestamp,
}

/// The outcome of an MDM Authenticate message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppleAuthenticateOutcome {
    Authenticated(Box<AppleDeviceRecord>),
    /// The certificate has already authenticated a different device.
    CertificateBoundToAnotherDevice,
    /// The device is known with a different serial number.
    SerialNumberMismatch,
    /// The device is new and the tenant or enrollment link is full.
    DeviceLimitReached,
}

/// Input to an MDM TokenUpdate message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleTokenUpdateInput {
    pub topic: String,
    pub token: Vec<u8>,
    pub push_magic: String,
    pub unlock_token: Option<Vec<u8>>,
    pub awaiting_configuration: Option<bool>,
    pub now: Timestamp,
}

/// A per-user APNs push channel on an Apple device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleUserChannelRecord {
    pub tenant_id: TenantId,
    pub device_id: String,
    pub user_id: String,
    pub enrollment_id: Option<String>,
    pub user_short_name: Option<String>,
    pub user_long_name: Option<String>,
    pub topic: Option<String>,
    pub push_token: Option<Vec<u8>>,
    pub push_magic: Option<String>,
    pub configured: bool,
    pub updated_at: Timestamp,
    pub created_at: Timestamp,
}

/// Details for creating or updating an Apple user channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAppleUserChannel {
    pub tenant_id: TenantId,
    pub device_id: String,
    pub user_id: String,
    pub enrollment_id: Option<String>,
    pub user_short_name: Option<String>,
    pub user_long_name: Option<String>,
    pub topic: Option<String>,
    pub push_token: Option<Vec<u8>>,
    pub push_magic: Option<String>,
    pub configured: bool,
    pub now: Timestamp,
}

/// An Apple enrollment token record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleEnrollmentRecord {
    pub id: String,
    pub tenant_id: TenantId,
    pub token_sha256: Vec<u8>,
    pub expires_at: Timestamp,
    pub max_devices: Option<u32>,
    pub created_at: Timestamp,
}

/// Details for creating an Apple enrollment token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAppleEnrollment {
    pub id: String,
    pub tenant_id: TenantId,
    pub token_sha256: [u8; 32],
    pub expires_at: Timestamp,
    pub max_devices: Option<u32>,
    pub created_at: Timestamp,
}

/// A single-use SCEP challenge record, issued to one device after it proved
/// its UDID and serial number with its Apple device identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleScepChallengeRecord {
    pub challenge_sha256: Vec<u8>,
    pub tenant_id: TenantId,
    pub enrollment_id: String,
    pub udid: String,
    pub serial_number: String,
    pub expires_at: Timestamp,
    pub consumed_at: Option<Timestamp>,
    pub created_at: Timestamp,
}

/// Details for creating a SCEP challenge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAppleScepChallenge {
    pub challenge_sha256: [u8; 32],
    pub tenant_id: TenantId,
    pub enrollment_id: String,
    pub udid: String,
    pub serial_number: String,
    pub expires_at: Timestamp,
    pub created_at: Timestamp,
}

/// A tenant's Apple MDM CA generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleCaRecord {
    pub tenant_id: TenantId,
    pub issuer_id: String,
    pub generation: u32,
    pub cert_pem: String,
    pub key_storage_key: String,
    pub created_at: Timestamp,
    pub not_after: Timestamp,
    pub retired_at: Option<Timestamp>,
    pub is_current: bool,
}

/// Details for adding a CA generation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAppleCa {
    pub tenant_id: TenantId,
    pub issuer_id: String,
    pub generation: u32,
    pub cert_pem: String,
    pub key_storage_key: String,
    pub created_at: Timestamp,
    pub not_after: Timestamp,
}

/// A certificate issued to an Apple device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleIssuedCertificateRecord {
    pub id: String,
    pub tenant_id: TenantId,
    /// The device the certificate authenticated, set by Authenticate.
    pub device_id: Option<String>,
    pub serial: String,
    pub issuer_id: String,
    pub certificate_chain_pem: String,
    pub issued_at: Timestamp,
    pub expires_at: Timestamp,
    pub revoked_at: Option<Timestamp>,
    pub binding: AppleCertificateBinding,
}

/// The enrollment link and device a certificate was issued for. Only a device
/// reporting this UDID and serial number may authenticate with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleCertificateBinding {
    pub enrollment_id: String,
    pub udid: String,
    pub serial_number: String,
}

/// Details for creating an issued Apple certificate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAppleIssuedCertificate {
    pub id: String,
    pub tenant_id: TenantId,
    pub device_id: Option<String>,
    pub serial: String,
    pub issuer_id: String,
    pub certificate_chain_pem: String,
    pub issued_at: Timestamp,
    pub expires_at: Timestamp,
    pub binding: AppleCertificateBinding,
}

/// A queued Apple MDM command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleCommandRecord {
    pub id: String,
    pub tenant_id: TenantId,
    pub device_id: String,
    pub user_id: Option<String>,
    pub command_type: String,
    pub payload: String,
    pub state: String,
    pub created_at: Timestamp,
    pub delivered_at: Option<Timestamp>,
    pub acknowledged_at: Option<Timestamp>,
    pub result: Option<String>,
}

/// Details for queueing an Apple MDM command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAppleCommand {
    pub id: String,
    pub tenant_id: TenantId,
    pub device_id: String,
    pub user_id: Option<String>,
    pub command_type: String,
    pub payload: String,
    pub created_at: Timestamp,
}

/// A tenant's APNs push certificate: a signing request started with
/// `mttx apple apns setup`, or a certificate imported with its own key.
///
/// The newest imported record is the certificate the server pushes with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleApnsRequestRecord {
    pub id: String,
    pub tenant_id: TenantId,
    pub apple_id: String,
    pub encrypted_key: String,
    /// Certificate request sent through Services. Absent when a certificate was imported with its own key.
    pub csr_der: Option<Vec<u8>>,
    pub state: String,
    pub plist: Option<Vec<u8>>,
    pub certificate_pem: Option<String>,
    pub topic: Option<String>,
    pub fingerprint: Option<String>,
    pub not_before: Option<Timestamp>,
    pub not_after: Option<Timestamp>,
    pub created_by: Actor,
    pub imported_by: Option<Actor>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub completed_at: Option<Timestamp>,
}

/// Details for creating an APNs request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAppleApnsRequest {
    pub id: String,
    pub tenant_id: TenantId,
    pub apple_id: String,
    pub encrypted_key: String,
    pub csr_der: Option<Vec<u8>>,
    pub created_by: Actor,
    pub created_at: Timestamp,
}

/// A validated certificate to attach to an APNs request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleApnsImport {
    pub certificate_pem: String,
    pub topic: String,
    pub fingerprint: String,
    pub not_before: Timestamp,
    pub not_after: Timestamp,
    pub imported_by: Actor,
    pub imported_at: Timestamp,
}

/// Filter and pagination for Apple device listings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleDeviceFilter {
    pub state: Option<AppleDeviceState>,
    pub search: Option<String>,
    pub limit: u32,
    pub cursor: Option<String>,
}

/// One page of Apple devices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppleDevicePage {
    pub items: Vec<AppleDeviceRecord>,
    pub next_cursor: Option<String>,
}
