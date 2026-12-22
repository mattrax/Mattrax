//! Pure state transitions for the Android device and command lifecycle.
//!
//! Keeping the rules here means the SQLite and MySQL depots share one
//! executable specification. The backends only persist the result of a
//! transition; they do not decide whether a transition is legal.

use android_dm_protocol::CommandOutcome;

use crate::android::{DeviceRecord, DeviceSyncUpdate};

/// The lifecycle state of a device command row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandState {
    Queued,
    Delivered,
    Acknowledged,
    Completed,
    Failed,
    Cancelled,
}

impl CommandState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Delivered => "delivered",
            Self::Acknowledged => "acknowledged",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "queued" => Some(Self::Queued),
            "delivered" => Some(Self::Delivered),
            "acknowledged" => Some(Self::Acknowledged),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    /// Terminal states cannot be changed by a late device acknowledgement.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }

    /// A queued command is the only state the server still delivers.
    pub fn is_queued(self) -> bool {
        self == Self::Queued
    }

    /// Whether a command is still outstanding for queueing duplicate checks.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Queued | Self::Delivered)
    }

    /// The next state after the device fetched the command.
    pub fn delivered(self) -> Option<Self> {
        (self == Self::Queued).then_some(Self::Delivered)
    }

    /// The next state after a device acknowledgement, or `None` when the
    /// acknowledgement is stale or idempotent and must not write the row.
    pub fn acknowledged(self, outcome: CommandOutcome) -> Option<Self> {
        if self.is_terminal() {
            return None;
        }
        match outcome {
            CommandOutcome::Received => match self {
                Self::Queued | Self::Delivered => Some(Self::Acknowledged),
                Self::Acknowledged | Self::Completed | Self::Failed | Self::Cancelled => None,
            },
            CommandOutcome::Completed => match self {
                Self::Completed => None,
                _ => Some(Self::Completed),
            },
            CommandOutcome::Failed | CommandOutcome::Unsupported => match self {
                Self::Failed => None,
                _ => Some(Self::Failed),
            },
        }
    }
}

/// Apply the metadata fields carried by a device sync.
pub fn apply_sync_metadata(device: &mut DeviceRecord, update: &DeviceSyncUpdate) {
    device.facts = update.facts.clone();
    if let Some(token) = &update.manifest_token {
        device.manifest_token = Some(token.clone());
    }
    if let Some(token) = &update.status_token {
        device.last_status_token = Some(token.clone());
    }
    if let Some(statuses) = &update.statuses {
        device.statuses = statuses.clone();
    }
    device.last_error = update.last_error.clone();
    device.last_check_in_at = Some(update.now);
}

#[cfg(test)]
mod tests {
    use super::*;
    use android_dm_policy::ManagementMode;
    use android_dm_protocol::{CertificateId, DeviceId};
    use mttx_domain::{TenantId, Timestamp};

    #[test]
    fn command_state_machine_is_exhaustive_and_terminal_is_absorbing() {
        let states = [
            CommandState::Queued,
            CommandState::Delivered,
            CommandState::Acknowledged,
            CommandState::Completed,
            CommandState::Failed,
            CommandState::Cancelled,
        ];
        for state in states {
            assert_eq!(CommandState::parse(state.as_str()), Some(state));
            assert_eq!(
                state.delivered(),
                (state == CommandState::Queued).then_some(CommandState::Delivered)
            );
            if state.is_terminal() {
                for outcome in [
                    CommandOutcome::Received,
                    CommandOutcome::Completed,
                    CommandOutcome::Failed,
                    CommandOutcome::Unsupported,
                ] {
                    assert_eq!(
                        state.acknowledged(outcome),
                        None,
                        "terminal {state:?} accepted {outcome:?}"
                    );
                }
            } else {
                assert_eq!(
                    state.acknowledged(CommandOutcome::Completed),
                    Some(CommandState::Completed)
                );
                assert_eq!(
                    state.acknowledged(CommandOutcome::Failed),
                    Some(CommandState::Failed)
                );
                assert_eq!(
                    state.acknowledged(CommandOutcome::Unsupported),
                    Some(CommandState::Failed)
                );
            }
        }
        assert_eq!(
            CommandState::Queued.acknowledged(CommandOutcome::Received),
            Some(CommandState::Acknowledged)
        );
        assert_eq!(
            CommandState::Delivered.acknowledged(CommandOutcome::Received),
            Some(CommandState::Acknowledged)
        );
        assert_eq!(
            CommandState::Acknowledged.acknowledged(CommandOutcome::Received),
            None
        );
        assert_eq!(
            CommandState::Completed.acknowledged(CommandOutcome::Completed),
            None
        );
        assert_eq!(
            CommandState::Failed.acknowledged(CommandOutcome::Failed),
            None
        );
    }
}
