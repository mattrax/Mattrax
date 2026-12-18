//! Device action capabilities, parameter encoding and Apple command mapping.

use crate::http_util::MapToString as _;
use crate::http_util::{impl_string_enum, match_map};
use apple_dm_policy::Os;
use mttx_api::{
    DeviceAction, DeviceActionKind, DeviceActionType, DeviceMode, DevicePlatform, DeviceStatus,
};
use mttx_depot::{AppleDeviceRecord, DeviceActionRecord, DeviceRecord};

/// Everything that decides which actions a device accepts.
#[derive(Clone, Debug)]
pub struct ActionCapabilities {
    pub platform: DevicePlatform,
    pub state: DeviceStatus,
    pub mode: Option<DeviceMode>,
    pub os: Option<Os>,
    pub has_unlock_token: bool,
    pub supervised: Option<bool>,
}

match_map!(pub fn android_status(state: mttx_depot::DeviceState) -> DeviceStatus { mttx_depot::DeviceState::Enrolled => DeviceStatus::Enrolled, mttx_depot::DeviceState::Unenrolling => DeviceStatus::Unenrolling, mttx_depot::DeviceState::Unenrolled => DeviceStatus::Unenrolled, mttx_depot::DeviceState::UnenrollUnconfirmed => DeviceStatus::UnenrollUnconfirmed, mttx_depot::DeviceState::Revoked => DeviceStatus::Revoked });
match_map!(pub fn apple_status(state: mttx_depot::AppleDeviceState) -> DeviceStatus { mttx_depot::AppleDeviceState::Enrolling => DeviceStatus::Enrolling, mttx_depot::AppleDeviceState::Enrolled => DeviceStatus::Enrolled, mttx_depot::AppleDeviceState::Unenrolling => DeviceStatus::Unenrolling, mttx_depot::AppleDeviceState::Unenrolled => DeviceStatus::Unenrolled, mttx_depot::AppleDeviceState::Revoked => DeviceStatus::Revoked });

pub fn android_capabilities(device: &DeviceRecord) -> ActionCapabilities {
    ActionCapabilities {
        platform: DevicePlatform::Android,
        state: android_status(device.state),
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
        state: apple_status(device.state),
        mode: None,
        os: apple_os(device),
        has_unlock_token: device.unlock_token.is_some(),
        supervised: device.supervised,
    }
}

match_map!(#[doc = "Recovery state for an unenroll that was cancelled or did not complete."] pub fn apple_reenroll_state(enrolled_at: Option<mttx_domain::Timestamp>) -> mttx_depot::AppleDeviceState { Some(_) => mttx_depot::AppleDeviceState::Enrolled, None => mttx_depot::AppleDeviceState::Enrolling });

pub fn apple_os(device: &AppleDeviceRecord) -> Option<Os> {
    let facts = crate::apple_deploy::facts_from_record(device);
    if let Some(value) = facts.os.as_deref()
        && let Some(os) = Os::parse(value)
            .ok()
            .or_else(|| Os::from_product_name(value))
    {
        return Some(os);
    }
    let name = facts
        .product_name
        .as_deref()
        .or(device.product_name.as_deref())
        .or(device.model.as_deref())?;
    let lower = name.to_ascii_lowercase();
    let os = if lower.contains("ipad") {
        Os::Ipados
    } else if lower.contains("iphone") || lower.contains("ipod") {
        Os::Ios
    } else if lower.contains("mac") {
        Os::Macos
    } else if lower.contains("apple tv") || lower.contains("appletv") {
        Os::Tvos
    } else if lower.contains("vision") {
        Os::Visionos
    } else {
        return Os::from_product_name(name);
    };
    Some(os)
}

/// The single capability function for a platform, OS, mode and state.
pub fn available_actions(caps: &ActionCapabilities) -> Vec<DeviceActionKind> {
    use DeviceActionKind as K;
    let supervised = caps.supervised == Some(true);
    match (caps.platform, caps.state) {
        (DevicePlatform::Android, DeviceStatus::Enrolled) => {
            let mut actions = vec![K::Sync];
            if caps.mode == Some(DeviceMode::DeviceOwner) {
                actions.push(K::Restart);
            }
            actions.extend([K::Lock, K::Wipe, K::Unenroll]);
            actions
        }
        (DevicePlatform::Apple, DeviceStatus::Enrolling) => vec![K::Unenroll],
        (DevicePlatform::Apple, DeviceStatus::Enrolled) => match caps.os {
            Some(Os::Ios) | Some(Os::Ipados) => {
                let mut actions = vec![K::Sync];
                if supervised {
                    actions.extend([K::Restart, K::Shutdown]);
                }
                actions.extend([K::Lock, K::Wipe, K::Unenroll]);
                if caps.has_unlock_token {
                    actions.push(K::ClearPasscode);
                }
                if supervised {
                    actions.extend([K::EnableLostMode, K::DisableLostMode, K::PlayLostModeSound]);
                }
                actions
            }
            Some(Os::Macos) => {
                let mut actions = vec![
                    K::Sync,
                    K::Restart,
                    K::Shutdown,
                    K::Lock,
                    K::Wipe,
                    K::Unenroll,
                ];
                if caps.has_unlock_token {
                    actions.push(K::ClearPasscode);
                }
                actions
            }
            Some(Os::Tvos) | Some(Os::Visionos) | None => vec![K::Sync, K::Unenroll],
        },
        _ => Vec::new(),
    }
}

pub fn unsupported_message(caps: &ActionCapabilities, kind: DeviceActionKind) -> String {
    let state_ok = matches!(
        (caps.platform, caps.state),
        (DevicePlatform::Android, DeviceStatus::Enrolled)
            | (
                DevicePlatform::Apple,
                DeviceStatus::Enrolled | DeviceStatus::Enrolling
            )
    );
    if !state_ok {
        return format!(
            "device is in state '{}' and cannot accept actions",
            caps.state.as_str()
        );
    }
    let default = || format!("{} is not supported on this device", kind.as_str());
    let unlock_missing = || {
        "Apple device has not reported an unlock token, so clear_passcode is unavailable".to_owned()
    };
    let supervised_required = matches!(
        kind,
        DeviceActionKind::Restart
            | DeviceActionKind::Shutdown
            | DeviceActionKind::EnableLostMode
            | DeviceActionKind::DisableLostMode
            | DeviceActionKind::PlayLostModeSound
    );
    match caps.platform {
        DevicePlatform::Android => {
            if kind == DeviceActionKind::Shutdown {
                return "Android devices do not support shutdown actions".to_owned();
            }
            if kind == DeviceActionKind::Restart && caps.mode == Some(DeviceMode::WorkProfile) {
                return format!(
                    "Android work profile devices do not support {} actions",
                    kind.as_str()
                );
            }
            if matches!(
                kind,
                DeviceActionKind::ClearPasscode
                    | DeviceActionKind::EnableLostMode
                    | DeviceActionKind::DisableLostMode
                    | DeviceActionKind::PlayLostModeSound
            ) {
                return format!("Android devices do not support {} actions", kind.as_str());
            }
            default()
        }
        DevicePlatform::Apple => {
            if caps.state == DeviceStatus::Enrolling {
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
                Some(os @ (Os::Tvos | Os::Visionos)) => {
                    format!(
                        "{} is not supported on {} devices",
                        kind.as_str(),
                        os.as_str()
                    )
                }
                Some(Os::Ios) | Some(Os::Ipados) => {
                    if kind == DeviceActionKind::ClearPasscode && !caps.has_unlock_token {
                        return unlock_missing();
                    }
                    if supervised_required {
                        return match caps.supervised {
                            Some(false) => format!(
                                "{} requires a supervised device, and this device is not supervised",
                                kind.as_str()
                            ),
                            None => format!(
                                "{} requires device supervision, which has not been reported yet",
                                kind.as_str()
                            ),
                            Some(true) => default(),
                        };
                    }
                    default()
                }
                Some(Os::Macos) => match kind {
                    DeviceActionKind::ClearPasscode if !caps.has_unlock_token => unlock_missing(),
                    DeviceActionKind::EnableLostMode
                    | DeviceActionKind::DisableLostMode
                    | DeviceActionKind::PlayLostModeSound => format!(
                        "{} is only supported on supervised iOS and iPadOS devices",
                        kind.as_str()
                    ),
                    _ => default(),
                },
            }
        }
    }
}

pub fn parse_action_kind(value: &str) -> Option<DeviceActionKind> {
    DeviceActionKind::parse(value)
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
    serde_json::from_value(value).string()
}

pub fn record_to_api(
    record: &DeviceActionRecord,
    pin: Option<String>,
) -> Result<DeviceAction, String> {
    Ok(DeviceAction {
        id: record.id.clone(),
        action_type: action_from_record(record)?,
        requested_at: Some(record.requested_at),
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

impl_string_enum!(AppleCommandKind { Unenroll => "unenroll", Wipe => "wipe", Restart => "restart", Shutdown => "shutdown", Lock => "lock", ClearPasscode => "clear_passcode", EnableLostMode => "enable_lost_mode", DisableLostMode => "disable_lost_mode", PlayLostModeSound => "play_lost_mode_sound", Refresh => "refresh", DeviceInformation => "device_information" | "DeviceInformation" });

impl AppleCommandKind {
    pub fn from_action_kind(kind: DeviceActionKind) -> Option<Self> {
        (kind != DeviceActionKind::Sync)
            .then(|| Self::parse(kind.as_str()))
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apple_caps(os: Os, supervised: Option<bool>) -> ActionCapabilities {
        ActionCapabilities {
            platform: DevicePlatform::Apple,
            state: DeviceStatus::Enrolled,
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
