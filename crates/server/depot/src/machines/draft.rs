//! The lifecycle of a deployment created as a draft: uploaded to, then committed or expired.

use mttx_domain::Timestamp;
use mttx_machine::{Cx, Kind, Machine, Next, transitions};

use crate::machines::timestamp;

/// Seconds a draft can be committed for, counted from its creation.
pub const DRAFT_LIFETIME_SECONDS: i64 = 24 * 60 * 60;

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
pub enum DraftState {
    /// Not yet committed. `compiled` is false until the configuration is compiled against its files.
    Draft {
        created_at: Timestamp,
        compiled: bool,
    },
    Committed {
        at: Timestamp,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
pub enum Event {
    Create { compiled: bool },
    Compile,
    Commit,
    Expire,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    AlreadyExists,
    NotFound,
    /// The deployment is committed, so it can't be compiled, committed or expired.
    AlreadyCommitted,
    /// The configuration hasn't been compiled against its files yet.
    NotCompiled,
    /// The draft's lifetime has passed.
    Expired,
    /// The draft's lifetime has not passed yet.
    NotDue,
}

pub struct DraftLifecycle;

transitions! {
    DraftLifecycle {
        _ : Create => Draft,
        Draft : Compile => Draft,
        Draft : Commit => Committed,
        Draft : Expire => _,
    }
}

impl Machine for DraftLifecycle {
    type State = DraftState;
    type Event = Event;
    type Effect = Effect;
    type Error = Error;

    fn step(state: Option<&DraftState>, event: Event, cx: &Cx<'_>) -> Result<Next<Self>, Error> {
        let now = timestamp(cx.now);
        let next = match (state.cloned(), event) {
            (None, Event::Create { compiled }) => DraftState::Draft {
                created_at: now,
                compiled,
            },
            (Some(_), Event::Create { .. }) => return Err(Error::AlreadyExists),
            (None, _) => return Err(Error::NotFound),
            (Some(DraftState::Committed { .. }), _) => return Err(Error::AlreadyCommitted),
            (Some(DraftState::Draft { created_at, .. }), Event::Expire) => {
                if now < created_at.add_seconds(DRAFT_LIFETIME_SECONDS) {
                    return Err(Error::NotDue);
                }
                return Ok(Next::new(None, Vec::new()));
            }
            (Some(DraftState::Draft { created_at, .. }), _)
                if now >= created_at.add_seconds(DRAFT_LIFETIME_SECONDS) =>
            {
                return Err(Error::Expired);
            }
            (Some(DraftState::Draft { created_at, .. }), Event::Compile) => DraftState::Draft {
                created_at,
                compiled: true,
            },
            (
                Some(DraftState::Draft {
                    compiled: false, ..
                }),
                Event::Commit,
            ) => {
                return Err(Error::NotCompiled);
            }
            (Some(DraftState::Draft { .. }), Event::Commit) => DraftState::Committed { at: now },
        };
        Ok(Next::new(Some(next), Vec::new()))
    }
}
