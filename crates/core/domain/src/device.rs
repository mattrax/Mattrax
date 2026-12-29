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

/// Whether a device on this platform in this state is still under management.
/// A device that is not can be removed with `DELETE /devices/:id`.
pub fn still_managed(platform: DevicePlatform, state: DeviceState) -> bool {
    match platform {
        DevicePlatform::Android => !matches!(
            state,
            DeviceState::Unenrolled | DeviceState::UnenrollUnconfirmed | DeviceState::Revoked
        ),
        DevicePlatform::Apple => matches!(state, DeviceState::Enrolled | DeviceState::Unenrolling),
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

    /// Actions sent to Android devices as management commands.
    pub const ANDROID: &'static [Self] = &[
        Self::Sync,
        Self::Restart,
        Self::Lock,
        Self::Wipe,
        Self::Unenroll,
    ];

    /// Actions sent to Apple devices as MDM commands. A sync is sent to an Apple device as a push instead.
    pub const APPLE: &'static [Self] = &[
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

    /// Actions that move a device's lifecycle when they are requested, delivered or finished.
    pub const LIFECYCLE: &'static [Self] = &[Self::Unenroll, Self::Wipe];
}

/// What a device is sent as a command: an action someone requested, or the
/// internal DeviceInformation query Apple devices are asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandKind {
    Action(DeviceActionKind),
    DeviceInformation,
}

impl CommandKind {
    /// Every command kind: each device action, then the internal query.
    pub fn all() -> impl Iterator<Item = Self> {
        DeviceActionKind::ALL
            .into_iter()
            .map(Self::Action)
            .chain([Self::DeviceInformation])
    }

    /// The stored name of the command.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Action(kind) => kind.as_str(),
            Self::DeviceInformation => "device_information",
        }
    }

    /// The command a stored name names, or `None` for any other name.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "device_information" => Some(Self::DeviceInformation),
            _ => DeviceActionKind::parse(value).map(Self::Action),
        }
    }

    /// The requested action this command carries, if it is one.
    pub fn action(self) -> Option<DeviceActionKind> {
        match self {
            Self::Action(kind) => Some(kind),
            Self::DeviceInformation => None,
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    macro_rules! stored_values_match_serde {
        ($($name:ident: $ty:ty),* $(,)?) => {$(
            #[tear_pbt::test]
            fn $name(index: u8) {
                let stored = <$ty>::STORED;
                let value = stored[usize::from(index) % stored.len()];
                let variant = <$ty>::parse(value).expect("every stored value parses");
                assert_eq!(variant.as_str(), value);
                assert_eq!(serde_json::to_value(variant).unwrap(), serde_json::json!(value));
            }
        )*};
    }

    stored_values_match_serde! {
        platform_stored_values_match_serde: DevicePlatform,
        device_state_stored_values_match_serde: DeviceState,
        action_kind_stored_values_match_serde: DeviceActionKind,
        action_state_stored_values_match_serde: DeviceActionState,
    }

    #[tear_pbt::test]
    fn every_command_kind_round_trips_through_its_stored_name(index: u8) {
        let kinds: Vec<CommandKind> = CommandKind::all().collect();
        let kind = kinds[usize::from(index) % kinds.len()];
        assert_eq!(CommandKind::parse(kind.as_str()), Some(kind));
    }

    #[test]
    fn every_action_kind_is_stored_under_its_name() {
        assert_eq!(
            DeviceActionKind::ALL.map(|kind| kind.as_str()).as_slice(),
            DeviceActionKind::STORED
        );
    }

    #[test]
    fn unset_action_fields_are_omitted_and_may_be_absent() {
        let lock = DeviceActionType::Lock {
            message: None,
            phone_number: None,
        };
        assert_eq!(
            serde_json::to_value(&lock).expect("a lock serializes"),
            serde_json::json!({ "type": "lock" })
        );
        let lost_mode = DeviceActionType::EnableLostMode {
            message: None,
            phone_number: None,
            footnote: None,
        };
        assert_eq!(
            serde_json::to_value(&lost_mode).expect("lost mode serializes"),
            serde_json::json!({ "type": "enable_lost_mode" })
        );

        let lock: DeviceActionType = serde_json::from_value(serde_json::json!({ "type": "lock" }))
            .expect("a lock without fields deserializes");
        assert_eq!(
            lock,
            DeviceActionType::Lock {
                message: None,
                phone_number: None,
            }
        );
        let lost_mode: DeviceActionType = serde_json::from_value(serde_json::json!({
            "type": "enable_lost_mode",
            "message": "Call us",
            "footnote": null
        }))
        .expect("lost mode with a null footnote deserializes");
        assert_eq!(
            lost_mode,
            DeviceActionType::EnableLostMode {
                message: Some("Call us".into()),
                phone_number: None,
                footnote: None,
            }
        );
    }

    #[test]
    fn every_action_kind_is_sent_to_some_platform() {
        for kind in DeviceActionKind::ALL {
            assert!(
                DeviceActionKind::ANDROID.contains(&kind)
                    || DeviceActionKind::APPLE.contains(&kind),
                "{kind:?} is never sent"
            );
        }
    }
}
