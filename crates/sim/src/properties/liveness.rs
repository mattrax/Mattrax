//! Healing and liveness: after the faults stop and the timers run, every
//! "eventually" holds.

use crate::world::{ActionState, Failure, ServicesMode, World};

impl World {
    /// Liveness after healing.
    pub(crate) async fn converged(&mut self) -> Result<(), Failure> {
        for tenant in self.tenants.iter().filter(|tenant| tenant.live()) {
            for device in tenant
                .devices
                .iter()
                .filter(|device| !device.unenrolled && !device.abandoned)
            {
                if let Some(action) = device.actions.iter().find(|action| {
                    matches!(action.state, ActionState::Queued | ActionState::Delivered)
                }) {
                    return Err(Failure::new(
                        "no-convergence",
                        format!(
                            "action {} ({:?}) on device {} is still {:?} after healing",
                            action.id, action.kind, device.id, action.state
                        ),
                    ));
                }
            }
        }
        if self.config().services == ServicesMode::Off {
            let now = self.now_unix();
            if let Some(tenant) = self.tenants.iter().find(|tenant| {
                !tenant.purged
                    && tenant
                        .deleted_at
                        .is_some_and(|at| now - at > crate::lifecycle::RESTORE_WINDOW + 3600)
            }) {
                return Err(Failure::new(
                    "no-convergence",
                    format!(
                        "tenant {} is past its restore window but not purged",
                        tenant.id
                    ),
                ));
            }
        }
        self.converged_services().await?;
        self.converged_apple().await?;
        self.coverage.insert("healed");
        Ok(())
    }
}
