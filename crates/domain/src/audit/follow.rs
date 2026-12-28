//! Following the audit log: which events a live stream has delivered, and where its next read starts.
//!
//! Pure. A stream reads the log in passes. A pass reads every event at or after its start, in ascending
//! `(at, id)` order, one page at a time: a page that reaches the page size leaves the pass unfinished, and the
//! next page starts after its last event, so a burst of any size is read through in full. A pass that ends on a
//! short page is complete. The next pass starts [`OVERLAP_SECONDS`] behind the newest event the stream delivered,
//! so an event committed late, with a time just before that event, still reaches it. Delivered events are
//! remembered only while a later pass can return them again.

use std::collections::BTreeMap;

use super::AuditEvent;
use crate::{AuditEventId, Timestamp};

/// How far behind the newest delivered event each pass starts, in seconds.
pub const OVERLAP_SECONDS: i64 = 10;

/// What one stream has delivered, and where its next read starts.
#[derive(Clone, Debug)]
pub struct Follow {
    /// Events that happened before this are history, not tail, and are never delivered. A resumed stream has none.
    floor: Option<Timestamp>,
    /// The position a resumed stream starts after. Events at or before it were delivered before the resume.
    after: Option<(Timestamp, AuditEventId)>,
    /// Delivered events that a later pass may return again, with the time each happened.
    delivered: BTreeMap<AuditEventId, Timestamp>,
    /// The newest event time delivered, or the start when none has been.
    horizon: Timestamp,
    /// Where the current pass reads from. It moves forward only when a pass completes.
    from: Timestamp,
    /// The last event the current pass read, when the pass has more pages to read.
    resume: Option<(Timestamp, AuditEventId)>,
}

/// Where the next page of a read starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Read {
    /// The read returns events at or after this time.
    pub from: Timestamp,
    /// When set, the read returns only events that sort after this `(at, id)` position.
    pub after: Option<(Timestamp, AuditEventId)>,
}

/// What one page did.
#[derive(Clone, Debug)]
pub struct Step {
    /// The events this stream delivers from the page, in order.
    pub fresh: Vec<AuditEvent>,
    /// Whether the pass has more pages to read, so the next read can follow without waiting.
    pub more: bool,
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
            from: start.add_seconds(-OVERLAP_SECONDS),
            resume: None,
        }
    }

    fn after(event: &AuditEvent) -> Self {
        Self {
            floor: None,
            after: Some((event.at, event.id.clone())),
            delivered: BTreeMap::new(),
            horizon: event.at,
            from: event.at.add_seconds(-OVERLAP_SECONDS),
            resume: None,
        }
    }

    /// Where the next page starts.
    pub fn next_read(&self) -> Read {
        Read {
            from: self.from,
            after: self.resume.clone(),
        }
    }

    /// Takes one page the depot returned, in ascending `(at, id)` order. `full` is whether the page reached
    /// the page size. A full page leaves the pass unfinished; a short one completes it.
    pub fn accept(&mut self, page: &[AuditEvent], full: bool) -> Step {
        let mut fresh = Vec::new();
        for event in page {
            if self.delivered.contains_key(&event.id) || self.is_before_start(event) {
                continue;
            }
            self.delivered.insert(event.id.clone(), event.at);
            self.horizon = self.horizon.max(event.at);
            fresh.push(event.clone());
        }
        match page.last() {
            Some(last) if full => self.resume = Some((last.at, last.id.clone())),
            _ => self.finish_pass(),
        }
        Step {
            fresh,
            more: self.resume.is_some(),
        }
    }

    fn finish_pass(&mut self) {
        self.resume = None;
        self.from = self.from.max(self.horizon.add_seconds(-OVERLAP_SECONDS));
        let from = self.from;
        self.delivered.retain(|_, at| *at >= from);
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

    fn event_at(index: usize, at: i64) -> AuditEvent {
        AuditEvent::new(
            AuditEventId::from_label(&format!("event-{index}")),
            TenantId::from_label("tenant"),
            Timestamp::from_unix_timestamp(at).expect("in range"),
            AuditActor::System {
                task: SystemTask::Sweep,
            },
            None,
            Outcome::Success,
            AuditData::AuthSessionUsed {},
        )
    }

    fn event(index: usize) -> AuditEvent {
        event_at(index, BASE + index as i64)
    }

    /// Reads a log the way the depot does: the events at or after `from` that sort after `after`, in order, up to `PAGE`.
    fn read(log: &[AuditEvent], read: &Read) -> (Vec<AuditEvent>, bool) {
        let mut page: Vec<AuditEvent> = log
            .iter()
            .filter(|event| event.at >= read.from)
            .filter(|event| {
                read.after
                    .as_ref()
                    .is_none_or(|(at, id)| (event.at, &event.id) > (*at, id))
            })
            .cloned()
            .collect();
        page.sort_by(|a, b| (a.at, &a.id).cmp(&(b.at, &b.id)));
        let full = page.len() >= PAGE;
        page.truncate(PAGE);
        (page, full)
    }

    /// Reads until a read brings nothing new and completes its pass, and returns everything delivered.
    fn drain(follow: &mut Follow, log: &[AuditEvent]) -> Vec<AuditEvent> {
        let mut delivered = Vec::new();
        loop {
            let (page, full) = read(log, &follow.next_read());
            let step = follow.accept(&page, full);
            let done = !step.more && step.fresh.is_empty();
            delivered.extend(step.fresh);
            if done {
                return delivered;
            }
        }
    }

    fn ids_sorted(events: &[AuditEvent]) -> Vec<AuditEventId> {
        let mut ids: Vec<AuditEventId> = events.iter().map(|event| event.id.clone()).collect();
        ids.sort();
        ids
    }

    #[test]
    fn a_full_page_leaves_the_pass_unfinished_at_its_last_event() {
        let log: Vec<AuditEvent> = (0..PAGE + 1).map(|index| event_at(index, BASE)).collect();
        let now = Timestamp::from_unix_timestamp(BASE).expect("in range");
        let mut follow = Follow::start(now, Start::Now);
        let (page, full) = read(&log, &follow.next_read());
        let step = follow.accept(&page, full);
        assert_eq!(step.fresh.len(), PAGE);
        assert!(step.more);
        let next = follow.next_read();
        assert_eq!(
            next.after,
            Some((page[PAGE - 1].at, page[PAGE - 1].id.clone()))
        );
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

    #[tear_pbt::test]
    fn a_burst_at_one_time_is_delivered_once_each(count: u8) {
        let log: Vec<AuditEvent> = (0..usize::from(count % 24))
            .map(|index| event_at(index, BASE + (index / 4) as i64))
            .collect();
        let now = Timestamp::from_unix_timestamp(BASE).expect("in range");
        let mut follow = Follow::start(now, Start::Now);
        let delivered = drain(&mut follow, &log);
        assert_eq!(ids_sorted(&delivered), ids_sorted(&log));
    }
}
