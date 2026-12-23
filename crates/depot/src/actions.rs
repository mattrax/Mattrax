//! Platform-neutral device actions.

use mttx_domain::{Actor, TenantId, Timestamp};
use serde::{Deserialize, Serialize};

use crate::lifecycle::CommandState;

/// The platform a device belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevicePlatform {
    Android,
    Apple,
}

impl DevicePlatform {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Android => "android",
            Self::Apple => "apple",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "android" => Some(Self::Android),
            "apple" => Some(Self::Apple),
            _ => None,
        }
    }
}

/// A stored device action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceActionRecord {
    pub id: String,
    pub tenant_id: TenantId,
    pub device_id: String,
    pub platform: DevicePlatform,
    pub action_type: String,
    pub parameters: String,
    pub encrypted_secret: Option<String>,
    pub requested_at: Timestamp,
    pub requested_by: Actor,
    pub delivered_at: Option<Timestamp>,
    pub acknowledged_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
    pub cancelled_at: Option<Timestamp>,
    pub failed_at: Option<Timestamp>,
    pub error: Option<String>,
    pub state: CommandState,
    pub state_data: String,
    pub version: u64,
}

/// Details for creating a device action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewDeviceAction {
    pub id: String,
    pub tenant_id: TenantId,
    pub device_id: String,
    pub platform: DevicePlatform,
    pub action_type: String,
    pub parameters: String,
    pub encrypted_secret: Option<String>,
    pub requested_at: Timestamp,
    pub requested_by: Actor,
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
