//! Sans-IO state machines.
//!
//! A flow with more than one stored state, or one that waits, is a [`Machine`].
//! `step` is pure: it reads no clock and no randomness beyond [`Cx`], and it
//! does no I/O. A shell loads state, calls [`run`], applies the
//! [`Transition`] to storage and runs its effects. Only [`run`] can build a
//! [`Transition`], so a stored change always came out of the machine's own
//! `step`.
//!
//! The legal moves of a machine are written once, in a [`transitions!`] table
//! next to its `step`. See `plans/refactor/14-state-machines.md`.

#![cfg_attr(not(test), warn(missing_docs))]

extern crate self as mttx_machine;

pub use mttx_machine_derive::{Kind, StoredState};
use time::OffsetDateTime;

pub mod check;
mod embed;
pub mod observe;
mod table;
mod transitions;
mod wait;

#[cfg(feature = "sim")]
pub mod sim;

pub use embed::{Embed, Embedded, embed};
pub use table::{Coverage, Row, Table, drive};
pub use wait::{Answer, Wait, WaitEffect, WaitError, WaitEvent, WaitFailure, WaitState};

/// The name of a machine's state or event variant, used by [`Table`] rows.
///
/// Derive it with `#[derive(Kind)]`. Absent states are named `_`.
pub trait Kind {
    /// The variant name.
    fn kind(&self) -> &'static str;
}

/// The name of an optional state: `_` for absence.
pub fn kind_of<S: Kind>(state: Option<&S>) -> &'static str {
    state.map_or("_", |state| state.kind())
}

/// A source of random bytes. Mirrors `mttx_domain::Entropy` so the domain
/// crate can supply it without this crate depending on it.
pub trait Entropy: Send + Sync {
    /// Fills `dst` with random bytes.
    fn fill_bytes(&self, dst: &mut [u8]);
}

/// What a machine may read besides its state and event.
pub struct Cx<'a> {
    /// The injected time for this step.
    pub now: OffsetDateTime,
    /// The injected randomness for this step.
    pub entropy: &'a dyn Entropy,
}

/// The rules of one flow.
///
/// `State` is the stored projection: an enum with one variant per state. `None`
/// on either side of a step means creation or deletion.
pub trait Machine: Sized {
    /// The stored projection.
    type State;
    /// Everything that can happen to the machine, including effect results and
    /// facts the shell read.
    type Event;
    /// Everything the machine asks the outside world to do.
    type Effect;
    /// Refusals. Each maps to one API error code at the edge.
    type Error;

    /// Decides the next state and effects. Pure.
    fn step(
        state: Option<&Self::State>,
        event: Self::Event,
        cx: &Cx<'_>,
    ) -> Result<Next<Self>, Self::Error>;
}

/// The result of a successful step.
pub struct Next<M: Machine> {
    /// The new state, or `None` for deletion.
    pub state: Option<M::State>,
    /// Effects to run after the state is committed.
    pub effects: Vec<M::Effect>,
}

impl<M: Machine> Next<M> {
    /// Builds a result.
    pub fn new(state: Option<M::State>, effects: Vec<M::Effect>) -> Self {
        Self { state, effects }
    }
}

/// A step that happened: the state it started from, the event's kind, and the
/// result. The fields are private and only [`run`] builds one.
pub struct Transition<M: Machine> {
    from: Option<M::State>,
    event: &'static str,
    next: Next<M>,
}

impl<M: Machine> Transition<M> {
    /// The state the step started from.
    pub fn from(&self) -> Option<&M::State> {
        self.from.as_ref()
    }

    /// The kind of the event that caused the step.
    pub fn event(&self) -> &'static str {
        self.event
    }

    /// The state the step produced.
    pub fn to(&self) -> Option<&M::State> {
        self.next.state.as_ref()
    }

    /// The effects to run after commit.
    pub fn effects(&self) -> &[M::Effect] {
        &self.next.effects
    }

    /// Splits into the starting state and the result. A shell writes
    /// `next.state` with compare-and-set against the `from` it loaded.
    pub fn into_parts(self) -> (Option<M::State>, Next<M>) {
        (self.from, self.next)
    }
}

/// Steps `M` from `state` on `event`. The only way to build a [`Transition`].
///
/// # Errors
///
/// Returns the machine's refusal. Nothing is recorded for a refused event.
pub fn run<M>(
    state: Option<&M::State>,
    event: M::Event,
    cx: &Cx<'_>,
) -> Result<Transition<M>, M::Error>
where
    M: Table,
    M::State: Clone + Kind,
    M::Event: Kind,
{
    let event_kind = event.kind();
    let from = state.cloned();
    let next = M::step(state, event, cx)?;
    observe::record::<M>(
        kind_of(from.as_ref()),
        event_kind,
        kind_of(next.state.as_ref()),
    );
    Ok(Transition {
        from,
        event: event_kind,
        next,
    })
}

#[cfg(test)]
mod tests;
