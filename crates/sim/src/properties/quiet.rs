//! No task outlives a step. The world drains the server's background work
//! (`ApiState::spawn`) and lets every replica's Cloud Services connection
//! settle, then counts the runtime's live tasks: anything left besides the
//! connections, such as a stream or timer nobody cancelled, fails the step as
//! `no-quiet`.

use crate::base::failure::Failure;
use crate::world::World;

impl World {
    /// Drains background work and checks that nothing else is still running.
    pub(crate) async fn quiet(&self) -> Result<(), Failure> {
        self.settle_connections().await;
        let connections = self
            .env
            .replicas
            .iter()
            .filter(|replica| !replica.connection.is_finished())
            .count();
        let alive = tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks();
        let clients = connections + usize::from(self.audit.polling());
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

    /// Runs background work and the replicas' connections until neither
    /// moves: every frame each side sent has been handled.
    pub(crate) async fn settle_connections(&self) {
        let mut still = 0;
        let mut last = None;
        while still < 4 {
            self.env.shared.background.settle().await;
            tokio::task::yield_now().await;
            let now = self.services.fake.cloud().settle_mark();
            if last == Some(now) {
                still += 1;
            } else {
                still = 0;
                last = Some(now);
            }
        }
    }
}
