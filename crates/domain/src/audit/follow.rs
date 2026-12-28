//! Following the audit log: which events a live stream has delivered, and where its next read starts.
//!
//! Pure. A stream hands each page the depot returns to [`Follow::accept`], in ascending `(at, id)` order,
//! and reads from [`Follow::read_from`] next. Each read starts [`OVERLAP_SECONDS`] behind the newest event the
//! stream delivered, so an event committed late, with a time just before that event, still reaches it. Events
//! already delivered are remembered only while a read can return them again.

use std::collections::BTreeMap;

use super::AuditEvent;
use crate::{AuditEventId, Timestamp};

/// How far behind the newest delivered event each read starts, in seconds.
pub const OVERLAP_SECONDS: i64 = 10;

/// What one stream has delivered, and where its next read starts.
#[derive(Clone, Debug)]
pub struct Follow {
    /// Events that happened before this are history, not tail, and are never delivered. A resumed stream has none.
    floor: Option<Timestamp>,
    /// The position a resumed stream starts after. Events at or before it were delivered before the resume.
    after: Option<(Timestamp, AuditEventId)>,
    /// Delivered events that a later read may return again, with the time each happened.
    delivered: BTreeMap<AuditEventId, Timestamp>,
    /// The newest event time delivered, or the start when none has been.
    horizon: Timestamp,
    /// Where the next read starts.
    next: Timestamp,
}

/// Where a stream starts reading.
#[derive(Clone, Copy, Debug)]
pub enum Start<'a> {
    /// A new stream, which delivers what happens from now on.
    Now,
    /// A resumed stream whose last event was found: it delivers what sorts after that event.
    After(&'a AuditEvent),
    /// A resumed stream whose last event is unknown, such as one past retention. It starts ten seconds back
    /// so that nothing in the gap is lost.
    Unknown,
}

impl Follow {
    /// The stream that `start` describes, begun at `now`.
    pub fn start(now: Timestamp, start: Start<'_>) -> Self {
        match start {
            Start::Now => Self::from(now),
            Start::After(event) => Self::after(event),
            Start::Unknown => Self::from(now.add_seconds(-OVERLAP_SECONDS)),
        }
    }

    fn from(start: Timestamp) -> Self {
        Self {
            floor: Some(start),
            after: None,
            delivered: BTreeMap::new(),
            horizon: start,
            next: start.add_seconds(-OVERLAP_SECONDS),
        }
    }

    fn after(event: &AuditEvent) -> Self {
        Self {
            floor: None,
            after: Some((event.at, event.id.clone())),
            delivered: BTreeMap::new(),
            horizon: event.at,
            next: event.at.add_seconds(-OVERLAP_SECONDS),
        }
    }

    /// The time the next read starts from. Reads return events at or after it, and it never moves back,
    /// so a delivered event that was forgotten can't be read again.
    pub fn read_from(&self) -> Timestamp {
        self.next
    }

    /// Takes one page the depot returned, in ascending `(at, id)` order. `full` is whether the page reached its
    /// limit, in which case the next read starts at the page's last event instead, so a long burst is read through.
    /// Returns the events this stream delivers, in order.
    pub fn accept(&mut self, page: &[AuditEvent], full: bool) -> Vec<AuditEvent> {
        let mut fresh = Vec::new();
        for event in page {
            if self.delivered.contains_key(&event.id) || self.is_before_start(event) {
                continue;
            }
            self.delivered.insert(event.id.clone(), event.at);
            self.horizon = self.horizon.max(event.at);
            fresh.push(event.clone());
        }
        let behind = match page.last() {
            Some(last) if full => last.at,
            _ => self.horizon.add_seconds(-OVERLAP_SECONDS),
        };
        self.next = self.next.max(behind);
        let from = self.next;
        self.delivered.retain(|_, at| *at >= from);
        fresh
    }

    fn is_before_start(&self, event: &AuditEvent) -> bool {
        if self.floor.is_some_and(|floor| event.at < floor) {
            return true;
        }
        self.after
            .as_ref()
            .is_some_and(|(at, id)| (event.at, &event.id) <= (*at, id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TenantId;
    use crate::audit::{AuditActor, AuditData, Outcome, SystemTask};

    const BASE: i64 = 1_800_000_000;
    const PAGE: usize = 3;

    fn event(index: usize) -> AuditEvent {
        let at = Timestamp::from_unix_timestamp(BASE + index as i64).expect("in range");
        AuditEvent::new(
            AuditEventId::from_label(&format!("event-{index}")),
            TenantId::from_label("tenant"),
            at,
            AuditActor::System {
                task: SystemTask::Sweep,
            },
            None,
            Outcome::Success,
            AuditData::AuthSessionUsed {},
        )
    }

    /// Reads a log the way the depot does: the events at or after `from`, in order, up to `PAGE`.
    fn read(log: &[AuditEvent], from: Timestamp) -> (Vec<AuditEvent>, bool) {
        let mut page: Vec<AuditEvent> = log
            .iter()
            .filter(|event| event.at >= from)
            .cloned()
            .collect();
        page.sort_by(|a, b| (a.at, &a.id).cmp(&(b.at, &b.id)));
        let full = page.len() >= PAGE;
        page.truncate(PAGE);
        (page, full)
    }

    /// Reads until a read brings nothing new and isn't full, and returns everything delivered.
    fn drain(follow: &mut Follow, log: &[AuditEvent]) -> Vec<AuditEvent> {
        let mut delivered = Vec::new();
        loop {
            let (page, full) = read(log, follow.read_from());
            let fresh = follow.accept(&page, full);
            let done = !full && fresh.is_empty();
            delivered.extend(fresh);
            if done {
                return delivered;
            }
        }
    }

    #[tear_pbt::test]
    fn no_event_is_delivered_twice(count: u8, resume_at: u8) {
        let log: Vec<AuditEvent> = (0..usize::from(count % 24)).map(event).collect();
        let now = Timestamp::from_unix_timestamp(BASE).expect("in range");
        let start = match log.get(usize::from(resume_at) % (log.len() + 1)) {
            Some(resumed) => Start::After(resumed),
            None => Start::Now,
        };
        let mut follow = Follow::start(now, start);
        let delivered = drain(&mut follow, &log);
        let mut ids: Vec<&AuditEventId> = delivered.iter().map(|event| &event.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), delivered.len());
    }

    #[tear_pbt::test]
    fn a_stream_from_the_start_delivers_every_later_event_once(count: u8) {
        let log: Vec<AuditEvent> = (0..usize::from(count % 24)).map(event).collect();
        let now = Timestamp::from_unix_timestamp(BASE).expect("in range");
        let mut follow = Follow::start(now, Start::Now);
        let delivered = drain(&mut follow, &log);
        assert_eq!(delivered, log);
    }
}
