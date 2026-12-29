//! Interleaving concurrent work at its real `.await` points.
//!
//! A concurrent step runs several futures on the caller's executor. Whenever
//! more than one is ready to make progress, a [`Picker`] decides which runs
//! next, by the futures' labels. Recording the picks, and replaying them by
//! label, makes a race reproduce exactly.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll, Wake, Waker};

/// Decides which of several ready tasks runs next.
pub trait Picker {
    /// Returns an index into `ready`, the labels of the tasks that can run.
    ///
    /// # Errors
    ///
    /// Returns why no pick could be made, such as a replayed pick for other labels.
    fn pick(&mut self, ready: &[&str]) -> Result<usize, String>;
}

impl<P: Picker + ?Sized> Picker for Box<P> {
    fn pick(&mut self, ready: &[&str]) -> Result<usize, String> {
        (**self).pick(ready)
    }
}

/// The label a pick among `ready` is recorded under.
pub fn pick_label(ready: &[&str]) -> String {
    ready.join(" | ")
}

/// Always runs the first ready task.
#[derive(Clone, Copy, Debug, Default)]
pub struct FirstReady;

impl Picker for FirstReady {
    fn pick(&mut self, _ready: &[&str]) -> Result<usize, String> {
        Ok(0)
    }
}

/// Records every pick another picker makes.
#[derive(Debug)]
pub struct Recording<P> {
    inner: P,
    picks: Vec<(String, usize)>,
}

impl<P> Recording<P> {
    /// Records the picks of `inner`.
    pub fn new(inner: P) -> Self {
        Self {
            inner,
            picks: Vec::new(),
        }
    }

    /// The picks made so far, by label.
    pub fn take(&mut self) -> Vec<(String, usize)> {
        std::mem::take(&mut self.picks)
    }

    /// The picker being recorded.
    pub fn inner_mut(&mut self) -> &mut P {
        &mut self.inner
    }

    /// The picker being recorded, dropping the recording.
    pub fn into_inner(self) -> P {
        self.inner
    }
}

impl<P: Picker> Picker for Recording<P> {
    fn pick(&mut self, ready: &[&str]) -> Result<usize, String> {
        let index = self.inner.pick(ready)?;
        self.picks.push((pick_label(ready), index));
        Ok(index)
    }
}

/// Replays recorded picks in order. Each must be for the same ready labels,
/// or the replay fails and names the label. Picks past the end run the first
/// ready task.
#[derive(Debug, Default)]
pub struct Scripted {
    picks: std::collections::VecDeque<(String, usize)>,
}

impl Scripted {
    /// Replays `picks`.
    pub fn new(picks: Vec<(String, usize)>) -> Self {
        Self {
            picks: picks.into(),
        }
    }

    /// Whether every recorded pick was replayed.
    pub fn is_done(&self) -> bool {
        self.picks.is_empty()
    }
}

impl Picker for Scripted {
    fn pick(&mut self, ready: &[&str]) -> Result<usize, String> {
        let label = pick_label(ready);
        match self.picks.pop_front() {
            Some((recorded, index)) if recorded == label && index < ready.len() => Ok(index),
            Some((recorded, index)) => Err(format!(
                "recorded pick {index} among {recorded:?}, but {label:?} are ready"
            )),
            None => Ok(0),
        }
    }
}

struct Flag {
    ready: Arc<AtomicBool>,
    parent: Waker,
}

impl Wake for Flag {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.ready.store(true, Ordering::SeqCst);
        self.parent.wake_by_ref();
    }
}

type Task<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

struct Slot<'a, T> {
    label: String,
    future: Option<Task<'a, T>>,
    output: Option<T>,
    ready: Arc<AtomicBool>,
}

struct Interleave<'a, 'p, T> {
    slots: Vec<Slot<'a, T>>,
    picker: &'p mut dyn Picker,
}

impl<T> Unpin for Interleave<'_, '_, T> {}

impl<T> Future for Interleave<'_, '_, T> {
    type Output = Result<Vec<T>, String>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        loop {
            let ready: Vec<usize> = this
                .slots
                .iter()
                .enumerate()
                .filter(|(_, slot)| slot.future.is_some() && slot.ready.load(Ordering::SeqCst))
                .map(|(index, _)| index)
                .collect();
            if ready.is_empty() {
                if this.slots.iter().all(|slot| slot.future.is_none()) {
                    let outputs = this
                        .slots
                        .iter_mut()
                        .filter_map(|slot| slot.output.take())
                        .collect();
                    return Poll::Ready(Ok(outputs));
                }
                return Poll::Pending;
            }
            let chosen = if ready.len() == 1 {
                ready[0]
            } else {
                let labels: Vec<&str> = ready
                    .iter()
                    .map(|&index| this.slots[index].label.as_str())
                    .collect();
                match this.picker.pick(&labels) {
                    Ok(pick) if pick < ready.len() => ready[pick],
                    Ok(pick) => {
                        return Poll::Ready(Err(format!(
                            "picked {pick} among {} ready tasks",
                            ready.len()
                        )));
                    }
                    Err(reason) => return Poll::Ready(Err(reason)),
                }
            };
            let slot = &mut this.slots[chosen];
            slot.ready.store(false, Ordering::SeqCst);
            let waker = Waker::from(Arc::new(Flag {
                ready: Arc::clone(&slot.ready),
                parent: cx.waker().clone(),
            }));
            let mut child = Context::from_waker(&waker);
            if let Some(future) = slot.future.as_mut()
                && let Poll::Ready(output) = future.as_mut().poll(&mut child)
            {
                slot.output = Some(output);
                slot.future = None;
            }
        }
    }
}

/// Runs `tasks` together on the caller's executor and returns their outputs in
/// order. Whenever more than one can make progress, `picker` chooses which.
///
/// # Errors
///
/// Returns the picker's refusal, such as a replayed pick that doesn't match.
pub async fn interleave<'a, T>(
    tasks: Vec<(String, Task<'a, T>)>,
    picker: &mut dyn Picker,
) -> Result<Vec<T>, String> {
    let slots = tasks
        .into_iter()
        .map(|(label, future)| Slot {
            label,
            future: Some(future),
            output: None,
            ready: Arc::new(AtomicBool::new(true)),
        })
        .collect();
    Interleave { slots, picker }.await
}
