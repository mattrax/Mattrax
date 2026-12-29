//! Shared lifecycle helpers for device records.

use crate::Error;
use crate::android::DeviceSyncUpdate;
use crate::device::{Device, Platform};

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
    /// States a command never leaves.
    pub const TERMINAL: &'static [Self] = &[Self::Completed, Self::Failed, Self::Cancelled];

    /// States a command can still move from.
    pub const ACTIVE: &'static [Self] = &[
        Self::Queued,
        Self::Delivered,
        Self::Deferred,
        Self::Acknowledged,
    ];

    pub fn is_terminal(self) -> bool {
        Self::TERMINAL.contains(&self)
    }
}

/// Apply the metadata fields carried by an Android device sync.
pub fn apply_sync_metadata(device: &mut Device, update: &DeviceSyncUpdate) -> Result<(), Error> {
    let Platform::Android(android) = &mut device.platform else {
        return Err(Error::data("sync metadata applies to Android devices only"));
    };
    android.facts = update.facts.clone();
    if let Some(token) = &update.status_token {
        android.last_status_token = Some(token.clone());
    }
    if let Some(statuses) = &update.statuses {
        android.statuses = statuses.clone();
    }
    android.last_error = update.last_error.clone();
    if let Some(token) = &update.manifest_token {
        device.manifest_token = Some(token.clone());
    }
    device.last_check_in_at = Some(update.now);
    Ok(())
}
