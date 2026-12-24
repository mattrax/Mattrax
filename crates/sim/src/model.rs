//! The world as a [`mttx_machine::sim::Model`]: client requests are messages on
//! the simulator's network, so they can be delivered, lost, duplicated,
//! delayed or answered into the void, and a delivery can crash its replica
//! right after a commit. Periodic work runs on the simulator's timers, and
//! healing runs them for 97 hours before the liveness check.
//!
//! A run records a choice trace (`mttx_machine::sim::Trace`): every offer
//! taken, by label, with its fate, payload and scheduler picks. It replays
//! with [`replay_choices`].

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fmt;

use mttx_machine::sim::{
    self, CallFate, Choice, Config, Delivery, Driver, Env, FailureKind, Offer, Part, Picker,
    Replay, Scripted, Trace, Work,
};
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};

use crate::actions::{Action, DeviceActionKind, Job};
use crate::trial::{Prng, REPLICAS};
use crate::world::{ActionModel, ActionState, Failure, TenantModel, World};

/// How long healing runs: past the 72-hour heartbeat grace and a daily cron.
pub const HEAL_HORIZON_HOURS: i64 = 97;

/// The world's periodic work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tick {
    /// Every hour: heartbeats for linked tenants.
    Heartbeat,
    /// Every hour: purge tenants past their restore window.
    Purge,
    /// Every 15 minutes: re-run lost post-commit effects.
    Sweep,
    /// Every 30 minutes: the background worker.
    Worker,
    /// Once a day: Cloud Services' cron.
    ServicesCron,
    /// Every hour: each enrolled Android device syncs.
    AndroidCheckIn,
    /// Every 15 minutes: each enrolled Apple device checks in.
    AppleCheckIn,
}

impl Tick {
    const ALL: [Tick; 7] = [
        Tick::Heartbeat,
        Tick::Purge,
        Tick::Sweep,
        Tick::Worker,
        Tick::ServicesCron,
        Tick::AndroidCheckIn,
        Tick::AppleCheckIn,
    ];

    fn every(self) -> Duration {
        match self {
            Tick::Heartbeat | Tick::Purge | Tick::AndroidCheckIn => Duration::hours(1),
            Tick::Sweep | Tick::AppleCheckIn => Duration::minutes(15),
            Tick::Worker => Duration::minutes(30),
            Tick::ServicesCron => Duration::days(1),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Tick::Heartbeat => "heartbeat",
            Tick::Purge => "purge",
            Tick::Sweep => "sweep",
            Tick::Worker => "worker",
            Tick::ServicesCron => "services cron",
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
            | Action::RotateEnrollmentToken { .. }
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
        | Action::RotateEnrollmentToken { replica, .. }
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
            .shared
            .clock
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
            .block_on(world.quiet())
            .map_err(|failure| failure.to_string())
    }

    /// The coverage the run reached.
    pub fn coverage(&self) -> Vec<&'static str> {
        self.inner
            .borrow()
            .world
            .coverage()
            .iter()
            .copied()
            .collect()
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
        let current = inner.world.shared.clock.now().to_offset_date_time();
        let world = &mut inner.world;
        let result = self.rt.block_on(async {
            if env.now > current {
                let ahead = (env.now - current).unsigned_abs();
                tokio::time::advance(ahead).await;
                world.load_refresh_claims().await?;
            }
            let value = f(world).await?;
            world.quiet().await?;
            Ok(value)
        });
        env.advance_to(inner.world.shared.clock.now().to_offset_date_time());
        match result {
            Ok(value) => Some(value),
            Err(failure) => {
                inner.failure = Some(failure);
                None
            }
        }
    }
}

/// A tenant's ID, active version, deletion time and domain, as stored.
type TenantRow = (String, Option<i64>, Option<String>, Option<String>);

impl World {
    /// After a delivery crashed or timed out, reads back what the depot holds
    /// for what the action touched.
    pub(crate) async fn resync(&mut self, action: &Action) -> Result<(), Failure> {
        let pool = self.sqlite.pool();
        let fail = |error: mttx_sql::Error| Failure::new("resync", error.to_string());
        let rows: Vec<TenantRow> = mttx_sql::query_as(
            "SELECT id, active_version, deleted_at, domain FROM tenants ORDER BY created_at, id",
        )
        .fetch_all(pool)
        .await
        .map_err(fail)?;
        let now = self.now_unix();
        for (id, active, deleted_at, domain) in rows {
            if self.home.as_deref() == Some(id.as_str()) {
                continue;
            }
            let index = match self
                .tenants
                .iter()
                .position(|tenant| tenant.id == id && !tenant.purged)
            {
                Some(index) => index,
                None => {
                    let Action::CreateTenant {
                        actor,
                        replica,
                        creator,
                        ..
                    } = action
                    else {
                        continue;
                    };
                    let Some(created_by) = self.trusted_creator(*actor, *replica, *creator) else {
                        return Err(Failure::new(
                            "tenant-creators",
                            format!(
                                "tenant {id} exists after a creation with a grant the server mustn't trust"
                            ),
                        ));
                    };
                    let mut model = TenantModel::genesis(id.clone(), *actor, created_by);
                    model.deployments.clear();
                    match self.tenants.iter().position(|tenant| tenant.id == id) {
                        Some(index) => self.tenants[index] = model,
                        None => self.tenants.push(model),
                    }
                    self.coverage.insert("crash-created-tenant");
                    self.tenants.len() - 1
                }
            };
            let versions: Vec<(i64,)> = mttx_sql::query_as(
                "SELECT version FROM deployments WHERE tenant_id = ? ORDER BY version",
            )
            .bind(id.as_str())
            .fetch_all(pool)
            .await
            .map_err(fail)?;
            for (version,) in versions {
                let version = u32::try_from(version).unwrap_or(0);
                if self.tenants[index].deployment(version).is_some() {
                    continue;
                }
                let deployment = match action {
                    Action::Deploy {
                        grants,
                        max_devices,
                        extras,
                        ..
                    } if version > 1 => crate::world::DeploymentModel {
                        version,
                        access: crate::world::deploy_access(self.tenants[index].creator, grants),
                        android: true,
                        max_devices: *max_devices,
                        extras: extras.clone(),
                    },
                    _ => {
                        let creator = self.tenants[index].creator;
                        let created_by = self.tenants[index].created_by;
                        let mut genesis = TenantModel::genesis(id.clone(), creator, created_by);
                        genesis.deployments.remove(0)
                    }
                };
                self.tenants[index].deployments.push(deployment);
            }
            let tenant = &mut self.tenants[index];
            tenant.active = active.and_then(|version| u32::try_from(version).ok());
            tenant.domain = domain.is_some();
            match (deleted_at.is_some(), tenant.deleted_at.is_some()) {
                (true, false) => tenant.deleted_at = Some(now),
                (false, true) => tenant.deleted_at = None,
                _ => {}
            }
            let actions: Vec<(String, String, String, String)> = mttx_sql::query_as(
                "SELECT id, device_id, action_type, state FROM device_actions WHERE tenant_id = ?",
            )
            .bind(id.as_str())
            .fetch_all(pool)
            .await
            .map_err(fail)?;
            for (action_id, device_id, kind, state) in actions {
                let Some(device) = tenant
                    .devices
                    .iter_mut()
                    .find(|device| device.id == device_id)
                else {
                    continue;
                };
                let kind = match kind.as_str() {
                    "sync" => DeviceActionKind::Sync,
                    "restart" => DeviceActionKind::Restart,
                    "lock" => DeviceActionKind::Lock,
                    "unenroll" => DeviceActionKind::Unenroll,
                    _ => continue,
                };
                match device
                    .actions
                    .iter_mut()
                    .find(|known| known.id == action_id)
                {
                    Some(known) if state == "cancelled" => known.state = ActionState::Cancelled,
                    Some(_) => {}
                    None => device.actions.push(ActionModel {
                        id: action_id,
                        kind,
                        state: match state.as_str() {
                            "cancelled" => ActionState::Cancelled,
                            _ => ActionState::Queued,
                        },
                    }),
                }
            }
        }
        Ok(())
    }

    /// Runs one periodic job.
    pub(crate) async fn tick(&mut self, tick: Tick) -> Result<(), Failure> {
        match tick {
            Tick::Heartbeat => {
                for replica in 0..self.replicas.len() {
                    self.run_job(replica, Job::Heartbeat).await?;
                }
            }
            Tick::Purge => {
                self.run_job(0, Job::Purge).await?;
            }
            Tick::Sweep => {
                self.run_job(0, Job::Sweep).await?;
            }
            Tick::Worker => {
                self.run_job(0, Job::Worker).await?;
            }
            Tick::ServicesCron => self.services_daily_cron(),
            Tick::AndroidCheckIn => {
                for tenant in 0..self.tenants.len() {
                    for device in 0..self.tenants[tenant].devices.len() {
                        let model = &self.tenants[tenant].devices[device];
                        if model.unenrolled || model.abandoned {
                            continue;
                        }
                        self.check_in(0, tenant, device, false).await?;
                    }
                }
            }
            Tick::AppleCheckIn => self.apple_tick().await?,
        }
        self.shared.background.settle().await;
        Ok(())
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
                } if self.inner.get_mut().world.can_race(&msg) => {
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
                world.coverage.insert("duplicate-delivery");
            }
            world.gate.arm(None);
            let raced = world.race(&actions).await;
            let report = world.gate.disarm();
            let applied = raced?;
            let mut retry = Vec::with_capacity(applied.len());
            for ((_, delivery, _), applied) in racing.iter().zip(applied) {
                let lost = applied && delivery.drop_response;
                if lost && report.commits > 0 {
                    world.coverage.insert("response-dropped-after-commit");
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
        self.step(env, async |world: &mut World| world.tick(timer).await);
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
            inner.world.sched.set(make());
        } else if picks.is_empty() {
            let seed = inner.picks.next_u64();
            inner
                .world
                .sched
                .set(Box::new(RandomPicker(Prng::new(seed))));
        } else {
            inner.world.sched.set(Box::new(Scripted::new(picks)));
        }
    }

    fn take_picks(&mut self) -> Vec<(String, usize)> {
        self.inner.get_mut().world.sched.take_log()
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
            world.shared.idp.set_down(false);
            world.services.fake.set_down(false);
            world.outage = false;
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
            .block_on(world.converged())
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
                world.coverage.insert("duplicate-delivery");
            }
            let timeouts = delivery.calls.contains(&CallFate::TimeOut);
            world.shared.net.set_fates(delivery.calls.clone());
            world.outage = timeouts;
            world.gate.arm(delivery.crash_after_commit);
            let acted = world.act(&msg).await;
            let report = world.gate.disarm();
            world.shared.net.set_fates(Vec::new());
            let timed_out = !world.shared.net.take_timed_out().is_empty();
            world.outage = false;
            if report.crashed {
                world.coverage.insert("crash-after-commit");
                world.restart_replica(destination(&msg).unwrap_or(0))?;
                world.resync(&msg).await?;
                world.load_refresh_claims().await?;
                return Ok(true);
            }
            match acted {
                Ok(_) if delivery.drop_response => {
                    if report.commits > 0 {
                        world.coverage.insert("response-dropped-after-commit");
                    }
                    Ok(true)
                }
                Ok(_) => Ok(false),
                Err(_) if timed_out => {
                    world.coverage.insert("call-timed-out");
                    world.resync(&msg).await?;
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
pub struct Explorer {
    prng: Prng,
}

impl Explorer {
    pub fn new(seed: u64) -> Self {
        Self {
            prng: Prng::new(seed ^ 0xD1CE_0000),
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
                            .with_world(|inner| inner.can_race(&message.body))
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
            .with_world(|inner| crate::trial::generate(&mut self.prng, inner));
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
    let now = model.now();
    let mut world = sim::World::new(model, now, config(seed, steps));
    for tick in Tick::ALL {
        world.after(tick.every(), tick.label(), tick);
    }
    Ok(world)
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
pub fn explore_choices(seed: u64, steps: u64) -> ChoiceRun {
    finish(start(seed, steps), |world| {
        sim::run(world, &mut Explorer::new(seed))
    })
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

/// A trace saved under `regressions/`: a labelled choice trace through the
/// machine simulator, or a seed and the actions it took.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum Recorded {
    Choices(Trace),
    Actions(crate::trial::Trace),
}

/// What replaying a recorded trace did.
pub struct RecordedRun {
    pub result: Result<(), String>,
    pub coverage: BTreeSet<&'static str>,
}

impl Recorded {
    /// Replays the trace, healing at the end of a choice trace.
    pub fn replay(&self) -> RecordedRun {
        match self {
            Recorded::Choices(trace) => {
                let run = replay_choices(trace);
                RecordedRun {
                    result: match run.result {
                        Ok(outcome) if outcome.healed => Ok(()),
                        Ok(_) => Err("the trace stopped before healing".to_owned()),
                        Err(failure) => Err(failure.reason),
                    },
                    coverage: run.coverage.into_iter().collect(),
                }
            }
            Recorded::Actions(trace) => {
                let run = crate::trial::replay_run(trace.seed, &trace.actions);
                RecordedRun {
                    result: run.result.map_err(|failure| failure.to_string()),
                    coverage: run.coverage,
                }
            }
        }
    }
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
