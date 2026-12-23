//! No task outlives a step. The world drains the server's background work
//! (`ApiState::spawn`), then counts the runtime's live tasks: anything left,
//! such as a stream or timer nobody cancelled, fails the step as `no-quiet`.

use crate::world::{Failure, World};

impl World {
    /// Drains background work and checks that nothing else is still running.
    pub(crate) async fn quiet(&self) -> Result<(), Failure> {
        self.shared.background.settle().await;
        let alive = tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks();
        if alive == 0 {
            Ok(())
        } else {
            Err(Failure::new(
                "no-quiet",
                format!("{alive} tasks are still alive after the step settled"),
            ))
        }
    }
}
