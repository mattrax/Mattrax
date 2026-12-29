//! Healing and liveness: after the faults stop and the timers run, every
//! "eventually" holds.

use crate::domains::apple::AppleWorld;
use crate::domains::apple::{due, reachable};
use crate::domains::audit::AuditLedger;
use crate::domains::services::ServicesWorld;
use crate::state::Env;
use mttx_authz::{Server, Sweep, System};
use mttx_domain::audit::SystemTask;

use crate::domains::apple::REPUSH_SECONDS;
use crate::reply::Failure;

/// Liveness after healing: every action on a device the server can still
/// reach finished. Every Apple device with a due command was pushed within
/// the re-push interval, by the model's account and by the server's own
/// list of overdue pushes. No deleted tenant is past its restore window
/// unpurged.
pub(crate) async fn converged(
    env: &mut Env,
    services: &mut ServicesWorld,
    apple: &mut AppleWorld,
    audit: &mut AuditLedger,
) -> Result<(), Failure> {
    let now = env.shared.now_unix();
    let at = env.shared.clock.now();
    let sweep = mttx_authz::testing::mint::<Sweep, Server, System>(
        System {
            task: SystemTask::Sweep,
        },
        Server,
    );
    let overdue = env
        .shared
        .depot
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
    for tenant in env.tenants.iter().filter(|tenant| tenant.live()) {
        for device in tenant
            .devices
            .iter()
            .filter(|device| reachable(device, now))
        {
            if let Some(action) = device.actions.iter().find(|action| action.pending()) {
                return Err(Failure::new(
                    "no-convergence",
                    format!(
                        "action {} ({:?}) on device {:?} is still {:?} after healing",
                        action.id,
                        action.kind,
                        device.server.as_ref().map(|server| &server.id),
                        action.state
                    ),
                ));
            }
            if due(device) {
                let last = apple
                    .apns
                    .pushes(&device.platform.apple().push_token)
                    .last()
                    .copied();
                if last.is_none_or(|at| now - at > REPUSH_SECONDS) {
                    return Err(Failure::new(
                        "no-convergence",
                        format!(
                            "Apple device {:?} has a due command but was last pushed at {last:?} (now {now})",
                            device.server.as_ref().map(|server| &server.id)
                        ),
                    ));
                }
            }
        }
    }
    if let Some(tenant) = env
        .tenants
        .iter()
        .filter(|tenant| {
            !tenant.purged
                && tenant
                    .deleted_at
                    .is_some_and(|at| now - at > crate::run::config::RESTORE_WINDOW + 3600)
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
    services.converged_services(env).await?;
    audit.converged_audit(env).await?;
    env.observe.cover("healed");
    Ok(())
}
