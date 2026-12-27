//! The seams a world gives the server: a virtual clock, seeded entropy and a
//! background queue the world drains. Outbound calls go to the fake IdP
//! (`idp.rs`), which refuses every other host.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use mttx_api_backend::state::Spawner;
use mttx_domain::{Clock, Entropy, Timestamp};
use time::OffsetDateTime;

/// 2026-01-01T00:00:00Z. Every world's clock starts here.
const EPOCH_UNIX_SECONDS: i64 = 1_767_225_600;

/// One step of SplitMix64. Good enough to spread seeds; not for secrets outside
/// the simulation.
pub(crate) fn splitmix(mut value: u64) -> u64 {
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

pub(crate) const GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;

/// The clock: a fixed epoch plus the paused runtime's elapsed time, so timers
/// and state time can't drift apart. It reads time through the trial's
/// runtime, so a read from outside it never sees the real clock.
#[derive(Debug)]
pub struct VirtualClock {
    runtime: tokio::runtime::Handle,
    started: tokio::time::Instant,
}

impl VirtualClock {
    /// A clock on the current (paused) runtime.
    pub fn new() -> Self {
        Self {
            runtime: tokio::runtime::Handle::current(),
            started: tokio::time::Instant::now(),
        }
    }
}

impl Clock for VirtualClock {
    fn now(&self) -> Timestamp {
        let epoch = OffsetDateTime::from_unix_timestamp(EPOCH_UNIX_SECONDS)
            .expect("the simulation epoch is a valid timestamp");
        let _runtime = self.runtime.enter();
        let elapsed = time::Duration::try_from(self.started.elapsed())
            .expect("simulated time fits in a time::Duration");
        Timestamp::from_offset_date_time(epoch + elapsed)
    }
}

/// Entropy drawn from one seed. Every world's draws happen in a fixed order on
/// one thread, so the same seed gives the same identifiers and secrets.
#[derive(Debug)]
pub struct SimEntropy {
    state: AtomicU64,
}

impl SimEntropy {
    pub fn new(seed: u64) -> Self {
        Self {
            state: AtomicU64::new(seed),
        }
    }
}

impl Entropy for SimEntropy {
    fn fill_bytes(&self, dst: &mut [u8]) {
        for chunk in dst.chunks_mut(8) {
            let word = splitmix(
                self.state
                    .fetch_add(GAMMA, Ordering::Relaxed)
                    .wrapping_add(GAMMA),
            );
            chunk.copy_from_slice(&word.to_le_bytes()[..chunk.len()]);
        }
    }
}

/// A task the server asked to run after its request.
pub type Task = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// Collects [`ApiState::spawn`](mttx_api_backend::state::ApiState::spawn) work.
/// The world drains it after every step, so no background work outlives a step.
#[derive(Default)]
#[expect(
    clippy::disallowed_types,
    reason = "the queue is locked only to push or take tasks, never across an await"
)]
pub struct Background {
    tasks: Mutex<Vec<Task>>,
}

impl Spawner for Background {
    fn spawn(&self, task: Task) {
        self.tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(task);
    }
}

impl Background {
    /// Runs queued work, and any work it queues, until none is left.
    pub async fn settle(&self) {
        loop {
            let tasks =
                std::mem::take(&mut *self.tasks.lock().unwrap_or_else(PoisonError::into_inner));
            if tasks.is_empty() {
                return;
            }
            for task in tasks {
                task.await;
            }
        }
    }
}
