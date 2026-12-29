//! Platform-neutral device actions.

use android_dm_protocol::{CommandId, DeviceId};
use mttx_domain::{Actor, CommandKind, DeviceActionState, DeviceActionType, TenantId, Timestamp};

use crate::lifecycle::CommandState;

pub use mttx_domain::DevicePlatform;

/// The status an Apple device reports for a command it was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppleStatus {
    Acknowledged,
    Error,
    CommandFormatError,
    NotNow,
    Idle,
}

impl AppleStatus {
    /// Reads the status string Apple sends. Anything unrecognised is an error.
    pub fn parse(value: &str) -> Self {
        if value.eq_ignore_ascii_case("Acknowledged") {
            Self::Acknowledged
        } else if value.eq_ignore_ascii_case("NotNow") {
            Self::NotNow
        } else if value.eq_ignore_ascii_case("CommandFormatError") {
            Self::CommandFormatError
        } else if value.eq_ignore_ascii_case("Idle") {
            Self::Idle
        } else {
            Self::Error
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Acknowledged => "Acknowledged",
            Self::Error => "Error",
            Self::CommandFormatError => "CommandFormatError",
            Self::NotNow => "NotNow",
            Self::Idle => "Idle",
        }
    }
}

/// A stored device action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceActionRecord {
    pub id: CommandId,
    pub tenant_id: TenantId,
    pub device_id: DeviceId,
    pub action_type: CommandKind,
    pub parameters: String,
    pub encrypted_secret: Option<String>,
    pub requested_at: Timestamp,
    /// Who requested the action. Absent for internal commands, such as Apple's DeviceInformation query.
    pub requested_by: Option<Actor>,
    pub delivered_at: Option<Timestamp>,
    pub acknowledged_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
    pub cancelled_at: Option<Timestamp>,
    pub failed_at: Option<Timestamp>,
    pub error: Option<String>,
    /// What the device reported with its answer, as JSON, for Apple commands.
    pub result: Option<String>,
    pub state: CommandState,
    pub version: u64,
}

/// Position of the last item on a page of device actions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceActionCursor {
    pub requested_at: Timestamp,
    pub id: CommandId,
}

/// Filters and paging for one device's actions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceActionListFilter {
    pub state: Option<DeviceActionState>,
    pub limit: u32,
    pub cursor: Option<DeviceActionCursor>,
}

/// One page of a device's actions, newest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceActionPage {
    pub items: Vec<DeviceActionRecord>,
    /// Id of the last item, to pass back as the cursor. Absent on the last page.
    pub next_cursor: Option<CommandId>,
}

/// Details for creating a device action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewDeviceAction {
    pub id: CommandId,
    pub tenant_id: TenantId,
    pub device_id: DeviceId,
    pub action_type: CommandKind,
    pub parameters: String,
    pub encrypted_secret: Option<String>,
    pub requested_at: Timestamp,
    pub requested_by: Option<Actor>,
}

/// An internal command for the grant's device, which the device protocol queues. The device
/// comes from the grant and no administrator requested it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewDeviceCommand {
    pub id: CommandId,
    pub action_type: CommandKind,
    pub parameters: String,
    pub encrypted_secret: Option<String>,
    pub requested_at: Timestamp,
}

/// An action an administrator requests for one device. The tenant, device and requester
/// come from the grant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceActionRequest {
    pub id: CommandId,
    pub action: DeviceActionType,
    pub parameters: String,
    pub encrypted_secret: Option<String>,
    pub requested_at: Timestamp,
}

/// The outcome of creating a device action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceActionCreateOutcome {
    Created(DeviceActionRecord),
    /// A non-terminal action of the same type is already queued for the device.
    AlreadyPending(DeviceActionRecord),
    DeviceNotFound,
}

/// The outcome of cancelling a device action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceActionCancelOutcome {
    Cancelled(DeviceActionRecord),
    NotFound,
    InvalidState(DeviceActionRecord),
}

/// The outcome of removing a device record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceDeleteOutcome {
    Deleted,
    NotFound,
    StillManaged,
}
