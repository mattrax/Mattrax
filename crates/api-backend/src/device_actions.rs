//! Device action capabilities, parameter encoding and Apple command mapping.

use apple_dm_policy::Os;
use mttx_api::{
    DeviceAction, DeviceActionKind, DeviceActionState, DeviceActionType, DeviceMode,
    DevicePlatform, DeviceState,
};
use mttx_depot::{Apple, CommandState, Device, DeviceActionRecord, Platform};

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

pub fn capabilities(device: &Device) -> ActionCapabilities {
    let state = device.state;
    match &device.platform {
        Platform::Android(android) => ActionCapabilities {
            platform: DevicePlatform::Android,
            state,
            mode: Some(match android.mode {
                android_dm_policy::ManagementMode::DeviceOwner => DeviceMode::DeviceOwner,
                android_dm_policy::ManagementMode::WorkProfile => DeviceMode::WorkProfile,
            }),
            os: None,
            has_unlock_token: false,
            supervised: None,
        },
        Platform::Apple(apple) => ActionCapabilities {
            platform: DevicePlatform::Apple,
            state,
            mode: None,
            os: apple_os(apple),
            has_unlock_token: apple.unlock_token.is_some(),
            supervised: apple.facts.supervised,
        },
    }
}

pub fn apple_os(apple: &Apple) -> Option<Os> {
    if let Some(os) = crate::apple_deploy::policy_facts(apple).os_value() {
        return Some(os);
    }
    let name = apple
        .facts
        .product_name
        .as_deref()
        .or(apple.facts.model.as_deref())?;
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
            caps.state.as_str()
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

/// The JSON an action's parameters are stored as: the whole action, tag included.
pub fn action_parameters(action_type: &DeviceActionType) -> Result<String, serde_json::Error> {
    serde_json::to_string(action_type)
}

/// Rebuild the API action type from a stored depot record's parameters.
pub fn action_from_record(record: &DeviceActionRecord) -> Result<DeviceActionType, String> {
    serde_json::from_str(&record.parameters).map_err(|error| {
        format!(
            "device action {} has unreadable parameters: {error}",
            record.id
        )
    })
}

pub fn record_to_api(
    record: &DeviceActionRecord,
    pin: Option<String>,
) -> Result<DeviceAction, String> {
    Ok(DeviceAction {
        id: record.id.clone(),
        action_type: action_from_record(record)?,
        state: action_state(record.state),
        requested_at: record.requested_at,
        requested_by: record
            .requested_by
            .clone()
            .ok_or_else(|| format!("device action {} has no requester", record.id))?,
        delivered_at: record.delivered_at,
        acknowledged_at: record.acknowledged_at,
        completed_at: record.completed_at,
        cancelled_at: record.cancelled_at,
        failed_at: record.failed_at,
        error: record.error.clone(),
        pin,
    })
}

/// The state an action is shown in. A deferred Apple command is still delivered.
pub fn action_state(state: CommandState) -> DeviceActionState {
    match state {
        CommandState::Queued => DeviceActionState::Queued,
        CommandState::Delivered | CommandState::Deferred => DeviceActionState::Delivered,
        CommandState::Acknowledged => DeviceActionState::Acknowledged,
        CommandState::Completed => DeviceActionState::Completed,
        CommandState::Failed => DeviceActionState::Failed,
        CommandState::Cancelled => DeviceActionState::Cancelled,
    }
}

pub fn pin_purpose(action_id: &str) -> String {
    format!("device action pin v1:{action_id}")
}

/// What a device is sent as a command: an action someone requested, or the
/// internal DeviceInformation query Apple devices are asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandKind {
    Action(DeviceActionKind),
    DeviceInformation,
}

impl CommandKind {
    pub fn parse(value: &str) -> Option<Self> {
        if value == "device_information" {
            return Some(Self::DeviceInformation);
        }
        serde_json::from_value(serde_json::Value::String(value.to_owned()))
            .ok()
            .map(Self::Action)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Action(kind) => kind.as_str(),
            Self::DeviceInformation => "device_information",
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
