//! The device vocabulary the depot, the API and the CLI share: platforms,
//! lifecycle states and the actions administrators request.

use mttx_machine::StoredState;
use serde::{Deserialize, Serialize};
use specta::Type;

/// The platform a device runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type, StoredState)]
#[serde(rename_all = "snake_case")]
pub enum DevicePlatform {
    Android,
    Apple,
}

/// Where a device is in its management lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type, StoredState)]
#[serde(rename_all = "snake_case")]
pub enum DeviceState {
    /// The device is still enrolling.
    Enrolling,
    /// The device is managed.
    Enrolled,
    /// An unenroll has been requested and the device has not finished it.
    Unenrolling,
    /// The device confirmed it is no longer managed.
    Unenrolled,
    /// The device stopped being managed, but never confirmed the unenroll.
    UnenrollUnconfirmed,
    /// The device's access was revoked.
    Revoked,
}

impl DeviceState {
    /// Devices in these states count as managed and may be unenrolled.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Enrolling | Self::Enrolled)
    }
}

/// The kind of action requested on a device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DeviceActionType {
    /// Ask the device to check in now.
    Sync,
    /// Restart the device.
    Restart,
    /// Shut the device down.
    Shutdown,
    /// Lock the device.
    Lock {
        /// Message shown on the lock screen.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        /// Phone number shown on the lock screen.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        phone_number: Option<String>,
    },
    /// Factory reset the device.
    Wipe,
    /// Unenroll the device from management.
    Unenroll,
    /// Clear the device passcode.
    ClearPasscode,
    /// Enable lost mode on a supervised iOS or iPadOS device.
    EnableLostMode {
        /// Message shown on the device.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        /// Phone number shown on the device.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        phone_number: Option<String>,
        /// Footnote shown on the device.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        footnote: Option<String>,
    },
    /// Disable lost mode.
    DisableLostMode,
    /// Play a sound on a device in lost mode.
    PlayLostModeSound,
}

/// The name of a device action, without parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type, StoredState)]
#[serde(rename_all = "snake_case")]
pub enum DeviceActionKind {
    Sync,
    Restart,
    Shutdown,
    Lock,
    Wipe,
    Unenroll,
    ClearPasscode,
    EnableLostMode,
    DisableLostMode,
    PlayLostModeSound,
}

impl DeviceActionType {
    /// The action's name without its parameters.
    pub fn kind(&self) -> DeviceActionKind {
        match self {
            Self::Sync => DeviceActionKind::Sync,
            Self::Restart => DeviceActionKind::Restart,
            Self::Shutdown => DeviceActionKind::Shutdown,
            Self::Lock { .. } => DeviceActionKind::Lock,
            Self::Wipe => DeviceActionKind::Wipe,
            Self::Unenroll => DeviceActionKind::Unenroll,
            Self::ClearPasscode => DeviceActionKind::ClearPasscode,
            Self::EnableLostMode { .. } => DeviceActionKind::EnableLostMode,
            Self::DisableLostMode => DeviceActionKind::DisableLostMode,
            Self::PlayLostModeSound => DeviceActionKind::PlayLostModeSound,
        }
    }
}

impl DeviceActionKind {
    /// Every action kind, in declaration order.
    pub const ALL: [Self; 10] = [
        Self::Sync,
        Self::Restart,
        Self::Shutdown,
        Self::Lock,
        Self::Wipe,
        Self::Unenroll,
        Self::ClearPasscode,
        Self::EnableLostMode,
        Self::DisableLostMode,
        Self::PlayLostModeSound,
    ];
}

/// Where a device action is in its lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type, StoredState)]
#[serde(rename_all = "snake_case")]
pub enum DeviceActionState {
    /// Waiting for the device to check in.
    Queued,
    /// The device was woken for the action.
    Delivered,
    /// The device received the action and has not finished it.
    Acknowledged,
    /// The device finished the action.
    Completed,
    /// The action failed on the device or could not be delivered.
    Failed,
    /// The action was cancelled before it reached the device.
    Cancelled,
}
