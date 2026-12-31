use std::marker::PhantomData;

use jiff::{SignedDuration, Timestamp};

use crate::table::{Row, Table};
use crate::{Cx, Kind, Machine, Next};

/// The generic poll machine: a shell polls, sleeps, and polls again until an
/// answer arrives or the deadline passes.
///
/// `Polling → Sleeping → Polling → …` until `Done` or `Failed`. The shell
/// performs each [`WaitEffect::Poll`] and [`WaitEffect::Sleep`], then feeds the
/// answer or a due timer back in.
pub struct Wait<T>(PhantomData<fn() -> T>);

/// Where a wait is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Kind)]
pub enum WaitState {
    /// A poll has been requested and its answer is awaited.
    Polling {
        /// The gap between polls.
        interval: SignedDuration,
        /// After this, a pending answer is a timeout.
        deadline: Timestamp,
    },
    /// Sleeping until `next_at`.
    Sleeping {
        /// The gap between polls.
        interval: SignedDuration,
        /// After this, a pending answer is a timeout.
        deadline: Timestamp,
        /// When the next poll is due.
        next_at: Timestamp,
    },
    /// The answer arrived.
    Done,
    /// The wait was refused or timed out.
    Failed,
}

/// The shell's inputs.
#[derive(Clone, Debug, PartialEq, Eq, Kind)]
pub enum WaitEvent<T> {
    /// Begins polling.
    Start {
        /// The gap between polls. Must be positive.
        interval: SignedDuration,
        /// The time after which a pending answer is a timeout.
        deadline: Timestamp,
    },
    /// A sleep finished.
    Due,
    /// The result of the last poll.
    Answer(Answer<T>),
}

/// What one poll found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer<T> {
    /// Not ready yet.
    Pending,
    /// Ready, with the outcome.
    Ready(T),
    /// The other side refused.
    Refused,
}

/// What the shell must do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WaitEffect<T> {
    /// Poll now.
    Poll,
    /// Sleep, then send [`WaitEvent::Due`].
    Sleep(SignedDuration),
    /// The outcome.
    Done(T),
    /// Why the wait ended without an outcome.
    Failed(WaitFailure),
}

/// Why a wait ended without an outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitFailure {
    /// The deadline passed.
    TimedOut,
    /// The other side refused.
    Refused,
}

/// Events that can't apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitError {
    /// The interval must be positive, or polling would spin.
    ZeroInterval,
    /// The event needs a started wait.
    NotStarted,
    /// The wait has started already.
    AlreadyStarted,
    /// The event doesn't fit the current phase.
    NotWaiting,
    /// The sleep ended before its time.
    TooEarly,
    /// The wait has ended.
    Finished,
}

impl<T> Wait<T> {
    /// Starts a wait embedded in another machine. A new wait always asks to
    /// poll first, so only its state is returned. The error says why it could
    /// not start.
    pub fn start(
        interval: SignedDuration,
        deadline: Timestamp,
        cx: &Cx<'_>,
    ) -> Result<WaitState, &'static str> {
        let next =
            Self::step(None, WaitEvent::Start { interval, deadline }, cx).map_err(|error| {
                match error {
                    WaitError::ZeroInterval => "poll interval must be positive",
                    _ => "polling was not started",
                }
            })?;
        let state = next.state.ok_or("polling did not start")?;
        match next.effects.into_iter().next() {
            Some(WaitEffect::Poll) => Ok(state),
            Some(_) => Err("polling did not ask to poll"),
            None => Err("polling produced no effect"),
        }
    }

    /// Advances a wait embedded in another machine, returning its new state
    /// and what the shell must do next. The error says why the event did not
    /// apply.
    pub fn advance(
        state: WaitState,
        event: WaitEvent<T>,
        cx: &Cx<'_>,
    ) -> Result<(WaitState, WaitEffect<T>), &'static str> {
        let next = Self::step(Some(&state), event, cx).map_err(|error| match error {
            WaitError::TooEarly => "poll timer fired too early",
            _ => "polling was not waiting",
        })?;
        let state = next.state.ok_or("polling ended")?;
        let effect = next
            .effects
            .into_iter()
            .next()
            .ok_or("polling produced no effect")?;
        Ok((state, effect))
    }
}

fn failed<T>(reason: WaitFailure) -> Next<Wait<T>> {
    Next::new(Some(WaitState::Failed), vec![WaitEffect::Failed(reason)])
}

impl<T> Machine for Wait<T> {
    type State = WaitState;
    type Event = WaitEvent<T>;
    type Effect = WaitEffect<T>;
    type Error = WaitError;

    fn step(
        state: Option<&WaitState>,
        event: WaitEvent<T>,
        cx: &Cx<'_>,
    ) -> Result<Next<Self>, WaitError> {
        let now = cx.now;
        match (state, event) {
            (None, WaitEvent::Start { interval, deadline }) => {
                if !interval.is_positive() {
                    return Err(WaitError::ZeroInterval);
                }
                Ok(Next::new(
                    Some(WaitState::Polling { interval, deadline }),
                    vec![WaitEffect::Poll],
                ))
            }
            (None, _) => Err(WaitError::NotStarted),
            (Some(WaitState::Done | WaitState::Failed), _) => Err(WaitError::Finished),
            (Some(_), WaitEvent::Start { .. }) => Err(WaitError::AlreadyStarted),
            (Some(WaitState::Polling { interval, deadline }), WaitEvent::Answer(answer)) => {
                match answer {
                    Answer::Ready(outcome) => Ok(Next::new(
                        Some(WaitState::Done),
                        vec![WaitEffect::Done(outcome)],
                    )),
                    Answer::Refused => Ok(failed(WaitFailure::Refused)),
                    Answer::Pending if now >= *deadline => Ok(failed(WaitFailure::TimedOut)),
                    Answer::Pending => match now.checked_add(*interval) {
                        Err(_) => Ok(failed(WaitFailure::TimedOut)),
                        Ok(next_at) => Ok(Next::new(
                            Some(WaitState::Sleeping {
                                interval: *interval,
                                deadline: *deadline,
                                next_at,
                            }),
                            vec![WaitEffect::Sleep(*interval)],
                        )),
                    },
                }
            }
            (
                Some(WaitState::Sleeping {
                    interval,
                    deadline,
                    next_at,
                }),
                WaitEvent::Due,
            ) => {
                if now < *next_at {
                    Err(WaitError::TooEarly)
                } else if now >= *deadline {
                    Ok(failed(WaitFailure::TimedOut))
                } else {
                    Ok(Next::new(
                        Some(WaitState::Polling {
                            interval: *interval,
                            deadline: *deadline,
                        }),
                        vec![WaitEffect::Poll],
                    ))
                }
            }
            _ => Err(WaitError::NotWaiting),
        }
    }
}

impl<T> Table for Wait<T> {
    const TRANSITIONS: &'static [Row] = &[
        Row::new("_", "Start", "Polling"),
        Row::new("Polling", "Answer", "Sleeping"),
        Row::new("Polling", "Answer", "Done"),
        Row::new("Polling", "Answer", "Failed"),
        Row::new("Sleeping", "Due", "Polling"),
        Row::new("Sleeping", "Due", "Failed"),
    ];
}
