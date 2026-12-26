//! Shared lifecycle helpers for device records.

use crate::android::{DeviceRecord, DeviceSyncUpdate};

/// The lifecycle state of a device action row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, mttx_machine::StoredState)]
pub enum CommandState {
    Queued,
    Delivered,
    /// The device answered NotNow and is waiting to be sent the command again.
    Deferred,
    Acknowledged,
    Completed,
    Failed,
    Cancelled,
}

impl CommandState {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }

    pub fn is_active(self) -> bool {
        !self.is_terminal()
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
