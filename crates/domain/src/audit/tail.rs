//! The pure rules of a tailing client: where each poll reads from, and which events a
//! connection hasn't delivered yet. The audit stream and the simulator's tail client both use
//! them, so the window the stream relies on is the one the simulator checks.

use std::collections::BTreeSet;

use crate::{AuditEventId, Timestamp};

use super::AuditEvent;

/// How far before the last poll each poll reads again. An event committed just after a poll ran
/// is read by the next one, as long as its time falls inside this window.
pub const OVERLAP_SECONDS: i64 = 10;

/// Where the next poll reads from, given when the last one ran.
pub fn poll_from(last_poll: Timestamp) -> Timestamp {
    last_poll.add_seconds(-OVERLAP_SECONDS)
}

/// The events a connection hasn't delivered yet, in the order they were read. Each event is
/// delivered once per connection, however many polls read it.
pub fn undelivered(
    delivered: &mut BTreeSet<AuditEventId>,
    events: Vec<AuditEvent>,
) -> Vec<AuditEvent> {
    events
        .into_iter()
        .filter(|event| delivered.insert(event.id.clone()))
        .collect()
}
