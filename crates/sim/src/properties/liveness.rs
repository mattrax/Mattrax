//! Healing and liveness: after the faults stop and the timers run, every
//! "eventually" holds.

use mttx_authz::{Server, Sweep, System};
use mttx_domain::audit::SystemTask;

use crate::apple::REPUSH_SECONDS;
use crate::base::failure::Failure;
use crate::world::World;

impl World {
    /// Liveness after healing: every action on a device the server can still
    /// reach finished. Every Apple device with a due command was pushed within
    /// the re-push interval, by the model's account and by the server's own
    /// list of overdue pushes. No deleted tenant is past its restore window
    /// unpurged.
    pub(crate) async fn converged(&mut self) -> Result<(), Failure> {
        let now = self.env.now_unix();
        let at = self.env.clock().now();
        let sweep = mttx_authz::testing::mint::<Sweep, Server, System>(
            System {
                task: SystemTask::Sweep,
            },
            Server,
        );
        let overdue = self
            .env
            .depot()
            .apple_push_due(&sweep, at.add_seconds(-REPUSH_SECONDS), 100)
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?;
        if let Some((tenant, device)) = overdue.first() {
            return Err(Failure::new(
                "no-convergence",
                format!(
                    "Apple device {} in {tenant} is due a push and was last woken at {:?} (now {now})",
                    device.id,
                    device.apple().and_then(|apple| apple.last_woken_at)
                ),
            ));
        }
        for tenant in self.env.tenants_where(|tenant| tenant.live()) {
            for device in tenant.devices.iter().filter(|device| device.reachable(now)) {
                if let Some(action) = device.actions.iter().find(|action| action.pending()) {
                    return Err(Failure::new(
                        "no-convergence",
                        format!(
                            "action {} ({:?}) on device {:?} is still {:?} after healing",
                            action.id,
                            action.kind,
                            device.server().map(|server| &server.id),
                            action.state
                        ),
                    ));
                }
                if device.due() {
                    let last = self
                        .apple
                        .apns
                        .pushes(&device.apple().push_token)
                        .last()
                        .copied();
                    if last.is_none_or(|at| now - at > REPUSH_SECONDS) {
                        return Err(Failure::new(
                            "no-convergence",
                            format!(
                                "Apple device {:?} has a due command but was last pushed at {last:?} (now {now})",
                                device.server().map(|server| &server.id)
                            ),
                        ));
                    }
                }
            }
        }
        if let Some(tenant) = self
            .env
            .tenants_where(|tenant| {
                !tenant.purged
                    && tenant
                        .deleted_at
                        .is_some_and(|at| now - at > crate::lifecycle::RESTORE_WINDOW + 3600)
            })
            .next()
        {
            return Err(Failure::new(
                "no-convergence",
                format!(
                    "tenant {} is past its restore window but not purged",
                    tenant.id
                ),
            ));
        }
        self.services.converged_services(&mut self.env).await?;
        self.audit.converged_audit(&mut self.env).await?;
        self.env.cover("healed");
        Ok(())
    }
}
