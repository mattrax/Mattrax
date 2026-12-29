//! The world as a [`mttx_machine::sim::Model`]: client requests are messages on
//! the simulator's network, so they can be delivered, lost, duplicated,
//! delayed or answered into the void, and a delivery can crash its replica
//! right after a commit. Periodic work runs on the simulator's timers, and
//! healing runs them for 97 hours before the liveness check.
//!
//! A run records a choice trace (`mttx_machine::sim::Trace`): every offer
//! taken, by label, with its fate, payload and scheduler picks. It replays
//! with [`replay_choices`]. An action trial is the same simulator under a
//! driver that injects each action as an input with default fates
//! ([`run_actions`]).

use crate::apple::AppleWorld;
use crate::audit::AuditLedger;
use crate::services::ServicesWorld;
use std::cell::RefCell;
use std::fmt;
use std::sync::Arc;

use mttx_machine::sim::{
    self, CallFate, Choice, Config, Delivery, Driver, Env, FailureKind, FirstReady, Offer, Part,
    Picker, Replay, Scripted, Trace, Work,
};
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};

use crate::base::config::REPLICAS;
use crate::base::failure::Failure;
use crate::base::seams::Prng;
use crate::state::tenant::{ActionModel, TenantModel};
use crate::trace::{Action, Job};
use crate::world::World;
use android_dm_protocol::DeviceId;
use mttx_domain::{CommandKind, DevicePlatform};

/// How long healing runs.
pub const HEAL_HORIZON_HOURS: i64 = 97;

/// How long one step may take in virtual time. A step that waits on a permit
/// it already holds sits idle, so the runtime jumps here and the step fails.
const STEP_DEADLINE: std::time::Duration = std::time::Duration::from_secs(600);

/// The world's periodic work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tick {
    /// Every hour: purge tenants past their restore window.
    Purge,
    /// Every 15 minutes: re-run lost post-commit effects.
    Sweep,
    /// Every 30 minutes: the background worker.
    Worker,
    /// Every hour: each enrolled Android device syncs.
    AndroidCheckIn,
    /// Every 15 minutes: each enrolled Apple device checks in.
    AppleCheckIn,
}

impl Tick {
    const ALL: [Tick; 5] = [
        Tick::Purge,
        Tick::Sweep,
        Tick::Worker,
        Tick::AndroidCheckIn,
        Tick::AppleCheckIn,
    ];

    fn every(self) -> Duration {
        match self {
            Tick::Purge | Tick::AndroidCheckIn => Duration::hours(1),
            Tick::Sweep | Tick::AppleCheckIn => Duration::minutes(15),
            Tick::Worker => Duration::minutes(30),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Tick::Purge => "purge",
            Tick::Sweep => "sweep",
            Tick::Worker => "worker",
            Tick::AndroidCheckIn => "android check-in",
            Tick::AppleCheckIn => "apple check-in",
        }
    }
}

/// What the driver may inject: one generated action, carried as its JSON.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Act,
}

/// A node: the people's devices and browsers, or a server replica.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Node {
    Client,
    Replica(usize),
}

impl fmt::Display for Node {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Node::Client => f.write_str("client"),
            Node::Replica(index) => write!(f, "replica-{index}"),
        }
    }
}

/// Whether an action is a single request whose lost or crashed outcome the
/// world can read back from the depot. Only these get crash and timeout fates.
pub fn crashable(action: &Action) -> bool {
    matches!(
        action,
        Action::CreateTenant { .. }
            | Action::Deploy { .. }
            | Action::Approve { .. }
            | Action::DeleteTenant { .. }
            | Action::RestoreTenant { .. }
            | Action::QueueDeviceAction { .. }
            | Action::CancelDeviceAction { .. }
    )
}

/// The replica a client action goes to, or `None` for an action the world
/// applies at once (the clock, the IdP, restarts, periodic jobs, multi-request
/// flows such as enrollment and the CLI).
fn destination(action: &Action) -> Option<usize> {
    match action {
        Action::CreateTenant { replica, .. }
        | Action::Deploy { replica, .. }
        | Action::Approve { replica, .. }
        | Action::DeleteTenant { replica, .. }
        | Action::RestoreTenant { replica, .. }
        | Action::QueueDeviceAction { replica, .. }
        | Action::CancelDeviceAction { replica, .. }
        | Action::SignOut { replica, .. }
        | Action::CrossSiteWrite { replica, .. }
        | Action::Csrf { replica, .. }
        | Action::CheckIn { replica, .. }
        | Action::EnrollByDomain { replica, .. } => Some(*replica),
        Action::ConcurrentApprove { replicas, .. } => Some(replicas.0),
        _ => None,
    }
}

/// Picks among ready tasks from a seeded stream.
struct RandomPicker(Prng);

impl Picker for RandomPicker {
    fn pick(&mut self, ready: &[&str]) -> Result<usize, String> {
        Ok(self.0.below(ready.len().max(1)))
    }
}

struct Inner {
    world: World,
    failure: Option<Failure>,
    picks: Prng,
    picker: Option<Box<dyn Fn() -> Box<dyn Picker>>>,
}

/// The world, owned with the runtime it runs on.
pub struct SimModel {
    rt: tokio::runtime::Runtime,
    inner: RefCell<Inner>,
}

impl SimModel {
    /// A world from `seed`, on a fresh paused runtime.
    pub fn new(seed: u64) -> Result<Self, Failure> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .map_err(|error| Failure::new("setup", error.to_string()))?;
        let world = rt.block_on(async {
            let mut world = World::new(seed, REPLICAS).await?;
            world.check().await?;
            Ok::<_, Failure>(world)
        })?;
        Ok(Self {
            rt,
            inner: RefCell::new(Inner {
                world,
                failure: None,
                picks: Prng::new(seed ^ 0x51C4_ED00),
                picker: None,
            }),
        })
    }

    /// The virtual time the world's clock shows.
    pub fn now(&self) -> OffsetDateTime {
        self.inner
            .borrow()
            .world
            .env
            .clock()
            .now()
            .to_offset_date_time()
    }

    /// Orders racing work with pickers from `make` instead of the seeded
    /// stream, unless a replayed step brings its own picks.
    pub fn use_picker(&mut self, make: Box<dyn Fn() -> Box<dyn Picker>>) {
        self.inner.get_mut().picker = Some(make);
    }

    /// Reads the world.
    pub fn with_world<T>(&self, f: impl FnOnce(&World) -> T) -> T {
        f(&self.inner.borrow().world)
    }

    /// Drains the world's background work and checks nothing outlived the
    /// step, as tear's quiet point.
    ///
    /// # Errors
    ///
    /// Returns the `no-quiet` failure.
    pub fn settle(&mut self) -> Result<(), String> {
        let inner = self.inner.get_mut();
        let world = &inner.world;
        self.rt
            .block_on(crate::properties::quiet::quiet(
                &world.env,
                &world.services,
                &world.audit,
            ))
            .map_err(|failure| failure.to_string())
    }

    /// The failure the world recorded, or else the simulator's own failure.
    fn take_failure(&self, failure: sim::Failure) -> Failure {
        self.inner
            .borrow_mut()
            .failure
            .take()
            .unwrap_or_else(|| Failure::new("driver", failure.reason))
    }

    /// The coverage the run reached.
    pub fn coverage(&self) -> Vec<&'static str> {
        self.inner.borrow().world.coverage().into_iter().collect()
    }

    /// Moves the world's clock up to `now`, then runs `f`, records its failure
    /// and hands the world's time back.
    fn step<T>(
        &mut self,
        env: &mut Env<'_, Self>,
        f: impl AsyncFnOnce(&mut World) -> Result<T, Failure>,
    ) -> Option<T> {
        let inner = self.inner.get_mut();
        if inner.failure.is_some() {
            return None;
        }
        let current = inner.world.env.clock().now().to_offset_date_time();
        let world = &mut inner.world;
        let result = self.rt.block_on(async {
            if env.now > current {
                let ahead = (env.now - current).unsigned_abs();
                tokio::time::advance(ahead).await;
                world.env.load_refresh_claims().await?;
            }
            let value = match tokio::time::timeout(STEP_DEADLINE, f(world)).await {
                Ok(value) => value?,
                Err(_) => {
                    return Err(Failure::new(
                        "no-quiet",
                        "a step did not finish within its virtual-time deadline",
                    ));
                }
            };
            crate::properties::quiet::quiet(&world.env, &world.services, &world.audit).await?;
            Ok(value)
        });
        env.advance_to(inner.world.env.clock().now().to_offset_date_time());
        match result {
            Ok(value) => Some(value),
            Err(failure) => {
                inner.failure = Some(failure);
                None
            }
        }
    }
}

fn reason(failure: &Failure) -> String {
    failure.to_string()
}

impl sim::Model for SimModel {
    type Node = Node;
    type Msg = Action;
    type Timer = Tick;
    type Input = Input;

    fn nodes(&self) -> Vec<Node> {
        let replicas = self.inner.borrow().world.replicas();
        std::iter::once(Node::Client)
            .chain((0..replicas).map(Node::Replica))
            .collect()
    }

    fn message_label(&self, msg: &Action) -> String {
        serde_json::to_string(msg).unwrap_or_default()
    }

    fn inputs(&self, _now: OffsetDateTime) -> Vec<Input> {
        vec![Input::Act]
    }

    fn input_label(_input: &Input) -> String {
        "act".to_owned()
    }

    fn deliver(
        &mut self,
        env: &mut Env<'_, Self>,
        _from: Node,
        _to: Node,
        msg: Action,
        delivery: &Delivery,
    ) {
        let copy = env.copy();
        self.deliver_copy(env, msg, delivery, copy);
    }

    fn round(&mut self, env: &mut Env<'_, Self>, work: Vec<Work<Self>>) {
        let mut racing = Vec::new();
        for item in work {
            match item {
                Work::Deliver {
                    msg,
                    delivery,
                    copy,
                    ..
                } if crate::race::can_race(&self.inner.get_mut().world.env, &msg) => {
                    racing.push((msg, delivery, copy));
                }
                Work::Deliver {
                    msg,
                    delivery,
                    copy,
                    ..
                } => self.deliver_copy(env, msg, &delivery, copy),
                Work::Input { input, payload } => self.apply_input(env, input, payload.as_deref()),
            }
        }
        if racing.len() < 2 {
            for (msg, delivery, copy) in racing {
                self.deliver_copy(env, msg, &delivery, copy);
            }
            return;
        }
        let actions: Vec<Action> = racing.iter().map(|(msg, _, _)| msg.clone()).collect();
        let retries = self.step(env, async |world: &mut World| {
            if racing.iter().any(|(_, _, copy)| *copy > 0) {
                world.env.cover("duplicate-delivery");
            }
            world.arm_crash(None);
            let raced = crate::race::race(
                &mut world.env,
                &mut world.services,
                &mut world.saml,
                &mut world.audit,
                &actions,
            )
            .await;
            let report = world.disarm_crash();
            let applied = raced?;
            let mut retry = Vec::with_capacity(applied.len());
            for ((_, delivery, _), applied) in racing.iter().zip(applied) {
                let lost = applied && delivery.drop_response;
                if lost && report.commits > 0 {
                    world.env.cover("response-dropped-after-commit");
                }
                retry.push(lost);
            }
            Ok(retry)
        });
        for (action, retry) in actions.into_iter().zip(retries.unwrap_or_default()) {
            if retry {
                let to = destination(&action).unwrap_or(0);
                env.send(Node::Client, Node::Replica(to), action);
            }
        }
    }

    fn fire(&mut self, env: &mut Env<'_, Self>, timer: Tick) {
        self.step(env, async |world: &mut World| {
            tick(
                &mut world.env,
                &mut world.services,
                &mut world.apple,
                &mut world.audit,
                timer,
            )
            .await
        });
        env.after(timer.every(), timer.label(), timer);
    }

    fn apply_input(&mut self, env: &mut Env<'_, Self>, _input: Input, payload: Option<&str>) {
        self.apply_payload(env, payload);
    }

    fn replay_picks(&mut self, picks: Vec<(String, usize)>) {
        let inner = self.inner.get_mut();
        if picks.is_empty()
            && let Some(make) = &inner.picker
        {
            inner.world.set_picker(make());
        } else if picks.is_empty() {
            let seed = inner.picks.next_u64();
            inner
                .world
                .set_picker(Box::new(RandomPicker(Prng::new(seed))));
        } else {
            inner.world.set_picker(Box::new(Scripted::new(picks)));
        }
    }

    fn take_picks(&mut self) -> Vec<(String, usize)> {
        self.inner.get_mut().world.take_schedule_log()
    }

    fn restart(&mut self, env: &mut Env<'_, Self>, node: &Node) {
        if let Node::Replica(replica) = node {
            let replica = *replica;
            self.step(env, async |world: &mut World| {
                world.act(&Action::Restart { replica }).await
            });
        }
    }

    fn heal(&mut self, env: &mut Env<'_, Self>) {
        self.step(env, async |world: &mut World| {
            world.env.idp().set_down(false);
            world.services.heal_services(&mut world.env);
            world.set_outage(false);
            Ok(())
        });
    }

    fn check(&self, _now: OffsetDateTime) -> Result<(), String> {
        let mut inner = self.inner.borrow_mut();
        if let Some(failure) = &inner.failure {
            return Err(reason(failure));
        }
        let world = &mut inner.world;
        let result = self.rt.block_on(world.check());
        result.map_err(|failure| {
            let text = reason(&failure);
            inner.failure = Some(failure);
            text
        })
    }

    fn converged(&self, _now: OffsetDateTime) -> Result<(), String> {
        let mut inner = self.inner.borrow_mut();
        let world = &mut inner.world;
        self.rt
            .block_on(crate::properties::liveness::converged(
                &mut world.env,
                &mut world.services,
                &mut world.apple,
                &mut world.audit,
            ))
            .map_err(|failure| reason(&failure))
    }
}

impl SimModel {
    /// Delivers one request to its replica with its fate: calls that time
    /// out, a crash after the k-th commit, or a response lost on the way back.
    fn deliver_copy(
        &mut self,
        env: &mut Env<'_, Self>,
        msg: Action,
        delivery: &Delivery,
        copy: u32,
    ) {
        let faulty = crashable(&msg);
        let delivery = if faulty {
            delivery.clone()
        } else {
            Delivery::default()
        };
        let retry = self.step(env, async |world: &mut World| {
            if copy > 0 {
                world.env.cover("duplicate-delivery");
            }
            let timeouts = delivery.calls.contains(&CallFate::TimeOut);
            world.env.net().set_fates(delivery.calls.clone());
            world.set_outage(timeouts);
            world.arm_crash(delivery.crash_after_commit);
            let acted = world.act(&msg).await;
            let report = world.disarm_crash();
            world.env.net().set_fates(Vec::new());
            let timed_out = !world.env.net().take_timed_out().is_empty();
            world.set_outage(false);
            if report.crashed {
                world.env.cover("crash-after-commit");
                crate::world::restart_replica(&mut world.env, destination(&msg).unwrap_or(0))
                    .await?;
                resync(&mut world.env, &mut world.audit).await?;
                world.env.load_refresh_claims().await?;
                return Ok(true);
            }
            match acted {
                Ok(_) if delivery.drop_response => {
                    if report.commits > 0 {
                        world.env.cover("response-dropped-after-commit");
                    }
                    Ok(true)
                }
                Ok(_) => Ok(false),
                Err(_) if timed_out => {
                    world.env.cover("call-timed-out");
                    resync(&mut world.env, &mut world.audit).await?;
                    Ok(true)
                }
                Err(failure) => Err(failure),
            }
        });
        if retry == Some(true) {
            let to = destination(&msg).unwrap_or(0);
            env.send(Node::Client, Node::Replica(to), msg);
        }
    }

    /// Applies a generated action: sends a request to its replica, or applies
    /// it to the world at once.
    fn apply_payload(&mut self, env: &mut Env<'_, Self>, payload: Option<&str>) {
        let action: Action = match payload.map(serde_json::from_str) {
            Some(Ok(action)) => action,
            Some(Err(error)) => {
                self.inner.get_mut().failure = Some(Failure::new(
                    "driver",
                    format!("the payload doesn't parse: {error}"),
                ));
                return;
            }
            None => return,
        };
        match destination(&action) {
            Some(replica) => {
                env.send(Node::Client, Node::Replica(replica), action);
            }
            None => {
                self.step(env, async |world: &mut World| world.act(&action).await);
            }
        }
    }
}

/// Explores at random: mostly generated actions and deliveries, with lost,
/// copied, delayed and crashed messages, timers, restarts and partitions.
pub type Generate = fn(&mut Prng, &World) -> Action;

pub struct Explorer {
    prng: Prng,
    generate: Generate,
}

impl Explorer {
    pub fn new(seed: u64, generate: Generate) -> Self {
        Self {
            prng: Prng::new(seed ^ 0xD1CE_0000),
            generate,
        }
    }

    fn fate(&mut self, msg: Option<&Action>) -> Delivery {
        if !msg.is_some_and(crashable) {
            return Delivery::default();
        }
        let prng = &mut self.prng;
        Delivery {
            calls: (0..3)
                .map(|_| {
                    if prng.chance(4) {
                        CallFate::TimeOut
                    } else {
                        CallFate::Answer
                    }
                })
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .skip_while(|fate| *fate == CallFate::Answer)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect(),
            crash_after_commit: prng.chance(8).then(|| 1 + prng.below(2) as u32),
            drop_response: prng.chance(8),
        }
    }
}

impl Driver<SimModel> for Explorer {
    fn choose(
        &mut self,
        world: &sim::World<SimModel>,
        offers: &[Offer<Node, Input>],
    ) -> Result<Option<Choice>, String> {
        let pick = |index: usize| Choice {
            index,
            ..Choice::default()
        };
        if let [only] = offers
            && matches!(only.action, sim::Action::Heal)
        {
            return Ok(Some(pick(0)));
        }
        let find = |want: fn(&sim::Action<Node, Input>) -> bool| -> Vec<usize> {
            offers
                .iter()
                .enumerate()
                .filter(|(_, offer)| want(&offer.action))
                .map(|(index, _)| index)
                .collect()
        };
        let deliveries = find(|action| matches!(action, sim::Action::Deliver(_)));
        let roll = self.prng.below(100);
        if !deliveries.is_empty() && roll < 60 {
            let mut racing: Vec<usize> = deliveries
                .iter()
                .copied()
                .filter(|&index| {
                    let sim::Action::Deliver(id) = offers[index].action else {
                        return false;
                    };
                    world.net().get(id).is_some_and(|message| {
                        world
                            .model
                            .with_world(|inner| crate::race::can_race(&inner.env, &message.body))
                    })
                })
                .collect();
            if racing.len() >= 2 && self.prng.chance(30) {
                let count = 2 + self.prng.below(racing.len().min(3) - 1);
                let mut parts = Vec::with_capacity(count);
                for _ in 0..count {
                    let index = racing.remove(self.prng.below(racing.len()));
                    parts.push(Part {
                        index,
                        fate: Some(Delivery {
                            drop_response: self.prng.chance(8),
                            ..Delivery::default()
                        }),
                        payload: None,
                    });
                }
                let first = parts.remove(0);
                return Ok(Some(Choice {
                    index: first.index,
                    fate: first.fate,
                    with: parts,
                    ..Choice::default()
                }));
            }
            let index = self.prng.pick(&deliveries);
            let sim::Action::Deliver(id) = offers[index].action else {
                return Ok(Some(pick(index)));
            };
            let msg = world.net().get(id).map(|message| message.body.clone());
            let variant = self.prng.below(100);
            let label_index = |verb: &str| {
                let suffix = offers[index]
                    .label
                    .strip_prefix("deliver")
                    .unwrap_or_default();
                offers
                    .iter()
                    .position(|offer| offer.label == format!("{verb}{suffix}"))
            };
            let alternative = match variant {
                0..=3 => label_index("drop"),
                4..=7 => label_index("duplicate"),
                8..=13 => label_index("delay"),
                _ => None,
            };
            if let Some(index) = alternative {
                return Ok(Some(pick(index)));
            }
            return Ok(Some(Choice {
                index,
                fate: Some(self.fate(msg.as_ref())),
                ..Choice::default()
            }));
        }
        let fires = find(|action| matches!(action, sim::Action::Fire(_)));
        if !fires.is_empty() && roll < 75 {
            return Ok(Some(pick(self.prng.pick(&fires))));
        }
        let reconnects = find(|action| matches!(action, sim::Action::Reconnect(_)));
        if !reconnects.is_empty() && self.prng.chance(40) {
            return Ok(Some(pick(self.prng.pick(&reconnects))));
        }
        if self.prng.chance(3) {
            let restarts: Vec<usize> =
                find(|action| matches!(action, sim::Action::Restart(Node::Replica(_))));
            if !restarts.is_empty() {
                return Ok(Some(pick(self.prng.pick(&restarts))));
            }
        }
        if self.prng.chance(1) {
            let partitions =
                find(|action| matches!(action, sim::Action::Partition(Node::Replica(_))));
            if !partitions.is_empty() {
                return Ok(Some(pick(self.prng.pick(&partitions))));
            }
        }
        if self.prng.chance(5) {
            let advances = find(|action| matches!(action, sim::Action::Advance(_)));
            if let Some(&index) = advances.first() {
                return Ok(Some(pick(index)));
            }
        }
        let Some(index) = offers
            .iter()
            .position(|offer| matches!(offer.action, sim::Action::Input(Input::Act)))
        else {
            return Ok(Some(pick(0)));
        };
        let action = world
            .model
            .with_world(|inner| (self.generate)(&mut self.prng, inner));
        let payload = serde_json::to_string(&action).map_err(|error| error.to_string())?;
        Ok(Some(Choice {
            index,
            payload: Some(payload),
            ..Choice::default()
        }))
    }
}

/// The result of one machine-simulator run.
pub struct ChoiceRun {
    pub result: Result<sim::Outcome, sim::Failure>,
    pub trace: Trace,
    pub coverage: Vec<&'static str>,
}

fn config(seed: u64, steps: u64) -> Config {
    Config {
        seed,
        step_limit: steps,
        horizon: Duration::hours(HEAL_HORIZON_HOURS),
    }
}

pub(crate) fn start(seed: u64, steps: u64) -> Result<sim::World<SimModel>, sim::Failure> {
    let model = SimModel::new(seed).map_err(|failure| sim::Failure {
        kind: FailureKind::Safety,
        reason: reason(&failure),
        trace: Trace {
            seed,
            steps: Vec::new(),
        },
    })?;
    Ok(schedule(model, seed, steps))
}

/// The simulator over `model`, with the world's periodic work scheduled.
fn schedule(model: SimModel, seed: u64, steps: u64) -> sim::World<SimModel> {
    let now = model.now();
    let mut world = sim::World::new(model, now, config(seed, steps));
    for tick in Tick::ALL {
        world.after(tick.every(), tick.label(), tick);
    }
    world
}

fn finish(
    world: Result<sim::World<SimModel>, sim::Failure>,
    run: impl FnOnce(&mut sim::World<SimModel>) -> Result<sim::Outcome, sim::Failure>,
) -> ChoiceRun {
    match world {
        Ok(mut world) => {
            let result = run(&mut world);
            ChoiceRun {
                result,
                trace: world.trace().clone(),
                coverage: world.model.coverage(),
            }
        }
        Err(failure) => ChoiceRun {
            trace: failure.trace.clone(),
            result: Err(failure),
            coverage: Vec::new(),
        },
    }
}

/// A random run of `steps` steps, then healing and the liveness check.
pub fn explore_choices(seed: u64, steps: u64, generate: Generate) -> ChoiceRun {
    finish(start(seed, steps), |world| {
        sim::run(world, &mut Explorer::new(seed, generate))
    })
}

/// The result of one action-driven run.
pub struct ActionRun {
    /// The actions taken, up to and including the one that failed.
    pub actions: Vec<Action>,
    pub result: Result<(), Failure>,
    pub coverage: Vec<&'static str>,
}

/// Takes the actions `next` yields, one at a time. Each is injected as an input
/// with default delivery fates, and the messages it sends are delivered before
/// the next one is taken.
struct Actions<F> {
    next: F,
    taken: Vec<Action>,
}

impl<F: FnMut(&SimModel) -> Option<Action>> Driver<SimModel> for Actions<F> {
    fn choose(
        &mut self,
        world: &sim::World<SimModel>,
        offers: &[Offer<Node, Input>],
    ) -> Result<Option<Choice>, String> {
        let find = |want: fn(&sim::Action<Node, Input>) -> bool| {
            offers.iter().position(|offer| want(&offer.action))
        };
        if let Some(index) = find(|action| matches!(action, sim::Action::Deliver(_))) {
            return Ok(Some(Choice {
                index,
                ..Choice::default()
            }));
        }
        let Some(action) = (self.next)(&world.model) else {
            return Ok(None);
        };
        let index = find(|action| matches!(action, sim::Action::Input(Input::Act)))
            .ok_or_else(|| "no input is on offer".to_owned())?;
        let payload = serde_json::to_string(&action).map_err(|error| error.to_string())?;
        self.taken.push(action);
        Ok(Some(Choice {
            index,
            payload: Some(payload),
            ..Choice::default()
        }))
    }
}

/// Runs the actions `next` yields against a world from `seed`, checking the
/// properties after each. Stops at the first failure, or when `next` is done.
/// Racing work runs in the order the first ready task goes first.
pub fn run_actions(seed: u64, next: impl FnMut(&SimModel) -> Option<Action>) -> ActionRun {
    let mut model = match SimModel::new(seed) {
        Ok(model) => model,
        Err(failure) => {
            return ActionRun {
                actions: Vec::new(),
                result: Err(failure),
                coverage: Vec::new(),
            };
        }
    };
    model.use_picker(Box::new(|| -> Box<dyn Picker> { Box::new(FirstReady) }));
    let mut world = schedule(model, seed, u64::MAX);
    let mut driver = Actions {
        next,
        taken: Vec::new(),
    };
    let result = match sim::run(&mut world, &mut driver) {
        Ok(_) => Ok(()),
        Err(failure) => Err(world.model.take_failure(failure)),
    };
    ActionRun {
        actions: driver.taken,
        result,
        coverage: world.model.coverage(),
    }
}

/// Follows a recorded trace, then heals once it runs out, so a saved trace is
/// held to the liveness check whether or not it recorded the `heal` step.
struct ReplayThenHeal<'a>(Replay<'a>);

impl Driver<SimModel> for ReplayThenHeal<'_> {
    fn choose(
        &mut self,
        world: &sim::World<SimModel>,
        offers: &[Offer<Node, Input>],
    ) -> Result<Option<Choice>, String> {
        if !self.0.is_done() {
            return self.0.choose(world, offers);
        }
        match offers {
            [only] if matches!(only.action, sim::Action::Heal) => Ok(Some(Choice::default())),
            _ => Ok(None),
        }
    }
}

/// Replays a recorded choice trace, then heals.
pub fn replay_choices(trace: &Trace) -> ChoiceRun {
    let steps = trace
        .steps
        .iter()
        .filter(|step| {
            matches!(
                step,
                sim::Step::Offer { label, .. } if label != "heal"
            )
        })
        .count() as u64;
    finish(start(trace.seed, steps), |world| {
        sim::run(world, &mut ReplayThenHeal(Replay::new(trace)))
    })
}

/// The property a failure names: the text before ` failed`.
pub fn property_of(failure: &sim::Failure) -> String {
    match failure.kind {
        FailureKind::NoConvergence => "no-convergence".to_owned(),
        FailureKind::Driver if !failure.reason.contains(" failed") => "driver".to_owned(),
        _ => failure
            .reason
            .split(" failed")
            .next()
            .unwrap_or_default()
            .to_owned(),
    }
}

/// Follows a trace but skips recorded steps that aren't on offer, so a trace
/// with steps removed still runs. Used to shrink.
struct Lenient<'a> {
    steps: &'a [sim::Step],
    at: usize,
}

impl Driver<SimModel> for Lenient<'_> {
    fn choose(
        &mut self,
        _world: &sim::World<SimModel>,
        offers: &[Offer<Node, Input>],
    ) -> Result<Option<Choice>, String> {
        while let Some(step) = self.steps.get(self.at) {
            self.at += 1;
            let sim::Step::Offer {
                label,
                fate,
                payload,
                with,
            } = step
            else {
                continue;
            };
            let mut picks = Vec::new();
            while let Some(sim::Step::Pick { label, index }) = self.steps.get(self.at) {
                picks.push((label.clone(), *index));
                self.at += 1;
            }
            if let Some(index) = offers.iter().position(|offer| offer.label == *label) {
                let with = with
                    .iter()
                    .filter_map(|part| {
                        let index = offers.iter().position(|offer| offer.label == part.label)?;
                        Some(Part {
                            index,
                            fate: part.fate.clone(),
                            payload: part.payload.clone(),
                        })
                    })
                    .collect();
                return Ok(Some(Choice {
                    index,
                    fate: fate.clone(),
                    payload: payload.clone(),
                    picks,
                    with,
                }));
            }
        }
        Ok(None)
    }
}

/// Removes offers while the trace still fails `property`, and returns the
/// trace the shortest failing run recorded.
pub fn shrink_choices(trace: &Trace, property: &str) -> Trace {
    let mut best = trace.clone();
    let mut index = best.steps.len();
    while index > 0 {
        index -= 1;
        if !matches!(best.steps.get(index), Some(sim::Step::Offer { .. })) {
            continue;
        }
        let mut end = index + 1;
        while matches!(best.steps.get(end), Some(sim::Step::Pick { .. })) {
            end += 1;
        }
        let mut candidate = best.clone();
        candidate.steps.drain(index..end);
        let offers = candidate
            .steps
            .iter()
            .filter(|step| matches!(step, sim::Step::Offer { .. }))
            .count() as u64;
        let run = finish(start(candidate.seed, offers.max(1)), |world| {
            sim::run(
                world,
                &mut Lenient {
                    steps: &candidate.steps,
                    at: 0,
                },
            )
        });
        if let Err(failure) = &run.result
            && property_of(failure) == property
        {
            best = run.trace;
            index = index.min(best.steps.len());
        }
    }
    best
}

/// After a delivery crashed or timed out, reads back what the depot holds
/// for what the action touched.
pub(crate) async fn resync(
    env: &mut crate::env::Env,
    audit: &mut AuditLedger,
) -> Result<(), Failure> {
    let intent = env.end_solo();
    let depot = Arc::clone(&env.depot());
    let fail = |error: mttx_depot::Error| Failure::new("resync", error.to_string());
    let tenants = depot.tenant_list(true).await.map_err(fail)?;
    let now = env.now_unix();
    for row in tenants {
        let id = row.id.clone();
        if env.is_home(id.as_str()) {
            continue;
        }
        let index = match env.tenant_index_where(|tenant| tenant.id == id && !tenant.purged) {
            Some(index) => index,
            None => {
                let Some(crate::world::Intent::Creation {
                    id: created,
                    actor,
                    created_by,
                }) = &intent
                else {
                    continue;
                };
                if *created != id {
                    continue;
                }
                let Some(created_by) = *created_by else {
                    return Err(Failure::new(
                        "tenant-creators",
                        format!(
                            "tenant {id} exists after a creation with a grant the server mustn't trust"
                        ),
                    ));
                };
                let genesis = crate::properties::stored::deployment_ids(&depot, &id)
                    .await
                    .map_err(fail)?
                    .into_iter()
                    .next()
                    .ok_or_else(|| {
                        Failure::new("resync", format!("tenant {id} has no deployment"))
                    })?;
                let model = TenantModel::genesis(id.clone(), genesis, *actor, created_by);
                match env.tenant_index_where(|tenant| tenant.id == id) {
                    Some(index) => *env.tenant_mut(index) = model,
                    None => env.push_tenant(model),
                }
                audit.expect_created(env, &id, created_by);
                env.cover("crash-created-tenant");
                env.tenant_count() - 1
            }
        };
        let mut ids = crate::properties::stored::deployment_ids(&depot, &row.id)
            .await
            .map_err(fail)?;
        ids.retain(|id| env.tenant(index).deployment_by_id(id).is_none());
        for id in ids {
            match &intent {
                Some(crate::world::Intent::Deployment { tenant, deployment })
                    if *tenant == index =>
                {
                    env.tenant_mut(index).record_deployment(id, deployment);
                }
                _ => {
                    return Err(Failure::new(
                        "resync",
                        format!(
                            "the depot holds {id} of {} that the model didn't send",
                            row.id
                        ),
                    ));
                }
            }
        }
        let active = row
            .active_deployment
            .as_ref()
            .and_then(|id| env.tenant(index).deployment_by_id(id))
            .map(|deployment| deployment.version);
        let tenant = env.tenant_mut(index);
        tenant.active = active;
        tenant.domain = row.domain.is_some();
        match (row.deleted_at.is_some(), tenant.deleted_at.is_some()) {
            (true, false) => tenant.deleted_at = Some(now),
            (false, true) => tenant.deleted_at = None,
            _ => {}
        }
        for device in tenant.devices.iter_mut() {
            let Some(server_id) = device.server().map(|server| server.id.clone()) else {
                continue;
            };
            let device_id = DeviceId::parse(&server_id)
                .map_err(|error| Failure::new("resync", error.to_string()))?;
            let reader = mttx_authz::testing::mint::<mttx_authz::DevicesRead, _, _>(
                mttx_authz::Identity::new(
                    mttx_authz::CallerIdentity {
                        actor: mttx_domain::Actor {
                            provider: "sim".to_owned(),
                            subject: "sim".to_owned(),
                            email: None,
                        },
                        claims: std::collections::BTreeMap::new(),
                    },
                    mttx_domain::audit::Credential::Cookie,
                    None,
                    None,
                    None,
                ),
                mttx_authz::Tenant { id: row.id.clone() },
            );
            let Some(bound) = depot.device_bind(&reader, &device_id).await.map_err(fail)? else {
                continue;
            };
            let actions = depot.device_action_list(&bound).await.map_err(fail)?;
            for action in actions {
                let CommandKind::Action(kind) = action.action_type else {
                    continue;
                };
                let id = action.id.to_string();
                match device.actions.iter_mut().find(|known| known.id == id) {
                    Some(known) => known.state = action.state,
                    None => device.actions.push(ActionModel {
                        id,
                        kind,
                        state: action.state,
                    }),
                }
            }
        }
    }
    Ok(())
}

/// Runs one periodic job.
pub(crate) async fn tick(
    env: &mut crate::env::Env,
    services: &mut ServicesWorld,
    apple: &mut AppleWorld,
    audit: &mut AuditLedger,
    tick: Tick,
) -> Result<(), Failure> {
    match tick {
        Tick::Purge => {
            crate::lifecycle::run_job(env, audit, 0, Job::Purge).await?;
        }
        Tick::Sweep => {
            crate::lifecycle::run_job(env, audit, 0, Job::Sweep).await?;
        }
        Tick::Worker => {
            crate::lifecycle::run_job(env, audit, 0, Job::Worker).await?;
        }
        Tick::AndroidCheckIn => {
            for tenant in 0..env.tenant_count() {
                for device in 0..env.tenant(tenant).platform_count(DevicePlatform::Android) {
                    let Some(index) = env
                        .tenant(tenant)
                        .device_index(DevicePlatform::Android, device)
                    else {
                        continue;
                    };
                    let model = &env.tenant(tenant).devices[index];
                    if model.unenrolled() || model.android().abandoned {
                        continue;
                    }
                    crate::world::check_in(env, services, 0, tenant, device, false).await?;
                }
            }
        }
        Tick::AppleCheckIn => apple.apple_tick(env).await?,
    }
    env.background().settle().await;
    Ok(())
}
