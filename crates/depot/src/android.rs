//! Android device management depot records and operations.

use android_dm_declarations::{Declaration, DeclarationId, DeclarationRef, DeclarationStatus};
use android_dm_policy::{DeviceFacts, ManagementMode};
use android_dm_protocol::{Command, CommandAck, CommandId, DeviceId, WakeReason};
use mttx_domain::{Sha256, TenantId, Timestamp};
use serde::{Deserialize, Serialize};

/// Lifecycle state of an enrolled device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceState {
    Enrolling,
    Enrolled,
    Unenrolling,
    Unenrolled,
    UnenrollUnconfirmed,
    Revoked,
}

impl DeviceState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Enrolling => "enrolling",
            Self::Enrolled => "enrolled",
            Self::Unenrolling => "unenrolling",
            Self::Unenrolled => "unenrolled",
            Self::UnenrollUnconfirmed => "unenroll_unconfirmed",
            Self::Revoked => "revoked",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "enrolling" => Some(Self::Enrolling),
            "enrolled" => Some(Self::Enrolled),
            "unenrolling" => Some(Self::Unenrolling),
            "unenrolled" => Some(Self::Unenrolled),
            "unenroll_unconfirmed" => Some(Self::UnenrollUnconfirmed),
            "revoked" => Some(Self::Revoked),
            _ => None,
        }
    }

    /// Devices in these states count against `max_devices`.
    pub fn counts_toward_limit(self) -> bool {
        matches!(self, Self::Enrolled | Self::Unenrolling)
    }
}

/// The person a device is recorded against: the identity that approved its
/// enrollment. Absent for shared devices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrolledUser {
    pub provider: String,
    pub subject: String,
    pub email: Option<String>,
}

/// An enrolled Android device and its latest reported state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DeviceRecord {
    pub id: DeviceId,
    pub tenant_id: TenantId,
    pub mode: ManagementMode,
    pub state: DeviceState,
    pub facts: DeviceFacts,
    pub manifest_token: Option<Sha256>,
    pub last_status_token: Option<Sha256>,
    pub statuses: Vec<DeclarationStatus>,
    pub last_error: Option<String>,
    /// The device's P-256 public key, base64 SPKI. Unique per tenant.
    pub device_public_key_spki: String,
    /// The approval that enrolled the device.
    pub approval_id: String,
    pub request_sequence: u64,
    pub enrolled_user: Option<EnrolledUser>,
    pub enrolled_at: Timestamp,
    pub last_check_in_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub version: u64,
}

/// Everything needed to create a device for an approved enrollment.
#[derive(Clone, Debug)]
pub struct NewDeviceEnrollment {
    pub tenant_id: TenantId,
    pub device_id: DeviceId,
    pub mode: ManagementMode,
    pub device_public_key_spki: String,
    pub approval_id: String,
    pub enrolled_user: Option<EnrolledUser>,
    /// The tenant's `max_devices`, read under the tenant row lock.
    pub max_devices: Option<u32>,
    pub now: Timestamp,
}

/// The outcome of creating a device for an approved enrollment.
#[derive(Clone, Debug, PartialEq)]
pub enum DeviceEnrollOutcome {
    /// The device was created.
    Enrolled(DeviceRecord),
    /// The key already belongs to a device this approval enrolled: a retry.
    Existing(DeviceRecord),
    /// The key belongs to a device another approval created, or one that has
    /// left management.
    Retired(DeviceRecord),
    /// The tenant has reached `max_devices`.
    LimitReached,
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

/// A stored device on either platform.
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum StoredDevice {
    Android(DeviceRecord),
    Apple(Box<crate::apple::AppleDeviceRecord>),
}

/// Filter and pagination for the merged device table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceListFilter {
    pub platform: Option<crate::actions::DevicePlatform>,
    pub mode: Option<ManagementMode>,
    pub state: Option<DeviceState>,
    pub search: Option<String>,
    pub limit: u32,
    pub cursor: Option<DeviceId>,
}

/// One page from the merged device table.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceListPage {
    pub items: Vec<StoredDevice>,
    pub next_cursor: Option<DeviceId>,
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
    pub action_type: String,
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
    pub manifests: u64,
}

pub fn declaration_ref(declaration: &Declaration) -> DeclarationRef {
    DeclarationRef {
        id: declaration.id().clone(),
        token: declaration.token().clone(),
    }
}

pub fn parse_declaration_id(value: &str) -> Result<DeclarationId, String> {
    DeclarationId::new(value)
}
