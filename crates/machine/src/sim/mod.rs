//! A generic simulator at the effect boundary.
//!
//! The world is a set of nodes (a model the caller defines), messages in flight
//! on a network this module owns, and timers on a virtual clock. Each step
//! offers the things that can happen next (deliver a message, drop or duplicate
//! it, fire a timer, advance time, restart or partition a node, inject an
//! input), a driver picks one, and the world applies it. After every step the
//! model's safety check runs. Once the step limit is reached, [`Action::Heal`]
//! is the only offer: it stops faults, delivers everything in flight, and fires
//! timers until a horizon. Then the model's convergence check runs.
//!
//! Nothing here knows about Mattrax. Concrete systems implement [`Model`] and
//! drive the world with a [`Driver`]. A recorded [`Trace`] replays with
//! [`Replay`] under `cargo test`, without a search tool.

use std::collections::BTreeMap;
use std::fmt::{self, Debug, Display};

use time::{Duration, OffsetDateTime};

mod exhaust;
mod network;
mod schedule;
mod trace;

pub use exhaust::{Exhaust, Exhausted, exhaust};

pub use network::{Message, MsgId, Network, Timer, TimerId, Timers};
pub use schedule::{FirstReady, Picker, Recording, Scripted, interleave, pick_label};
pub use trace::{Replay, RoundPart, Step, Trace};

/// What an awaited call from a handler does, fixed when its delivery is offered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CallFate {
    /// The call is answered within the step.
    #[default]
    Answer,
    /// The call times out. The handler sees a timeout.
    TimeOut,
}

/// The fate of one delivery, chosen with the offer.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Delivery {
    /// The fate of each awaited call, in the order the handler makes them.
    /// Calls past the end are answered.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<CallFate>,
    /// Abort after this many commits by the receiver. Each model decides what a
    /// commit is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crash_after_commit: Option<u32>,
    /// The receiver handles the message, but its response is lost on the way
    /// back: the sender never learns what happened.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub drop_response: bool,
}

impl Delivery {
    /// The fate of the `index`-th awaited call.
    pub fn call(&self, index: usize) -> CallFate {
        self.calls.get(index).copied().unwrap_or_default()
    }

    /// Whether the receiver crashes after its `commit`-th commit.
    pub fn crashes_after(&self, commit: u32) -> bool {
        self.crash_after_commit == Some(commit)
    }
}

/// A label built from content: `verb actor#seq detail`. Traces stay valid when
/// unrelated actors emit more messages, because the sequence is per actor.
pub fn label(verb: &str, actor: &dyn Display, seq: u64, detail: &str) -> String {
    if detail.is_empty() {
        format!("{verb} {actor}#{seq}")
    } else {
        format!("{verb} {actor}#{seq} {detail}")
    }
}

/// Per-actor sequence numbers, starting at 1.
#[derive(Debug)]
pub struct Sequencer<N: Ord> {
    counts: BTreeMap<N, u64>,
}

impl<N: Ord> Default for Sequencer<N> {
    fn default() -> Self {
        Self {
            counts: BTreeMap::new(),
        }
    }
}

impl<N: Ord + Clone> Sequencer<N> {
    /// The next number for `actor`.
    pub fn next(&mut self, actor: &N) -> u64 {
        let count = self.counts.entry(actor.clone()).or_insert(0);
        *count += 1;
        *count
    }
}

/// The parts of the world a model may change while it handles something.
pub struct Env<'a, M: Model> {
    /// The current virtual time.
    pub now: OffsetDateTime,
    net: &'a mut Network<M::Node, M::Msg>,
    timers: &'a mut Timers<M::Timer>,
    seq: &'a mut Sequencer<M::Node>,
    copy: u32,
}

impl<M: Model> Env<'_, M> {
    /// Which copy of its message the delivery being handled is: 0 for the
    /// original, 1, 2, … for network duplicates.
    pub fn copy(&self) -> u32 {
        self.copy
    }

    /// Moves the clock forward to `at`, for models whose own clock moved
    /// while they handled something. An earlier time is ignored.
    pub fn advance_to(&mut self, at: OffsetDateTime) {
        if at > self.now {
            self.now = at;
        }
    }

    /// Sends `body` from `from` to `to`. It's in flight until delivered.
    pub fn send(&mut self, from: M::Node, to: M::Node, body: M::Msg) -> MsgId {
        let seq = self.seq.next(&from);
        self.net.send(from, to, seq, body, self.now)
    }

    /// Sets a timer for `delay` from now.
    pub fn after(
        &mut self,
        delay: Duration,
        label: impl Into<String>,
        payload: M::Timer,
    ) -> TimerId {
        self.timers.set(self.now + delay, label.into(), payload)
    }

    /// The next sequence number for `actor`, for building labels.
    pub fn sequence(&mut self, actor: &M::Node) -> u64 {
        self.seq.next(actor)
    }
}

/// The system under test: its nodes, what they do with messages, timers and
/// inputs, and the rules to check.
pub trait Model: Sized {
    /// A node's address.
    type Node: Clone + Ord + Debug + Display;
    /// A message body.
    type Msg: Clone + Debug;
    /// A timer's payload.
    type Timer: Debug;
    /// An outside event the simulator may inject (an admin action, a clock tick).
    type Input: Clone + Debug;

    /// Every node, in a stable order.
    fn nodes(&self) -> Vec<Self::Node>;

    /// A short description of a message, for its label.
    fn message_label(&self, msg: &Self::Msg) -> String;

    /// The inputs that could happen now.
    fn inputs(&self, now: OffsetDateTime) -> Vec<Self::Input>;

    /// A label for an input, stable across runs.
    fn input_label(input: &Self::Input) -> String;

    /// Handles a delivered message. The fate in `delivery` decides the handler's
    /// awaited calls and any crash.
    fn deliver(
        &mut self,
        env: &mut Env<'_, Self>,
        from: Self::Node,
        to: Self::Node,
        msg: Self::Msg,
        delivery: &Delivery,
    );

    /// Handles a fired timer.
    fn fire(&mut self, env: &mut Env<'_, Self>, timer: Self::Timer);

    /// Handles an injected input. `payload` is what the driver drew for it,
    /// in a model-defined encoding, so a trace replays it.
    fn apply_input(&mut self, env: &mut Env<'_, Self>, input: Self::Input, payload: Option<&str>);

    /// Handles a concurrent step: deliveries and inputs that happen together.
    /// A model that can run them at once overrides this; the default handles
    /// them one at a time, in order.
    fn round(&mut self, env: &mut Env<'_, Self>, work: Vec<Work<Self>>) {
        for item in work {
            match item {
                Work::Deliver {
                    from,
                    to,
                    msg,
                    delivery,
                    copy,
                } => {
                    env.copy = copy;
                    self.deliver(env, from, to, msg, &delivery);
                    env.copy = 0;
                }
                Work::Input { input, payload } => {
                    self.apply_input(env, input, payload.as_deref());
                }
            }
        }
    }

    /// Scheduler picks recorded for the next step, to replay its interleaving.
    fn replay_picks(&mut self, _picks: Vec<(String, usize)>) {}

    /// The scheduler picks the last step made, to record in the trace.
    fn take_picks(&mut self) -> Vec<(String, usize)> {
        Vec::new()
    }

    /// Restarts a node: drops its in-memory state and rebuilds from what it saved.
    fn restart(&mut self, env: &mut Env<'_, Self>, node: &Self::Node);

    /// Stops injected faults before healing delivers messages and runs timers.
    /// Models clear outages and other injected failure state here.
    fn heal(&mut self, _env: &mut Env<'_, Self>) {}

    /// Safety: checked after every step.
    ///
    /// # Errors
    ///
    /// Returns what was violated.
    fn check(&self, now: OffsetDateTime) -> Result<(), String>;

    /// Liveness: checked once, after healing.
    ///
    /// # Errors
    ///
    /// Returns what hasn't converged.
    fn converged(&self, now: OffsetDateTime) -> Result<(), String>;
}

/// One thing the simulator can do next.
#[derive(Clone, Debug, PartialEq)]
pub enum Action<N, I> {
    /// Hand a message to its receiver.
    Deliver(MsgId),
    /// Lose a message.
    Drop(MsgId),
    /// Deliver a copy as well as the original.
    Duplicate(MsgId),
    /// Hold a message back for `by`.
    Delay {
        /// The message.
        id: MsgId,
        /// How long it's held.
        by: Duration,
    },
    /// Fire a due timer.
    Fire(TimerId),
    /// Move the clock forward to the next event.
    Advance(OffsetDateTime),
    /// Restart a node.
    Restart(N),
    /// Cut a node off from the network.
    Partition(N),
    /// Reconnect a node.
    Reconnect(N),
    /// Inject a model input.
    Input(I),
    /// Stop faults, deliver everything, fire timers up to the horizon.
    Heal,
}

/// One part of a concurrent step.
#[derive(Debug)]
pub enum Work<M: Model> {
    /// A message handed to its receiver.
    Deliver {
        /// The sender.
        from: M::Node,
        /// The receiver.
        to: M::Node,
        /// The body.
        msg: M::Msg,
        /// Its fate.
        delivery: Delivery,
        /// 0 for the original, 1, 2, … for network duplicates.
        copy: u32,
    },
    /// An injected input.
    Input {
        /// The input.
        input: M::Input,
        /// What the driver drew for it.
        payload: Option<String>,
    },
}

/// A possible next action, with a stable label.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer<N, I> {
    /// Stable across runs, so a recorded trace can name it.
    pub label: String,
    /// What it does.
    pub action: Action<N, I>,
}

/// A driver's answer: which offer, and the fate of its delivery when it's a
/// delivery.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choice {
    /// The index into the offers.
    pub index: usize,
    /// The fate of the delivery. Defaults to answering every call, with no crash.
    pub fate: Option<Delivery>,
    /// The payload drawn for an input.
    pub payload: Option<String>,
    /// Scheduler picks to replay inside the step.
    pub picks: Vec<(String, usize)>,
    /// Further offers that happen together with this one, making the step
    /// concurrent. Only deliveries and inputs can share a step.
    pub with: Vec<Part>,
}

/// Another offer in a concurrent step.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    /// The index into the offers.
    pub index: usize,
    /// The fate of the delivery.
    pub fate: Option<Delivery>,
    /// The payload drawn for an input.
    pub payload: Option<String>,
}

/// Chooses the next offer. Returning `None` stops the trial early.
pub trait Driver<M: Model> {
    /// Picks one of `offers`.
    ///
    /// # Errors
    ///
    /// Returns why no choice could be made, such as a trace label that isn't on offer.
    fn choose(
        &mut self,
        world: &World<M>,
        offers: &[Offer<M::Node, M::Input>],
    ) -> Result<Option<Choice>, String>;
}

/// The trial's settings.
#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// Recorded in the trace, so the run can be reproduced from its seed.
    pub seed: u64,
    /// Steps before healing becomes the only offer.
    pub step_limit: u64,
    /// How long healing runs, from the moment it starts.
    pub horizon: Duration,
}

/// The simulated world.
pub struct World<M: Model> {
    /// The virtual clock.
    pub now: OffsetDateTime,
    /// The system under test.
    pub model: M,
    net: Network<M::Node, M::Msg>,
    timers: Timers<M::Timer>,
    seq: Sequencer<M::Node>,
    steps: u64,
    config: Config,
    horizon: OffsetDateTime,
    healed: bool,
    trace: Trace,
}

impl<M: Model> World<M> {
    /// A world at `start` with the model's initial state.
    pub fn new(model: M, start: OffsetDateTime, config: Config) -> Self {
        Self {
            now: start,
            model,
            net: Network::default(),
            timers: Timers::default(),
            seq: Sequencer::default(),
            steps: 0,
            config,
            horizon: start + config.horizon,
            healed: false,
            trace: Trace {
                seed: config.seed,
                steps: Vec::new(),
            },
        }
    }

    /// The network.
    pub fn net(&self) -> &Network<M::Node, M::Msg> {
        &self.net
    }

    /// The pending timers.
    pub fn timers(&self) -> &Timers<M::Timer> {
        &self.timers
    }

    /// Steps taken so far.
    pub fn steps(&self) -> u64 {
        self.steps
    }

    /// Whether healing has run.
    pub fn healed(&self) -> bool {
        self.healed
    }

    /// The trace recorded so far.
    pub fn trace(&self) -> &Trace {
        &self.trace
    }

    /// Sets a timer for `delay` from now, such as a periodic job the model
    /// runs from the start.
    pub fn after(
        &mut self,
        delay: Duration,
        label: impl Into<String>,
        payload: M::Timer,
    ) -> TimerId {
        self.timers.set(self.now + delay, label.into(), payload)
    }
}

/// How a run ended without a failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// Steps taken.
    pub steps: u64,
    /// Whether healing ran and converged. `false` means the driver stopped early.
    pub healed: bool,
}

/// Why a run failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FailureKind {
    /// A safety check failed.
    Safety,
    /// The model hadn't converged after healing.
    NoConvergence,
    /// The driver couldn't choose, or an action couldn't apply.
    Driver,
}

/// A failed run, with the trace that reached it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// What failed.
    pub kind: FailureKind,
    /// The description from the model or driver.
    pub reason: String,
    /// Every step taken, so the run can be replayed and shrunk.
    pub trace: Trace,
}

impl Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:?}: {} (after {} steps)",
            self.kind,
            self.reason,
            self.trace.steps.len()
        )
    }
}

const HEAL_STEP_LIMIT: u64 = 100_000;

/// Runs `world` until healing converges, a check fails, or the driver stops.
///
/// # Errors
///
/// Returns the first failed check, with the trace so far.
pub fn run<M: Model, D: Driver<M>>(
    world: &mut World<M>,
    driver: &mut D,
) -> Result<Outcome, Failure> {
    loop {
        let mut offers = offers(world);
        if world.steps >= world.config.step_limit || offers.is_empty() {
            offers = vec![Offer {
                label: "heal".to_owned(),
                action: Action::Heal,
            }];
        }
        let choice = match driver.choose(world, &offers) {
            Ok(Some(choice)) => choice,
            Ok(None) => {
                return Ok(Outcome {
                    steps: world.steps,
                    healed: false,
                });
            }
            Err(reason) => return Err(failure(world, FailureKind::Driver, reason)),
        };
        let mut parts = vec![Part {
            index: choice.index,
            fate: choice.fate,
            payload: choice.payload,
        }];
        parts.extend(choice.with);
        let mut taken = Vec::with_capacity(parts.len());
        for part in parts {
            let Some(offer) = offers.get(part.index) else {
                let reason = format!("choice {} is out of range", part.index);
                return Err(failure(world, FailureKind::Driver, reason));
            };
            let fate = match offer.action {
                Action::Deliver(_) => Some(part.fate.unwrap_or_default()),
                _ => None,
            };
            let payload = match offer.action {
                Action::Input(_) => part.payload,
                _ => None,
            };
            taken.push((offer, fate, payload));
        }
        if taken.len() > 1 {
            if let Some((offer, _, _)) = taken.iter().find(|(offer, _, _)| {
                !matches!(offer.action, Action::Deliver(_) | Action::Input(_))
            }) {
                let reason = format!("{:?} can't share a concurrent step", offer.label);
                return Err(failure(world, FailureKind::Driver, reason));
            }
            let mut delivered = std::collections::BTreeSet::new();
            for (offer, _, _) in &taken {
                if let Action::Deliver(id) = offer.action
                    && !delivered.insert(id)
                {
                    let reason = format!("{:?} is delivered twice in one step", offer.label);
                    return Err(failure(world, FailureKind::Driver, reason));
                }
            }
        }
        let mut rest = taken.split_off(1);
        let Some((offer, fate, payload)) = taken.pop() else {
            return Err(failure(
                world,
                FailureKind::Driver,
                "no offer chosen".to_owned(),
            ));
        };
        world.trace.steps.push(Step::Offer {
            label: offer.label.clone(),
            fate: fate.clone(),
            payload: payload.clone(),
            with: rest
                .iter()
                .map(|(offer, fate, payload)| RoundPart {
                    label: offer.label.clone(),
                    fate: fate.clone(),
                    payload: payload.clone(),
                })
                .collect(),
        });
        world.model.replay_picks(choice.picks);
        let applied = if rest.is_empty() {
            apply(world, offer.action.clone(), fate, payload.as_deref())
        } else {
            let mut items = vec![(offer.action.clone(), fate, payload)];
            items.extend(
                rest.drain(..)
                    .map(|(offer, fate, payload)| (offer.action.clone(), fate, payload)),
            );
            apply_round(world, items)
        };
        for (label, index) in world.model.take_picks() {
            world.trace.steps.push(Step::Pick { label, index });
        }
        if let Err(reason) = applied {
            return Err(failure(world, FailureKind::Driver, reason));
        }
        world.steps += 1;
        if let Err(reason) = world.model.check(world.now) {
            return Err(failure(world, FailureKind::Safety, reason));
        }
        if world.healed {
            return match world.model.converged(world.now) {
                Ok(()) => Ok(Outcome {
                    steps: world.steps,
                    healed: true,
                }),
                Err(reason) => Err(failure(world, FailureKind::NoConvergence, reason)),
            };
        }
    }
}

fn failure<M: Model>(world: &World<M>, kind: FailureKind, reason: String) -> Failure {
    Failure {
        kind,
        reason,
        trace: world.trace.clone(),
    }
}

/// The offers for the current state. Empty when nothing can happen but healing.
pub fn offers<M: Model>(world: &World<M>) -> Vec<Offer<M::Node, M::Input>> {
    if world.healed {
        return Vec::new();
    }
    let now = world.now;
    let mut out = Vec::new();

    for msg in world.net.ready(now) {
        let mut detail = world.model.message_label(&msg.body);
        if msg.copy > 0 {
            detail.push_str(&format!(" copy {}", msg.copy));
        }
        let mut push = |verb: &str, action: Action<M::Node, M::Input>| {
            out.push(Offer {
                label: label(verb, &msg.from, msg.seq, &detail),
                action,
            });
        };
        push("deliver", Action::Deliver(msg.id));
        push("drop", Action::Drop(msg.id));
        push("duplicate", Action::Duplicate(msg.id));
        push(
            "delay",
            Action::Delay {
                id: msg.id,
                by: Duration::seconds(60),
            },
        );
    }

    for (id, timer) in world.timers.due(now) {
        out.push(Offer {
            label: format!("fire {}", timer.label),
            action: Action::Fire(id),
        });
    }

    if let Some(next) = world
        .timers
        .earliest()
        .into_iter()
        .chain(world.net.earliest_hold())
        .filter(|at| *at > now)
        .min()
    {
        out.push(Offer {
            label: "advance".to_owned(),
            action: Action::Advance(next),
        });
    }

    for input in world.model.inputs(now) {
        out.push(Offer {
            label: M::input_label(&input),
            action: Action::Input(input),
        });
    }

    for node in world.model.nodes() {
        if world.net.is_partitioned(&node) {
            out.push(Offer {
                label: format!("reconnect {node}"),
                action: Action::Reconnect(node),
            });
        } else {
            out.push(Offer {
                label: format!("partition {node}"),
                action: Action::Partition(node.clone()),
            });
            out.push(Offer {
                label: format!("restart {node}"),
                action: Action::Restart(node),
            });
        }
    }

    out
}

fn apply<M: Model>(
    world: &mut World<M>,
    action: Action<M::Node, M::Input>,
    fate: Option<Delivery>,
    payload: Option<&str>,
) -> Result<(), String> {
    match action {
        Action::Deliver(id) => {
            let message = world
                .net
                .take(id)
                .ok_or_else(|| format!("message {id:?} is not in flight"))?;
            let delivery = fate.unwrap_or_default();
            let copy = message.copy;
            with_env(world, |model, env| {
                env.copy = copy;
                model.deliver(env, message.from, message.to, message.body, &delivery);
            });
        }
        Action::Drop(id) => {
            world
                .net
                .take(id)
                .ok_or_else(|| format!("message {id:?} is not in flight"))?;
        }
        Action::Duplicate(id) => {
            world.net.duplicate(id)?;
        }
        Action::Delay { id, by } => {
            world.net.hold(id, world.now + by)?;
        }
        Action::Fire(id) => {
            let timer = world
                .timers
                .take(id)
                .ok_or_else(|| format!("timer {id:?} is not pending"))?;
            with_env(world, |model, env| model.fire(env, timer.payload));
        }
        Action::Advance(to) => {
            if to < world.now {
                return Err(format!("cannot move the clock back to {to}"));
            }
            world.now = to;
        }
        Action::Restart(node) => {
            with_env(world, |model, env| model.restart(env, &node));
        }
        Action::Partition(node) => world.net.partition(node),
        Action::Reconnect(node) => world.net.reconnect(&node),
        Action::Input(input) => {
            with_env(world, |model, env| model.apply_input(env, input, payload));
        }
        Action::Heal => heal(world)?,
    }
    Ok(())
}

/// An offer taken in a concurrent step, with its fate and payload.
type Taken<N, I> = (Action<N, I>, Option<Delivery>, Option<String>);

/// Applies a concurrent step's deliveries and inputs together.
fn apply_round<M: Model>(
    world: &mut World<M>,
    items: Vec<Taken<M::Node, M::Input>>,
) -> Result<(), String> {
    let mut work = Vec::with_capacity(items.len());
    for (action, fate, payload) in items {
        match action {
            Action::Deliver(id) => {
                let message = world
                    .net
                    .take(id)
                    .ok_or_else(|| format!("message {id:?} is not in flight"))?;
                work.push(Work::Deliver {
                    from: message.from,
                    to: message.to,
                    msg: message.body,
                    delivery: fate.unwrap_or_default(),
                    copy: message.copy,
                });
            }
            Action::Input(input) => work.push(Work::Input { input, payload }),
            other => return Err(format!("{other:?} can't share a concurrent step")),
        }
    }
    with_env(world, |model, env| model.round(env, work));
    Ok(())
}

/// Runs `f` with the model and an environment over the world, then keeps any
/// clock move the model made.
fn with_env<M: Model>(world: &mut World<M>, f: impl FnOnce(&mut M, &mut Env<'_, M>)) {
    let mut env = Env {
        now: world.now,
        net: &mut world.net,
        timers: &mut world.timers,
        seq: &mut world.seq,
        copy: 0,
    };
    f(&mut world.model, &mut env);
    let now = env.now;
    if now > world.now {
        world.now = now;
    }
}

/// Stops faults, delivers everything in flight with default fates, and fires
/// timers, advancing the clock from one event to the next until the horizon
/// past the moment healing started. Its inner steps aren't traced: replaying
/// the `heal` step runs them again.
fn heal<M: Model>(world: &mut World<M>) -> Result<(), String> {
    world.healed = true;
    world.horizon = world.now + world.config.horizon;
    with_env(world, |model, env| model.heal(env));
    world.net.reconnect_all();
    for _ in 0..HEAL_STEP_LIMIT {
        if let Some(id) = world.net.first_id() {
            apply(world, Action::Deliver(id), None, None)?;
            continue;
        }
        let due = world.timers.due(world.now).next().map(|(id, _)| id);
        if let Some(id) = due {
            apply(world, Action::Fire(id), None, None)?;
            continue;
        }
        let next = world
            .timers
            .earliest()
            .into_iter()
            .chain(world.net.earliest_hold())
            .filter(|at| *at > world.now)
            .min();
        match next {
            Some(at) if at <= world.horizon => world.now = at,
            _ => return Ok(()),
        }
    }
    Err(format!(
        "healing did not settle within {HEAL_STEP_LIMIT} steps"
    ))
}

#[cfg(test)]
mod tests;
