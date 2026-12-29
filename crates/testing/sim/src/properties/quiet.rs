//! No task outlives a step. The world drains the server's background work
//! (`ApiState::spawn`) and lets every replica's Cloud Services connection
//! settle, then counts the runtime's live tasks: anything left besides the
//! connections, such as a stream or timer nobody cancelled, fails the step as
//! `no-quiet`.

use crate::domains::audit::AuditLedger;
use crate::domains::services::ServicesWorld;
use crate::reply::Failure;
use crate::state::Env;

/// Drains background work and checks that nothing else is still running.
pub(crate) async fn quiet(
    env: &Env,
    services: &ServicesWorld,
    audit: &AuditLedger,
) -> Result<(), Failure> {
    env.requests()
        .settle_connections(&services.fake_handle())
        .await;
    let connections = env
        .replicas
        .iter()
        .filter(|replica| !replica.connection.is_finished())
        .count();
    let alive = tokio::runtime::Handle::current()
        .metrics()
        .num_alive_tasks();
    let clients = connections + usize::from(audit.polling());
    if alive == clients {
        Ok(())
    } else {
        Err(Failure::new(
            "no-quiet",
            format!(
                "{} tasks are still alive after the step settled, besides {clients} clients",
                alive.saturating_sub(connections)
            ),
        ))
    }
}
