//! Android device management depot records and operations.

use android_dm_declarations::DeclarationStatus;
use android_dm_policy::{DeviceFacts, ManagementMode};
use android_dm_protocol::{Command, CommandAck, CommandId, DeviceId, WakeReason};
use mttx_domain::{Sha256, TenantId, Timestamp};
use serde::{Deserialize, Serialize};

use crate::device::{Device, EnrolledUser};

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
    Enrolled(Device),
    /// The key already belongs to a device this approval enrolled: a retry.
    Existing(Device),
    /// The key belongs to a device another approval created, or one that has
    /// left management.
    Retired(Device),
    /// The tenant has reached `max_devices`.
    LimitReached,
}

/// Filter and pagination for the merged device table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceListFilter {
    pub platform: Option<crate::actions::DevicePlatform>,
    pub mode: Option<ManagementMode>,
    pub state: Option<crate::device::DeviceState>,
    pub search: Option<String>,
    pub limit: u32,
    pub cursor: Option<DeviceId>,
}

/// One page from the merged device table.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceListPage {
    pub items: Vec<Device>,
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
    pub device: Device,
    /// Commands that are queued or delivered but not yet acknowledged.
    pub commands: Vec<Command>,
    /// The status token the server holds after the sync.
    pub stored_status_token: Option<Sha256>,
}

/// A device's wake state. `seq` advances on every wake; `latest` is the reason and
/// time of the most recent one, and is `None` until the device is first woken.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceWake {
    pub seq: u64,
    pub latest: Option<(WakeReason, Timestamp)>,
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
