use mttx_domain::Timestamp;
use mttx_machine::{Cx, Kind, Machine, Next, transitions};

use crate::machines::timestamp;

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
pub enum TenantState {
    Active,
    Deleted { at: Timestamp },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Kind)]
pub enum TenantPurgeOutcome {
    NoLink,
    LinkRevoked,
    Unlinked,
    Failed,
}

impl TenantPurgeOutcome {
    pub fn from_unlink(existed: bool, revoked: bool) -> Self {
        if !existed {
            Self::NoLink
        } else if revoked {
            Self::LinkRevoked
        } else {
            Self::Unlinked
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
pub enum Event {
    Delete,
    Restore,
    Purge { outcome: TenantPurgeOutcome },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    NotFound,
    NotDeleted,
    Expired,
    PurgeFailed,
}

pub struct Tenant;

transitions! {
    Tenant {
        _ : Delete => Active,
        Active : Delete => Deleted,
        Deleted : Restore => Active,
        Deleted : Purge => _,
    }
}

impl Machine for Tenant {
    type State = TenantState;
    type Event = Event;
    type Effect = Effect;
    type Error = Error;

    fn step(
        state: Option<&TenantState>,
        event: Event,
        cx: &Cx<'_>,
    ) -> Result<Next<Self>, Error> {
        let next = match (state, event) {
            (None, Event::Delete) => TenantState::Active,
            (Some(TenantState::Active), Event::Delete) => TenantState::Deleted {
                at: timestamp(cx.now),
            },
            (Some(TenantState::Deleted { at }), Event::Restore) => {
                let now = timestamp(cx.now);
                if now > at.add_days(30) {
                    return Err(Error::Expired);
                }
                TenantState::Active
            }
            (Some(TenantState::Deleted { .. }), Event::Purge { outcome }) => {
                if outcome == TenantPurgeOutcome::Failed {
                    return Err(Error::PurgeFailed);
                }
                return Ok(Next::new(None, Vec::new()));
            }
            (None, Event::Restore | Event::Purge { .. }) => return Err(Error::NotFound),
            (Some(TenantState::Active), Event::Restore) => return Err(Error::NotDeleted),
            (Some(TenantState::Active), Event::Purge { .. }) => return Err(Error::NotDeleted),
            (Some(TenantState::Deleted { .. }), Event::Delete) => return Err(Error::NotFound),
        };
        Ok(Next::new(Some(next), Vec::new()))
    }
}
