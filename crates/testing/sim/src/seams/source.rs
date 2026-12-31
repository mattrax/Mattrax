//! The seams a world gives the server: a virtual clock, seeded entropy and a
//! background queue the world drains. Outbound calls go to the fake IdP
//! (`idp.rs`), which refuses every other host.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use jiff::Timestamp as JiffTimestamp;
use mttx_api_backend::state::Spawner;
use mttx_domain::{Clock, Entropy, Timestamp};

/// 2026-01-01T00:00:00Z. Every world's clock starts here.
const EPOCH_UNIX_SECONDS: i64 = 1_767_225_600;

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
        let epoch = JiffTimestamp::from_second(EPOCH_UNIX_SECONDS)
            .expect("the simulation epoch is a valid timestamp");
        let _runtime = self.runtime.enter();
        let elapsed = jiff::SignedDuration::try_from(self.started.elapsed())
            .expect("simulated time fits in a jiff::SignedDuration");
        Timestamp::from_jiff(epoch + elapsed)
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
            let word = Prng::mix(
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

/// A small deterministic generator for choosing actions.
#[derive(Debug)]
pub struct Prng(u64);

impl Prng {
    /// One step of SplitMix64. Good enough to spread seeds; not for secrets outside
    /// the simulation.
    pub(crate) fn mix(mut value: u64) -> u64 {
        value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        value ^ (value >> 31)
    }

    pub fn new(seed: u64) -> Self {
        Self(Prng::mix(seed ^ 0xA5A5_5A5A_1234_5678))
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(GAMMA);
        Prng::mix(self.0)
    }

    /// A number in `0..n`. `n` must be positive.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    /// True with probability `percent` / 100.
    pub fn chance(&mut self, percent: u64) -> bool {
        self.next_u64() % 100 < percent
    }

    pub fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}
