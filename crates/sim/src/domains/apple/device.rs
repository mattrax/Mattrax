use mttx_depot::CommandState;
use mttx_domain::{DeviceActionKind, DeviceState};

use crate::tenant::model::{ActionModel, DeviceModel, Platform};

/// The device actions the simulated Apple devices are sent, in the order a
/// generated action picks them.
pub(super) const SIMULATED: [DeviceActionKind; 6] = [
    DeviceActionKind::Sync,
    DeviceActionKind::Lock,
    DeviceActionKind::Restart,
    DeviceActionKind::Shutdown,
    DeviceActionKind::Wipe,
    DeviceActionKind::Unenroll,
];

/// The MDM `RequestType` a device action is sent as, or `None` for a sync,
/// which is only a push, and for actions these devices are never asked for.
pub(super) fn request_type(kind: DeviceActionKind) -> Option<&'static str> {
    match kind {
        DeviceActionKind::Lock => Some("DeviceLock"),
        DeviceActionKind::Restart => Some("RestartDevice"),
        DeviceActionKind::Shutdown => Some("ShutDownDevice"),
        DeviceActionKind::Wipe => Some("EraseDevice"),
        DeviceActionKind::Unenroll => Some("RemoveProfile"),
        _ => None,
    }
}

/// Whether acknowledging it removes the device from management.
pub(super) fn terminating(kind: DeviceActionKind) -> bool {
    matches!(kind, DeviceActionKind::Wipe | DeviceActionKind::Unenroll)
}

impl DeviceModel {
    /// Moves the server's row to `state`, if the server holds one.
    pub(super) fn set_state(&mut self, state: DeviceState) {
        if let Some(server) = self.server.as_mut() {
            server.state = state;
        }
    }

    /// Whether the device has a pending action of `kind`.
    pub(super) fn pending(&self, kind: DeviceActionKind) -> bool {
        self.actions
            .iter()
            .any(|action| action.kind == kind && action.pending())
    }

    /// Whether the server should be pushing it: a push token, and a pending
    /// action or an unenroll in flight.
    pub(crate) fn due(&self) -> bool {
        let Platform::Apple(apple) = &self.platform else {
            return false;
        };
        apple.registered_push
            && matches!(
                self.state(),
                Some(DeviceState::Enrolling | DeviceState::Enrolled | DeviceState::Unenrolling)
            )
            && (self.state() == Some(DeviceState::Unenrolling)
                || self.actions.iter().any(ActionModel::pending))
    }

    /// Whether the certificate SCEP issued has expired. Nothing renews it, so
    /// the server refuses the device from then on.
    pub(crate) fn expired(&self, now: i64) -> bool {
        self.server.is_some()
            && matches!(&self.platform, Platform::Apple(apple) if apple.certificate.not_after() <= now)
    }

    /// Whether the server can still reach the device: it has a row, it hasn't
    /// left management, and its agent still works.
    pub(crate) fn reachable(&self, now: i64) -> bool {
        self.server.is_some()
            && !self.unenrolled()
            && !self.expired(now)
            && !matches!(&self.platform, Platform::Android(android) if android.abandoned)
    }

    /// The actions the server should accept for it now. The device reports
    /// itself as an iPhone.
    pub(super) fn available(&self, kind: DeviceActionKind) -> bool {
        match self.state() {
            Some(DeviceState::Enrolling) => kind == DeviceActionKind::Unenroll,
            Some(DeviceState::Enrolled) => match kind {
                DeviceActionKind::Sync
                | DeviceActionKind::Lock
                | DeviceActionKind::Wipe
                | DeviceActionKind::Unenroll => true,
                DeviceActionKind::Restart | DeviceActionKind::Shutdown => {
                    self.apple().supervised == Some(true)
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// The state an unenroll that errored or was cancelled returns to.
    pub(super) fn before_unenroll(&self) -> DeviceState {
        if self.apple().registered_push {
            DeviceState::Enrolled
        } else {
            DeviceState::Enrolling
        }
    }
}

/// Any message from a device the server holds completes its pending syncs.
pub(super) fn complete_syncs(device: &mut DeviceModel) {
    for action in &mut device.actions {
        if action.kind == DeviceActionKind::Sync && action.pending() {
            action.state = CommandState::Completed;
        }
    }
}
