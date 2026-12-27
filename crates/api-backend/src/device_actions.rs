//! Device action capabilities, parameter encoding and Apple command mapping.

use std::fmt;

use android_dm_protocol::CommandId;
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

/// Why a device refuses an action. Its `Display` text is what API consumers see.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unsupported {
    State(DeviceState),
    Enrolling(DeviceActionKind),
    UnknownOs(DeviceActionKind),
    OsWithout(DeviceActionKind, Os),
    UnlockToken,
    Unsupervised(DeviceActionKind),
    SupervisionUnknown(DeviceActionKind),
    MacosLostMode(DeviceActionKind),
    Android(DeviceActionKind),
    AndroidWorkProfile(DeviceActionKind),
    Unavailable(DeviceActionKind),
    LockParameters,
}

impl fmt::Display for Unsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::State(state) => write!(
                f,
                "device is in state '{}' and cannot accept actions",
                state.as_str()
            ),
            Self::Enrolling(kind) => write!(
                f,
                "{} is not available until the device finishes enrolling",
                kind.as_str()
            ),
            Self::UnknownOs(kind) => write!(
                f,
                "the Apple device operating system is unknown, so {} is unavailable",
                kind.as_str()
            ),
            Self::OsWithout(kind, os) => {
                write!(
                    f,
                    "{} is not supported on {} devices",
                    kind.as_str(),
                    os.as_str()
                )
            }
            Self::UnlockToken => f.write_str(
                "Apple device has not reported an unlock token, so clear_passcode is unavailable",
            ),
            Self::Unsupervised(kind) => write!(
                f,
                "{} requires a supervised device, and this device is not supervised",
                kind.as_str()
            ),
            Self::SupervisionUnknown(kind) => write!(
                f,
                "{} requires device supervision, which has not been reported yet",
                kind.as_str()
            ),
            Self::MacosLostMode(kind) => write!(
                f,
                "{} is only supported on supervised iOS and iPadOS devices",
                kind.as_str()
            ),
            Self::Android(kind) => {
                write!(
                    f,
                    "Android devices do not support {} actions",
                    kind.as_str()
                )
            }
            Self::AndroidWorkProfile(kind) => write!(
                f,
                "Android work profile devices do not support {} actions",
                kind.as_str()
            ),
            Self::Unavailable(kind) => {
                write!(f, "{} is not supported on this device", kind.as_str())
            }
            Self::LockParameters => {
                f.write_str("Android devices do not support lock message or phone number")
            }
        }
    }
}

/// Why `kind` is refused on this device, or `None` when the device offers it.
fn refusal(caps: &ActionCapabilities, kind: DeviceActionKind) -> Option<Unsupported> {
    use DeviceActionKind as K;
    match (caps.platform, caps.state) {
        (DevicePlatform::Android, DeviceState::Enrolled) => match kind {
            K::Sync | K::Lock | K::Wipe | K::Unenroll => None,
            K::Restart => match caps.mode {
                Some(DeviceMode::DeviceOwner) => None,
                Some(DeviceMode::WorkProfile) => Some(Unsupported::AndroidWorkProfile(kind)),
                None => Some(Unsupported::Unavailable(kind)),
            },
            K::Shutdown
            | K::ClearPasscode
            | K::EnableLostMode
            | K::DisableLostMode
            | K::PlayLostModeSound => Some(Unsupported::Android(kind)),
        },
        (DevicePlatform::Apple, DeviceState::Enrolling) => {
            (kind != K::Unenroll).then_some(Unsupported::Enrolling(kind))
        }
        (DevicePlatform::Apple, DeviceState::Enrolled) => apple_refusal(caps, kind),
        (_, state) => Some(Unsupported::State(state)),
    }
}

fn apple_refusal(caps: &ActionCapabilities, kind: DeviceActionKind) -> Option<Unsupported> {
    use DeviceActionKind as K;
    let basic = matches!(kind, K::Sync | K::Unenroll);
    match caps.os {
        None => (!basic).then_some(Unsupported::UnknownOs(kind)),
        Some(os @ (Os::Tvos | Os::Visionos)) => {
            (!basic).then_some(Unsupported::OsWithout(kind, os))
        }
        Some(Os::Ios | Os::Ipados) => match kind {
            K::ClearPasscode if !caps.has_unlock_token => Some(Unsupported::UnlockToken),
            K::Restart
            | K::Shutdown
            | K::EnableLostMode
            | K::DisableLostMode
            | K::PlayLostModeSound => match caps.supervised {
                Some(true) => None,
                Some(false) => Some(Unsupported::Unsupervised(kind)),
                None => Some(Unsupported::SupervisionUnknown(kind)),
            },
            _ => None,
        },
        Some(Os::Macos) => match kind {
            K::ClearPasscode if !caps.has_unlock_token => Some(Unsupported::UnlockToken),
            K::EnableLostMode | K::DisableLostMode | K::PlayLostModeSound => {
                Some(Unsupported::MacosLostMode(kind))
            }
            _ => None,
        },
    }
}

/// The actions a device accepts, in `DeviceActionKind::ALL` order.
pub fn available_actions(caps: &ActionCapabilities) -> Vec<DeviceActionKind> {
    DeviceActionKind::ALL
        .into_iter()
        .filter(|kind| refusal(caps, *kind).is_none())
        .collect()
}

/// Whether a device accepts `action`, and if not, why.
pub fn check_action(
    caps: &ActionCapabilities,
    action: &DeviceActionType,
) -> Result<(), Unsupported> {
    if let Some(why) = refusal(caps, action.kind()) {
        return Err(why);
    }
    match action {
        DeviceActionType::Lock {
            message,
            phone_number,
        } if caps.platform == DevicePlatform::Android
            && (message.is_some() || phone_number.is_some()) =>
        {
            Err(Unsupported::LockParameters)
        }
        _ => Ok(()),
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
        id: record.id.to_string(),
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

pub fn pin_purpose(action_id: &CommandId) -> String {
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

    fn capabilities_at(seed: u16) -> ActionCapabilities {
        let mut rest = usize::from(seed);
        let mut digit = |radix: usize| {
            let digit = rest % radix;
            rest /= radix;
            digit
        };
        let platform = [DevicePlatform::Android, DevicePlatform::Apple][digit(2)];
        let state = [
            DeviceState::Enrolling,
            DeviceState::Enrolled,
            DeviceState::Unenrolling,
            DeviceState::Unenrolled,
            DeviceState::UnenrollUnconfirmed,
            DeviceState::Revoked,
        ][digit(6)];
        let mode = [
            None,
            Some(DeviceMode::DeviceOwner),
            Some(DeviceMode::WorkProfile),
        ][digit(3)];
        let os = [
            None,
            Some(Os::Macos),
            Some(Os::Ios),
            Some(Os::Ipados),
            Some(Os::Tvos),
            Some(Os::Visionos),
        ][digit(6)];
        let has_unlock_token = digit(2) == 1;
        let supervised = [None, Some(true), Some(false)][digit(3)];
        ActionCapabilities {
            platform,
            state,
            mode,
            os,
            has_unlock_token,
            supervised,
        }
    }

    /// `lock` selects the Lock parameters: bit 0 sets the message, bit 1 the phone number.
    fn action(kind: DeviceActionKind, lock: u8) -> DeviceActionType {
        use DeviceActionKind as K;
        let text = |bit: u8| (lock & bit != 0).then(|| "call me".to_owned());
        match kind {
            K::Sync => DeviceActionType::Sync,
            K::Restart => DeviceActionType::Restart,
            K::Shutdown => DeviceActionType::Shutdown,
            K::Lock => DeviceActionType::Lock {
                message: text(1),
                phone_number: text(2),
            },
            K::Wipe => DeviceActionType::Wipe,
            K::Unenroll => DeviceActionType::Unenroll,
            K::ClearPasscode => DeviceActionType::ClearPasscode,
            K::EnableLostMode => DeviceActionType::EnableLostMode {
                message: None,
                phone_number: None,
                footnote: None,
            },
            K::DisableLostMode => DeviceActionType::DisableLostMode,
            K::PlayLostModeSound => DeviceActionType::PlayLostModeSound,
        }
    }

    #[tear_pbt::test]
    fn an_action_is_offered_exactly_when_it_is_accepted_without_parameters(seed: u16) {
        let caps = capabilities_at(seed);
        let offered = available_actions(&caps);
        for kind in DeviceActionKind::ALL {
            assert_eq!(
                offered.contains(&kind),
                check_action(&caps, &action(kind, 0)).is_ok(),
                "{kind:?} on {caps:?}"
            );
        }
    }

    #[tear_pbt::test]
    fn an_action_is_never_accepted_when_its_kind_is_not_offered(seed: u16, lock: u8) {
        let caps = capabilities_at(seed);
        let offered = available_actions(&caps);
        for kind in DeviceActionKind::ALL {
            if !offered.contains(&kind) {
                assert!(
                    check_action(&caps, &action(kind, lock)).is_err(),
                    "{kind:?} with lock {lock} accepted on {caps:?}"
                );
            }
        }
    }

    #[test]
    fn every_action_kind_is_listed() {
        assert_eq!(
            DeviceActionKind::ALL.map(|kind| kind.as_str()).as_slice(),
            DeviceActionKind::STORED
        );
    }
}
