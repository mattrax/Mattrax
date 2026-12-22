use std::collections::{BTreeMap, BTreeSet};

use time::OffsetDateTime;

/// A message's identity in the network.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct MsgId(u64);

/// A timer's identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TimerId(u64);

/// A message in flight.
#[derive(Clone, Debug)]
pub struct Message<N, B> {
    /// Its identity.
    pub id: MsgId,
    /// The sender.
    pub from: N,
    /// The receiver.
    pub to: N,
    /// The sender's sequence number for this message.
    pub seq: u64,
    /// Zero for the original, and 1, 2, … for network duplicates, so each copy
    /// has its own label.
    pub copy: u32,
    /// The body.
    pub body: B,
    /// Not deliverable before this time. Set by a delay.
    pub not_before: OffsetDateTime,
}

/// Messages in flight, and which nodes are cut off. Delivery order is up to the
/// driver, so reordering is an ordinary choice.
#[derive(Debug)]
pub struct Network<N, B> {
    next: u64,
    messages: BTreeMap<MsgId, Message<N, B>>,
    partitioned: BTreeSet<N>,
}

impl<N, B> Default for Network<N, B> {
    fn default() -> Self {
        Self {
            next: 0,
            messages: BTreeMap::new(),
            partitioned: BTreeSet::new(),
        }
    }
}

impl<N: Clone + Ord, B: Clone> Network<N, B> {
    fn fresh(&mut self) -> MsgId {
        self.next += 1;
        MsgId(self.next)
    }

    /// Puts a message in flight, deliverable from `now`.
    pub fn send(&mut self, from: N, to: N, seq: u64, body: B, now: OffsetDateTime) -> MsgId {
        let id = self.fresh();
        self.messages.insert(
            id,
            Message {
                id,
                from,
                to,
                seq,
                copy: 0,
                body,
                not_before: now,
            },
        );
        id
    }

    /// A message in flight, if any.
    pub fn get(&self, id: MsgId) -> Option<&Message<N, B>> {
        self.messages.get(&id)
    }

    /// Removes a message from flight.
    pub fn take(&mut self, id: MsgId) -> Option<Message<N, B>> {
        self.messages.remove(&id)
    }

    /// Puts a copy of a message in flight under a new identity.
    ///
    /// # Errors
    ///
    /// Returns an error if the message isn't in flight.
    pub fn duplicate(&mut self, id: MsgId) -> Result<MsgId, String> {
        let original = self
            .messages
            .get(&id)
            .cloned()
            .ok_or_else(|| format!("message {id:?} is not in flight"))?;
        let copy_index = self
            .messages
            .values()
            .filter(|other| other.from == original.from && other.seq == original.seq)
            .map(|other| other.copy)
            .max()
            .unwrap_or(0)
            + 1;
        let copy = self.fresh();
        self.messages.insert(
            copy,
            Message {
                id: copy,
                copy: copy_index,
                ..original
            },
        );
        Ok(copy)
    }

    /// Holds a message back until `until`.
    ///
    /// # Errors
    ///
    /// Returns an error if the message isn't in flight.
    pub fn hold(&mut self, id: MsgId, until: OffsetDateTime) -> Result<(), String> {
        let message = self
            .messages
            .get_mut(&id)
            .ok_or_else(|| format!("message {id:?} is not in flight"))?;
        message.not_before = until;
        Ok(())
    }

    /// Cuts a node off: nothing to or from it is delivered until it reconnects.
    pub fn partition(&mut self, node: N) {
        self.partitioned.insert(node);
    }

    /// Reconnects a node.
    pub fn reconnect(&mut self, node: &N) {
        self.partitioned.remove(node);
    }

    /// Reconnects every node.
    pub fn reconnect_all(&mut self) {
        self.partitioned.clear();
    }

    /// Whether a node is cut off.
    pub fn is_partitioned(&self, node: &N) -> bool {
        self.partitioned.contains(node)
    }

    /// Messages deliverable at `now`: both ends connected and not held back.
    pub fn ready(&self, now: OffsetDateTime) -> impl Iterator<Item = &Message<N, B>> + '_ {
        self.messages.values().filter(move |message| {
            message.not_before <= now
                && !self.partitioned.contains(&message.from)
                && !self.partitioned.contains(&message.to)
        })
    }

    /// The earliest hold-back time, for advancing the clock.
    pub fn earliest_hold(&self) -> Option<OffsetDateTime> {
        self.messages
            .values()
            .map(|message| message.not_before)
            .min()
    }

    /// The oldest message in flight.
    pub fn first_id(&self) -> Option<MsgId> {
        self.messages.keys().next().copied()
    }

    /// How many messages are in flight.
    pub fn len(&self) -> usize {
        self.messages.len()
    }

    /// Whether no message is in flight.
    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }
}

/// A pending timer.
#[derive(Clone, Debug)]
pub struct Timer<T> {
    /// When it fires.
    pub at: OffsetDateTime,
    /// A stable label, built from content.
    pub label: String,
    /// What the model gets when it fires.
    pub payload: T,
}

/// Pending timers on the virtual clock.
#[derive(Debug)]
pub struct Timers<T> {
    next: u64,
    pending: BTreeMap<TimerId, Timer<T>>,
}

impl<T> Default for Timers<T> {
    fn default() -> Self {
        Self {
            next: 0,
            pending: BTreeMap::new(),
        }
    }
}

impl<T> Timers<T> {
    /// Sets a timer for `at`.
    pub fn set(&mut self, at: OffsetDateTime, label: String, payload: T) -> TimerId {
        self.next += 1;
        let id = TimerId(self.next);
        self.pending.insert(id, Timer { at, label, payload });
        id
    }

    /// Removes a timer, to fire it.
    pub fn take(&mut self, id: TimerId) -> Option<Timer<T>> {
        self.pending.remove(&id)
    }

    /// Timers due at `now`, in the order they were set.
    pub fn due(&self, now: OffsetDateTime) -> impl Iterator<Item = (TimerId, &Timer<T>)> + '_ {
        self.pending
            .iter()
            .filter(move |(_, timer)| timer.at <= now)
            .map(|(id, timer)| (*id, timer))
    }

    /// The earliest pending timer.
    pub fn earliest(&self) -> Option<OffsetDateTime> {
        self.pending.values().map(|timer| timer.at).min()
    }

    /// Whether no timer is pending.
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}
