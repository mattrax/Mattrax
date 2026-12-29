//! Faults the world injects at the effect boundary: a crash right after a
//! request's k-th commit, and the scheduler that interleaves a concurrent
//! step's work at its real `.await` points.
#![expect(
    clippy::disallowed_types,
    reason = "the gate's lock guards plain data and is never held across an await"
)]

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Mutex, MutexGuard, PoisonError};

use mttx_machine::sim::{FirstReady, Picker, Recording, interleave};
use mttx_sql::sqlite::CommitGate;

use crate::base::failure::Failure;

#[derive(Debug, Default)]
struct GateState {
    crash_after: Option<u32>,
    commits: u32,
    crashed: bool,
}

/// Counts the depot's commits during a delivery and, once armed, stops every
/// later statement after the k-th: the server process died right after it
/// committed, before it could answer or run its effects.
#[derive(Debug, Default)]
pub struct CrashGate {
    state: Mutex<GateState>,
}

/// What happened while a gate was armed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GateReport {
    pub commits: u32,
    pub crashed: bool,
}

impl CrashGate {
    fn state(&self) -> MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts counting commits, crashing after the `crash_after`-th.
    pub fn arm(&self, crash_after: Option<u32>) {
        *self.state() = GateState {
            crash_after,
            commits: 0,
            crashed: false,
        };
    }

    /// Stops counting and lets statements through again: the process restarted.
    pub fn disarm(&self) -> GateReport {
        let mut state = self.state();
        let report = GateReport {
            commits: state.commits,
            crashed: state.crashed,
        };
        *state = GateState::default();
        report
    }
}

impl CommitGate for CrashGate {
    fn admit(&self) -> Result<(), String> {
        if self.state().crashed {
            Err("the server crashed after a commit".to_owned())
        } else {
            Ok(())
        }
    }

    fn committed(&self) {
        let mut state = self.state();
        state.commits += 1;
        if state.crash_after == Some(state.commits) {
            state.crashed = true;
        }
    }
}

/// A boxed task of a concurrent step.
pub type Task<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// Interleaves a concurrent step's tasks with the world's picker and records
/// every pick by label, so the trace replays the race.
pub struct Sched {
    picker: Cell<Option<Box<dyn Picker>>>,
    log: RefCell<Vec<(String, usize)>>,
}

impl Default for Sched {
    fn default() -> Self {
        Self {
            picker: Cell::new(Some(Box::new(FirstReady))),
            log: RefCell::new(Vec::new()),
        }
    }
}

impl Sched {
    /// Picks with `picker` from now on.
    pub fn set(&self, picker: Box<dyn Picker>) {
        self.picker.set(Some(picker));
    }

    /// Runs `tasks` together. Whenever more than one can make progress, the
    /// picker chooses, by the tasks' labels.
    pub async fn run<'a, T>(&self, tasks: Vec<(String, Task<'a, T>)>) -> Result<Vec<T>, Failure> {
        let picker = self
            .picker
            .take()
            .unwrap_or_else(|| Box::new(FirstReady) as Box<dyn Picker>);
        let mut recording = Recording::new(picker);
        let result = interleave(tasks, &mut recording).await;
        self.log.borrow_mut().extend(recording.take());
        self.picker.set(Some(recording.into_inner()));
        result.map_err(|reason| Failure::new("scheduler", reason))
    }

    /// The picks made since the last call.
    pub fn take_log(&self) -> Vec<(String, usize)> {
        std::mem::take(&mut *self.log.borrow_mut())
    }
}
