use mttx_domain::Timestamp;
use mttx_machine::{Cx, Kind, Machine, Next, transitions};

use crate::machines::timestamp;

/// Days a deleted tenant can be restored, and how long before a purge is due.
pub const RESTORE_WINDOW_DAYS: i64 = 30;

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
pub enum TenantState {
    Active,
    Deleted { at: Timestamp },
    Purging { at: Timestamp },
}

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
pub enum Event {
    Delete,
    Restore,
    BeginPurge,
    FinishPurge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    NotFound,
    NotDeleted,
    /// The restore window has passed, or a purge has begun.
    Expired,
    /// The purge is not due: the restore window has not passed, or no purge has begun.
    NotDue,
}

pub struct Tenant;

transitions! {
    Tenant {
        _ : Delete => Active,
        Active : Delete => Deleted,
        Deleted : Restore => Active,
        Deleted : BeginPurge => Purging,
        Purging : BeginPurge => Purging,
        Purging : FinishPurge => _,
    }
}

impl Machine for Tenant {
    type State = TenantState;
    type Event = Event;
    type Effect = Effect;
    type Error = Error;

    fn step(state: Option<&TenantState>, event: Event, cx: &Cx<'_>) -> Result<Next<Self>, Error> {
        let now = timestamp(cx.now);
        let next = match (state, event) {
            (None, Event::Delete) => TenantState::Active,
            (Some(TenantState::Active), Event::Delete) => TenantState::Deleted { at: now },
            (Some(TenantState::Deleted { at }), Event::Restore) => {
                if now > at.add_days(RESTORE_WINDOW_DAYS) {
                    return Err(Error::Expired);
                }
                TenantState::Active
            }
            (Some(TenantState::Deleted { at }), Event::BeginPurge) => {
                if now < at.add_days(RESTORE_WINDOW_DAYS) {
                    return Err(Error::NotDue);
                }
                TenantState::Purging { at: *at }
            }
            (Some(TenantState::Purging { at }), Event::BeginPurge) => {
                TenantState::Purging { at: *at }
            }
            (Some(TenantState::Purging { .. }), Event::FinishPurge) => {
                return Ok(Next::new(None, Vec::new()));
            }
            (Some(TenantState::Purging { .. }), Event::Restore) => return Err(Error::Expired),
            (None, Event::Restore | Event::BeginPurge | Event::FinishPurge) => {
                return Err(Error::NotFound);
            }
            (Some(TenantState::Deleted { .. } | TenantState::Purging { .. }), Event::Delete) => {
                return Err(Error::NotFound);
            }
            (
                Some(TenantState::Active),
                Event::Restore | Event::BeginPurge | Event::FinishPurge,
            ) => {
                return Err(Error::NotDeleted);
            }
            (Some(TenantState::Deleted { .. }), Event::FinishPurge) => {
                return Err(Error::NotDue);
            }
        };
        Ok(Next::new(Some(next), Vec::new()))
    }
}
