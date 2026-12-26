//! Device action capabilities, parameter encoding and Apple command mapping.

use apple_dm_policy::Os;
use mttx_api::{
    DeviceAction, DeviceActionKind, DeviceActionState, DeviceActionType, DeviceMode,
    DevicePlatform, DeviceState,
};
use mttx_depot::{AppleDeviceRecord, CommandState, DeviceActionRecord, DeviceRecord};

/// Everything that decides which actions a device accepts.
#[derive(Clone, Debug)]
pub struct ActionCapabilities {
    pub platform: DevicePlatform,
    pub state: DeviceState,
    pub mode: Option<DeviceMode>,
    pub os: Option<Os>,
    pub has_unlock_token: bool,
    pub supervised: Option<bool>,
}

pub fn android_capabilities(device: &DeviceRecord) -> ActionCapabilities {
    ActionCapabilities {
        platform: DevicePlatform::Android,
        state: match device.state {
            mttx_depot::DeviceState::Enrolling => DeviceState::Enrolling,
            mttx_depot::DeviceState::Enrolled => DeviceState::Enrolled,
            mttx_depot::DeviceState::Unenrolling => DeviceState::Unenrolling,
            mttx_depot::DeviceState::Unenrolled => DeviceState::Unenrolled,
            mttx_depot::DeviceState::UnenrollUnconfirmed => DeviceState::UnenrollUnconfirmed,
            mttx_depot::DeviceState::Revoked => DeviceState::Revoked,
        },
        mode: Some(match device.mode {
            android_dm_policy::ManagementMode::DeviceOwner => DeviceMode::DeviceOwner,
            android_dm_policy::ManagementMode::WorkProfile => DeviceMode::WorkProfile,
        }),
        os: None,
        has_unlock_token: false,
        supervised: None,
    }
}

pub fn apple_capabilities(device: &AppleDeviceRecord) -> ActionCapabilities {
    ActionCapabilities {
        platform: DevicePlatform::Apple,
        state: match device.state {
            mttx_depot::AppleDeviceState::Enrolling => DeviceState::Enrolling,
            mttx_depot::AppleDeviceState::Enrolled => DeviceState::Enrolled,
            mttx_depot::AppleDeviceState::Unenrolling => DeviceState::Unenrolling,
            mttx_depot::AppleDeviceState::Unenrolled => DeviceState::Unenrolled,
            mttx_depot::AppleDeviceState::Revoked => DeviceState::Revoked,
        },
        mode: None,
        os: apple_os(device),
        has_unlock_token: device.unlock_token.is_some(),
        supervised: device.supervised,
    }
}

pub fn apple_os(device: &AppleDeviceRecord) -> Option<Os> {
    let facts = crate::apple_deploy::facts_from_record(device);
    if let Some(value) = facts.os.as_deref() {
        if let Ok(os) = Os::parse(value) {
            return Some(os);
        }
        if let Some(os) = Os::from_product_name(value) {
            return Some(os);
        }
    }
    let name = facts
        .product_name
        .as_deref()
        .or(device.product_name.as_deref())
        .or(device.model.as_deref())?;
    let lower = name.to_ascii_lowercase();
    if lower.contains("ipad") {
        Some(Os::Ipados)
    } else if lower.contains("iphone") || lower.contains("ipod") {
        Some(Os::Ios)
    } else if lower.contains("mac") {
        Some(Os::Macos)
    } else if lower.contains("apple tv") || lower.contains("appletv") {
        Some(Os::Tvos)
    } else if lower.contains("vision") {
        Some(Os::Visionos)
    } else {
        Os::from_product_name(name)
    }
}

/// The single capability function for a platform, OS, mode and state.
pub fn available_actions(caps: &ActionCapabilities) -> Vec<DeviceActionKind> {
    use DeviceActionKind as K;
    let mut actions = Vec::new();
    match (caps.platform, caps.state) {
        (DevicePlatform::Android, DeviceState::Enrolled) => {
            actions.push(K::Sync);
            if caps.mode == Some(DeviceMode::DeviceOwner) {
                actions.push(K::Restart);
            }
            actions.push(K::Lock);
            actions.push(K::Wipe);
            actions.push(K::Unenroll);
        }
        (DevicePlatform::Apple, DeviceState::Enrolling) => {
            actions.push(K::Unenroll);
        }
        (DevicePlatform::Apple, DeviceState::Enrolled) => match caps.os {
            Some(Os::Ios) | Some(Os::Ipados) => {
                actions.push(K::Sync);
                if caps.supervised == Some(true) {
                    actions.extend([K::Restart, K::Shutdown]);
                }
                actions.extend([K::Lock, K::Wipe, K::Unenroll]);
                if caps.has_unlock_token {
                    actions.push(K::ClearPasscode);
                }
                if caps.supervised == Some(true) {
                    actions.extend([K::EnableLostMode, K::DisableLostMode, K::PlayLostModeSound]);
                }
            }
            Some(Os::Macos) => {
                actions.extend([
                    K::Sync,
                    K::Restart,
                    K::Shutdown,
                    K::Lock,
                    K::Wipe,
                    K::Unenroll,
                ]);
                if caps.has_unlock_token {
                    actions.push(K::ClearPasscode);
                }
            }
            Some(Os::Tvos) | Some(Os::Visionos) => {
                actions.push(K::Sync);
                actions.push(K::Unenroll);
            }
            None => {
                actions.push(K::Sync);
                actions.push(K::Unenroll);
            }
        },
        _ => {}
    }
    actions
}

pub fn unsupported_message(caps: &ActionCapabilities, kind: DeviceActionKind) -> String {
    let state_ok = matches!(
        (caps.platform, caps.state),
        (DevicePlatform::Android, DeviceState::Enrolled)
            | (
                DevicePlatform::Apple,
                DeviceState::Enrolled | DeviceState::Enrolling
            )
    );
    if !state_ok {
        return format!(
            "device is in state '{}' and cannot accept actions",
            status_str(caps.state)
        );
    }
    match caps.platform {
        DevicePlatform::Android => match kind {
            DeviceActionKind::Shutdown => {
                "Android devices do not support shutdown actions".to_owned()
            }
            DeviceActionKind::Restart if caps.mode == Some(DeviceMode::WorkProfile) => {
                format!(
                    "Android work profile devices do not support {} actions",
                    kind.as_str()
                )
            }
            DeviceActionKind::ClearPasscode
            | DeviceActionKind::EnableLostMode
            | DeviceActionKind::DisableLostMode
            | DeviceActionKind::PlayLostModeSound => {
                format!("Android devices do not support {} actions", kind.as_str())
            }
            _ => format!("{} is not supported on this device", kind.as_str()),
        },
        DevicePlatform::Apple => {
            if caps.state == DeviceState::Enrolling {
                return format!(
                    "{} is not available until the device finishes enrolling",
                    kind.as_str()
                );
            }
            match caps.os {
                None => format!(
                    "the Apple device operating system is unknown, so {} is unavailable",
                    kind.as_str()
                ),
                Some(Os::Tvos) | Some(Os::Visionos) => format!(
                    "{} is not supported on {} devices",
                    kind.as_str(),
                    caps.os.map(Os::as_str).unwrap_or("this")
                ),
                Some(Os::Ios) | Some(Os::Ipados) => match kind {
                    DeviceActionKind::ClearPasscode if !caps.has_unlock_token => {
                        "Apple device has not reported an unlock token, so clear_passcode is unavailable"
                            .to_owned()
                    }
                    DeviceActionKind::Restart
                    | DeviceActionKind::Shutdown
                    | DeviceActionKind::EnableLostMode
                    | DeviceActionKind::DisableLostMode
                    | DeviceActionKind::PlayLostModeSound
                        if caps.supervised == Some(false) =>
                    {
                        format!(
                            "{} requires a supervised device, and this device is not supervised",
                            kind.as_str()
                        )
                    }
                    DeviceActionKind::Restart
                    | DeviceActionKind::Shutdown
                    | DeviceActionKind::EnableLostMode
                    | DeviceActionKind::DisableLostMode
                    | DeviceActionKind::PlayLostModeSound
                        if caps.supervised.is_none() =>
                    {
                        format!(
                            "{} requires device supervision, which has not been reported yet",
                            kind.as_str()
                        )
                    }
                    _ => format!("{} is not supported on this device", kind.as_str()),
                },
                Some(Os::Macos) => match kind {
                    DeviceActionKind::ClearPasscode if !caps.has_unlock_token => {
                        "Apple device has not reported an unlock token, so clear_passcode is unavailable"
                            .to_owned()
                    }
                    DeviceActionKind::EnableLostMode
                    | DeviceActionKind::DisableLostMode
                    | DeviceActionKind::PlayLostModeSound => format!(
                        "{} is only supported on supervised iOS and iPadOS devices",
                        kind.as_str()
                    ),
                    _ => format!("{} is not supported on this device", kind.as_str()),
                },
            }
        }
    }
}

fn status_str(state: DeviceState) -> &'static str {
    match state {
        DeviceState::Enrolling => "enrolling",
        DeviceState::Enrolled => "enrolled",
        DeviceState::Unenrolling => "unenrolling",
        DeviceState::Unenrolled => "unenrolled",
        DeviceState::UnenrollUnconfirmed => "unenroll_unconfirmed",
        DeviceState::Revoked => "revoked",
    }
}

pub fn parse_action_kind(value: &str) -> Option<DeviceActionKind> {
    use DeviceActionKind as K;
    match value {
        "sync" => Some(K::Sync),
        "restart" => Some(K::Restart),
        "shutdown" => Some(K::Shutdown),
        "lock" => Some(K::Lock),
        "wipe" => Some(K::Wipe),
        "unenroll" => Some(K::Unenroll),
        "clear_passcode" => Some(K::ClearPasscode),
        "enable_lost_mode" => Some(K::EnableLostMode),
        "disable_lost_mode" => Some(K::DisableLostMode),
        "play_lost_mode_sound" => Some(K::PlayLostModeSound),
        _ => None,
    }
}

/// Canonical JSON object of an action's per-action parameters.
pub fn action_parameters(action_type: &DeviceActionType) -> String {
    let mut value = serde_json::to_value(action_type).unwrap_or_default();
    if let Some(object) = value.as_object_mut() {
        object.remove("type");
    }
    value.to_string()
}

/// Rebuild the API action type from a stored depot record.
pub fn action_from_record(record: &DeviceActionRecord) -> Result<DeviceActionType, String> {
    let mut value: serde_json::Value =
        serde_json::from_str(&record.parameters).unwrap_or_else(|_| serde_json::json!({}));
    let Some(object) = value.as_object_mut() else {
        return Err("device action parameters must be a JSON object".to_owned());
    };
    object.insert(
        "type".to_owned(),
        serde_json::Value::String(record.action_type.clone()),
    );
    serde_json::from_value(value).map_err(|error| error.to_string())
}

pub fn record_to_api(
    record: &DeviceActionRecord,
    pin: Option<String>,
) -> Result<DeviceAction, String> {
    Ok(DeviceAction {
        id: record.id.clone(),
        action_type: action_from_record(record)?,
        state: action_state_to_wire(record.state),
        requested_at: record.requested_at,
        requested_by: record.requested_by.clone(),
        delivered_at: record.delivered_at,
        acknowledged_at: record.acknowledged_at,
        completed_at: record.completed_at,
        cancelled_at: record.cancelled_at,
        failed_at: record.failed_at,
        error: record.error.clone(),
        pin,
    })
}

pub fn action_state_to_wire(state: CommandState) -> DeviceActionState {
    match state {
        CommandState::Queued => DeviceActionState::Queued,
        CommandState::Delivered => DeviceActionState::Delivered,
        CommandState::Acknowledged => DeviceActionState::Acknowledged,
        CommandState::Completed => DeviceActionState::Completed,
        CommandState::Failed => DeviceActionState::Failed,
        CommandState::Cancelled => DeviceActionState::Cancelled,
    }
}

pub fn action_state_from_wire(state: DeviceActionState) -> CommandState {
    match state {
        DeviceActionState::Queued => CommandState::Queued,
        DeviceActionState::Delivered => CommandState::Delivered,
        DeviceActionState::Acknowledged => CommandState::Acknowledged,
        DeviceActionState::Completed => CommandState::Completed,
        DeviceActionState::Failed => CommandState::Failed,
        DeviceActionState::Cancelled => CommandState::Cancelled,
    }
}

pub fn pin_purpose(action_id: &str) -> String {
    format!("device action pin v1:{action_id}")
}

/// Typed Apple MDM command types stored in `apple_commands`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppleCommandKind {
    Unenroll,
    Wipe,
    Restart,
    Shutdown,
    Lock,
    ClearPasscode,
    EnableLostMode,
    DisableLostMode,
    PlayLostModeSound,
    Refresh,
    DeviceInformation,
}

impl AppleCommandKind {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "unenroll" => Some(Self::Unenroll),
            "wipe" => Some(Self::Wipe),
            "restart" => Some(Self::Restart),
            "shutdown" => Some(Self::Shutdown),
            "lock" => Some(Self::Lock),
            "clear_passcode" => Some(Self::ClearPasscode),
            "enable_lost_mode" => Some(Self::EnableLostMode),
            "disable_lost_mode" => Some(Self::DisableLostMode),
            "play_lost_mode_sound" => Some(Self::PlayLostModeSound),
            "refresh" => Some(Self::Refresh),
            "device_information" | "DeviceInformation" => Some(Self::DeviceInformation),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unenroll => "unenroll",
            Self::Wipe => "wipe",
            Self::Restart => "restart",
            Self::Shutdown => "shutdown",
            Self::Lock => "lock",
            Self::ClearPasscode => "clear_passcode",
            Self::EnableLostMode => "enable_lost_mode",
            Self::DisableLostMode => "disable_lost_mode",
            Self::PlayLostModeSound => "play_lost_mode_sound",
            Self::Refresh => "refresh",
            Self::DeviceInformation => "device_information",
        }
    }

    pub fn from_action_kind(kind: DeviceActionKind) -> Option<Self> {
        match kind {
            DeviceActionKind::Sync => None,
            DeviceActionKind::Restart => Some(Self::Restart),
            DeviceActionKind::Shutdown => Some(Self::Shutdown),
            DeviceActionKind::Lock => Some(Self::Lock),
            DeviceActionKind::Wipe => Some(Self::Wipe),
            DeviceActionKind::Unenroll => Some(Self::Unenroll),
            DeviceActionKind::ClearPasscode => Some(Self::ClearPasscode),
            DeviceActionKind::EnableLostMode => Some(Self::EnableLostMode),
            DeviceActionKind::DisableLostMode => Some(Self::DisableLostMode),
            DeviceActionKind::PlayLostModeSound => Some(Self::PlayLostModeSound),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apple_caps(os: Os, supervised: Option<bool>) -> ActionCapabilities {
        ActionCapabilities {
            platform: DevicePlatform::Apple,
            state: DeviceState::Enrolled,
            mode: None,
            os: Some(os),
            has_unlock_token: true,
            supervised,
        }
    }

    #[test]
    fn ios_supervised_only_actions_require_supervision() {
        use DeviceActionKind as K;
        let gated = [
            K::Restart,
            K::Shutdown,
            K::EnableLostMode,
            K::DisableLostMode,
            K::PlayLostModeSound,
        ];
        let supervised = available_actions(&apple_caps(Os::Ios, Some(true)));
        for kind in gated {
            assert!(supervised.contains(&kind), "missing {kind:?}");
        }
        for supervised in [Some(false), None] {
            let actions = available_actions(&apple_caps(Os::Ios, supervised));
            for kind in gated {
                assert!(
                    !actions.contains(&kind),
                    "{kind:?} offered with supervised={supervised:?}"
                );
            }
            for kind in [K::Sync, K::Lock, K::Wipe, K::Unenroll, K::ClearPasscode] {
                assert!(actions.contains(&kind), "missing {kind:?}");
            }
        }
    }

    #[test]
    fn macos_restart_and_shutdown_do_not_require_supervision() {
        use DeviceActionKind as K;
        for supervised in [Some(true), Some(false), None] {
            let actions = available_actions(&apple_caps(Os::Macos, supervised));
            assert!(actions.contains(&K::Restart));
            assert!(actions.contains(&K::Shutdown));
            assert!(!actions.contains(&K::EnableLostMode));
            assert!(!actions.contains(&K::DisableLostMode));
            assert!(!actions.contains(&K::PlayLostModeSound));
        }
    }
}
