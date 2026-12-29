//! The audit log as the model expects it. Each committed change the model records
//! expects the depot to hold one event for it, with the kind, the identifiers it is about and
//! the actor that made the change. Each request the model knows was refused expects one
//! `auth.access_denied` event. `properties/audit.rs` compares the depot's log with these
//! expectations, and checks the rest: no event crosses tenants, denials are real, purge
//! honours retention, and a tailing client sees every event committed while it was connected.

#![expect(
    clippy::disallowed_types,
    reason = "the locks guard plain data and are never held across an await"
)]

use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use std::collections::{BTreeMap, BTreeSet};
use tokio::task::JoinHandle;

use mttx_depot::CommandState;
use mttx_depot::{AuditCursor, Depot};
use mttx_domain::audit::{
    AuditActor, AuditData, AuditEvent, AuditFilter, AuditKind, Subjects, SystemTask,
    follow::{Follow, Start},
};
use mttx_domain::{AuditEventId, DeviceState, TenantId, Timestamp};

use crate::access::Actor;
use crate::access::Role;
use crate::reply::Failure;
use crate::run::trace::CiAction;
use crate::state::Env;
use crate::tenant::model::TenantModel;
use mttx_config_schema::DEFAULT_AUDIT_RETENTION_DAYS;
use mttx_depot::ObjectKind;
use mttx_domain::audit::query;

/// The kinds of change the model observes: the ones property 1 checks for exactly one event.
pub(crate) const OBSERVED: &[AuditKind] = &[
    AuditKind::TenantCreated,
    AuditKind::TenantDeleted,
    AuditKind::TenantRestored,
    AuditKind::DeploymentApproved,
    AuditKind::DeviceActionCreated,
    AuditKind::DeviceActionCancelled,
    AuditKind::DeviceEnrolled,
    AuditKind::DeviceUnenrolled,
];

/// The identifiers an event names, as text, so the model and the depot compare by the same names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Names {
    device: Option<String>,
    deployment: Option<String>,
    command: Option<String>,
    secret: Option<String>,
}

impl Names {
    pub(crate) fn of(subjects: &Subjects) -> Self {
        Self {
            device: subjects.device.as_ref().map(ToString::to_string),
            deployment: subjects.deployment.as_ref().map(ToString::to_string),
            command: subjects.command.as_ref().map(ToString::to_string),
            secret: subjects.secret.as_ref().map(ToString::to_string),
        }
    }

    fn device(id: &str) -> Self {
        Self {
            device: Some(id.to_owned()),
            ..Self::default()
        }
    }

    fn deployment(id: String) -> Self {
        Self {
            deployment: Some(id),
            ..Self::default()
        }
    }

    fn command(device: &str, action: &str) -> Self {
        Self {
            device: Some(device.to_owned()),
            command: Some(action.to_owned()),
            ..Self::default()
        }
    }
}

/// How often a tailing client polls: within the overlap, so no commit's window passes unread.
pub(crate) const TAIL_INTERVAL: Duration = Duration::from_secs(5);

/// The most events one page reads.
const TAIL_PAGE: u32 = 500;

/// The most pages one poll reads, as the stream bounds a poll. A pass with more continues on the next poll.
const TAIL_PAGES_PER_POLL: usize = 8;

pub(crate) fn locked<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Polls every connection once, as its stream does, with the stream's own follow rules: reads a
/// pass page by page from where the connection's follow says, and records what it delivers.
/// Returns the failure of the first read, or of an event delivered twice on one connection.
pub(crate) async fn poll_connections(
    depot: &Depot,
    tails: &Mutex<BTreeMap<TenantId, Tail>>,
) -> Result<(), String> {
    let due: Vec<(TenantId, Follow)> = locked(tails)
        .iter()
        .map(|(id, connection)| (id.clone(), connection.follow.clone()))
        .collect();
    for (id, mut follow) in due {
        let mut fresh = Vec::new();
        for _ in 0..TAIL_PAGES_PER_POLL {
            let read = follow.next_read();
            let after = read.after.map(|(at, id)| AuditCursor { at, id });
            let page = depot
                .audit_since(&id, &AuditFilter::All, read.from, after.as_ref(), TAIL_PAGE)
                .await
                .map_err(|error| error.to_string())?;
            let step = follow.accept(&page, page.len() == TAIL_PAGE as usize);
            fresh.extend(step.fresh);
            if !step.more {
                break;
            }
        }
        if let Some(connection) = locked(tails).get_mut(&id) {
            connection.follow = follow;
            for event in fresh {
                if !connection.delivered.insert(event.id.clone()) {
                    return Err(format!(
                        "a tail of tenant {id} delivered event {} twice",
                        event.id
                    ));
                }
            }
        }
    }
    Ok(())
}

/// The route a request named, without its query: how an `auth.access_denied` event is compared.
pub(crate) fn route(path: &str) -> String {
    path.split('?').next().unwrap_or(path).to_owned()
}

/// The route of an `auth.access_denied` event.
pub(crate) fn denial_route(event: &AuditEvent) -> Option<String> {
    match &event.data {
        AuditData::AuthAccessDenied { path, .. } => Some(route(path)),
        _ => None,
    }
}

/// The key an event is compared by: its kind, the names it is about, and its actor.
pub(crate) fn key(kind: AuditKind, names: &Names, acting: &str) -> String {
    format!("{} {names:?} {acting}", kind.as_str())
}

/// The key of an event the depot recorded.
pub(crate) fn event_key(event: &AuditEvent) -> String {
    key(
        event.data.kind(),
        &Names::of(&event.data.subjects()),
        &actor_key(&event.actor),
    )
}

/// A person signed in through `provider` as `subject`.
pub(crate) fn person_key(provider: &str, subject: &str) -> String {
    format!("person {provider} {subject}")
}

/// A managed device.
pub(crate) fn device_key(device: &str) -> String {
    format!("device {device}")
}

/// A background task.
pub(crate) fn system_key(task: SystemTask) -> String {
    format!("system {}", task.as_str())
}

/// The key of an actor the depot recorded. Credential and session are not part of who acted.
pub(crate) fn actor_key(actor: &AuditActor) -> String {
    match actor {
        AuditActor::Identity {
            provider, subject, ..
        } => person_key(provider, subject),
        AuditActor::Device { device, .. } => device_key(&device.to_string()),
        AuditActor::System { task } => system_key(*task),
    }
}

/// Who made a change the model records.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Doer {
    /// A person, by the key of their identity.
    Person(String),
    /// A device, acting through the device protocol.
    Device,
    /// A background task.
    System(SystemTask),
    /// An actor the model doesn't name yet. A change made by it is never expected, so it fails.
    Unknown,
}

impl Doer {
    fn acting(&self, device: Option<&str>) -> String {
        match self {
            Doer::Person(key) => key.clone(),
            Doer::Device => device_key(device.unwrap_or_default()),
            Doer::System(task) => system_key(*task),
            Doer::Unknown => "unknown".to_owned(),
        }
    }
}

/// One event the depot must hold, by its key, and when the change committed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Expected {
    pub(crate) tenant: TenantId,
    pub(crate) key: String,
    pub(crate) at: Timestamp,
}

/// What a tailing client has delivered so far, and when it connected.
#[derive(Clone, Debug)]
pub(crate) struct Tail {
    pub(crate) connected_at: Timestamp,
    pub(crate) follow: Follow,
    pub(crate) delivered: BTreeSet<AuditEventId>,
}

/// What the model expects the audit log to hold.
#[derive(Debug, Default)]
pub(crate) struct AuditLedger {
    /// The events of committed changes, one per change.
    pub(crate) committed: Vec<Expected>,
    /// The `auth.access_denied` events of refused requests, one per refusal.
    pub(crate) denials: Vec<Expected>,
    /// One tailing client per tenant, from the first step the tenant is seen.
    /// The tailing clients, shared with the poller task that reads them on a timer.
    /// The denials the forward check has judged, each once, against the state of the step that
    /// recorded it: later steps may grant the access the denial lacked.
    pub(crate) judged: BTreeSet<AuditEventId>,
    /// Whether this step's racing approvals recorded their own events, so the generic approval
    /// diff must not record the one it sees.
    pub(crate) approvals_recorded: Cell<bool>,
    /// Each tenant's administrators before the step being judged: a request that ran before the
    /// step's changes was judged against them, not against the changed state.
    pub(crate) before_step: RefCell<Vec<BTreeSet<Actor>>>,
    pub(crate) tails: Arc<Mutex<BTreeMap<TenantId, Tail>>>,
    /// Poll failures the poller saw, reported by the next check.
    pub(crate) errors: Arc<Mutex<Vec<String>>>,
    poller: Option<JoinHandle<()>>,
    /// Set by a purge in the step being checked: the time it ran.
    purged_at: Option<Timestamp>,
}

impl AuditLedger {
    /// Records one `auth.access_denied` event for each refusal the server answered since the
    /// last check. A refusal is a 403 with a permission code on a tenant route.
    pub(crate) fn take_refusals(&mut self, env: &Env) -> BTreeSet<TenantId> {
        let refusals: Vec<(TenantId, String)> = env
            .observe
            .take_refusals(&env.shared.routers)
            .into_iter()
            .filter_map(|(path, status, code)| {
                let refused = status == 403
                    && matches!(
                        code.as_deref(),
                        Some("insufficient-permission" | "no-access" | "not-allowed")
                    );
                let tenant = path
                    .strip_prefix("/api/v1/tenants/")
                    .and_then(|rest| rest.split(['/', '?']).next())
                    .and_then(|id| TenantId::parse(id).ok())?;
                (refused).then(|| (tenant, route(&path)))
            })
            .collect();
        let tenants: BTreeSet<TenantId> =
            refusals.iter().map(|(tenant, _)| tenant.clone()).collect();
        for (tenant, path) in refusals {
            let now = env.shared.clock.now();
            self.denials.push(Expected {
                tenant,
                key: key(AuditKind::AuthAccessDenied, &Names::default(), &path),
                at: now,
            });
        }
        tenants
    }

    /// Drops every expectation of a tenant, after its events are purged or its ID is reused.
    pub(crate) fn forget(&mut self, tenant: &TenantId) {
        self.committed.retain(|expected| &expected.tenant != tenant);
        self.denials.retain(|expected| &expected.tenant != tenant);
        locked(&self.tails).remove(tenant);
    }
}

/// The parts of a tenant the audit log records a change to, read before the change.
#[derive(Clone, Debug)]
pub(crate) struct Mark {
    active: Option<u32>,
    deleted: bool,
    devices: BTreeMap<String, DeviceState>,
    actions: BTreeMap<String, (String, CommandState)>,
}

impl Mark {
    pub(crate) fn of(model: &TenantModel) -> Self {
        Self {
            active: model.active,
            deleted: model.deleted_at.is_some(),
            devices: model
                .devices
                .iter()
                .filter_map(|device| {
                    device
                        .server
                        .as_ref()
                        .map(|server| (server.id.clone(), server.state))
                })
                .collect(),
            actions: model
                .devices
                .iter()
                .filter_map(|device| device.server.as_ref().map(|server| (device, server)))
                .flat_map(|(device, server)| {
                    device
                        .actions
                        .iter()
                        .map(move |action| (action.id.clone(), (server.id.clone(), action.state)))
                })
                .collect(),
        }
    }
}

impl AuditLedger {
    /// The Mattrax SSO identity of the server, which signs in its Mattrax accounts.
    pub(crate) fn server_mattrax_identity(&self, env: &Env) -> String {
        env.replicas
            .iter()
            .find_map(|replica| replica.state.mattrax_identity())
            .unwrap_or_default()
    }

    /// The key of a person who signed in through the people's provider.
    pub(crate) fn person(&self, env: &Env, actor: Actor) -> String {
        person_key(
            &env.replicas.people_identity(env.shared.config.provider),
            actor.email().as_str(),
        )
    }

    /// Each tenant's model as it is before a step.
    pub(crate) fn audit_marks(&self, env: &Env) -> Vec<Mark> {
        *self.before_step.borrow_mut() = (0..env.tenants.count())
            .map(|index| administrators(env.tenants.at(index)))
            .collect();
        self.approvals_recorded.set(false);
        (0..env.tenants.count())
            .map(|index| Mark::of(env.tenants.at(index)))
            .collect()
    }

    /// Records the changes each tenant made since `marks`, all by `doer`.
    pub(crate) fn expect_marked(
        &mut self,
        env: &mut Env,
        marks: &[Mark],
        doer: &Doer,
        approver: &Doer,
    ) {
        for (index, mark) in marks.iter().enumerate() {
            self.expect_changes(env, index, mark, doer, approver);
        }
    }

    /// Who an action's committed changes are made by.
    pub(crate) fn doer_of(&self, env: &Env, action: &crate::run::trace::Action) -> Doer {
        use crate::run::trace::AppleAction;
        use crate::run::trace::{Action, Job};
        match action {
            Action::Approve { actor, .. }
            | Action::DeleteTenant { actor, .. }
            | Action::RestoreTenant { actor, .. }
            | Action::QueueDeviceAction { actor, .. }
            | Action::CancelDeviceAction { actor, .. } => Doer::Person(self.person(env, *actor)),
            Action::EnrollAndroid { .. } | Action::CheckIn { .. } => Doer::Device,
            Action::Ci(CiAction::Call { token, .. }) => Doer::Person(person_key(
                &format!(
                    "oidc-token:{}#{}",
                    token.issuer.url(),
                    token.audience.value()
                ),
                &token.subject.value(),
            )),
            Action::ConcurrentApprove { tenant, .. } => {
                env.tenants.get(*tenant).map_or(Doer::Unknown, |model| {
                    Doer::Person(self.person(env, model.creator))
                })
            }
            Action::RunJob {
                job: Job::Sweep, ..
            } => Doer::System(SystemTask::Sweep),
            Action::RunJob {
                job: Job::Worker, ..
            } => Doer::System(SystemTask::Approval),
            Action::Apple(AppleAction::QueueAction { actor, .. })
            | Action::Apple(AppleAction::CancelAction { actor, .. }) => {
                Doer::Person(self.person(env, *actor))
            }
            Action::Apple(AppleAction::EnableApple { tenant, .. }) => {
                env.tenants.get(*tenant).map_or(Doer::Unknown, |model| {
                    Doer::Person(self.person(env, model.creator))
                })
            }
            Action::Apple(
                AppleAction::Enroll { .. }
                | AppleAction::TokenUpdate { .. }
                | AppleAction::CheckIn { .. }
                | AppleAction::CheckOut { .. },
            ) => Doer::Device,
            _ => Doer::Unknown,
        }
    }

    /// Records what changed in `tenant` since `before` as expected events, each made by `doer`.
    pub(crate) fn expect_changes(
        &mut self,
        env: &mut Env,
        tenant: usize,
        before: &Mark,
        doer: &Doer,
        approver: &Doer,
    ) {
        let now = env.shared.clock.now();
        let model = &env.tenants.at(tenant);
        let mut found: Vec<(AuditKind, Names, String)> = Vec::new();
        if before.active != model.active
            && !self.approvals_recorded.get()
            && let Some(version) = model.active
            && let Some(deployment) = model
                .deployment(version)
                .and_then(|deployment| deployment.id.clone())
        {
            found.push((
                AuditKind::DeploymentApproved,
                Names::deployment(deployment.to_string()),
                approver.acting(None),
            ));
        }
        if before.deleted != model.deleted_at.is_some() {
            let kind = if model.deleted_at.is_some() {
                AuditKind::TenantDeleted
            } else {
                AuditKind::TenantRestored
            };
            found.push((kind, Names::default(), doer.acting(None)));
        }
        for device in &model.devices {
            let Some(server) = device.server.as_ref() else {
                continue;
            };
            let previous = before.devices.get(&server.id).copied();
            let kind = match (previous, server.state) {
                (None, _) => Some(AuditKind::DeviceEnrolled),
                (Some(DeviceState::Enrolling), DeviceState::Enrolled) => {
                    Some(AuditKind::DeviceEnrolled)
                }
                (Some(was), DeviceState::Unenrolled) if was != DeviceState::Unenrolled => {
                    Some(AuditKind::DeviceUnenrolled)
                }
                _ => None,
            };
            if let Some(kind) = kind {
                found.push((
                    kind,
                    Names::device(&server.id),
                    if kind == AuditKind::DeviceEnrolled {
                        Doer::Device.acting(Some(&server.id))
                    } else {
                        doer.acting(Some(&server.id))
                    },
                ));
            }
            for action in &device.actions {
                let created = !before.actions.contains_key(&action.id);
                let cancelled = before
                    .actions
                    .get(&action.id)
                    .is_some_and(|(_, state)| *state != CommandState::Cancelled)
                    && action.state == CommandState::Cancelled;
                let names = Names::command(&server.id, &action.id);
                if created {
                    found.push((
                        AuditKind::DeviceActionCreated,
                        names,
                        doer.acting(Some(&server.id)),
                    ));
                } else if cancelled {
                    found.push((
                        AuditKind::DeviceActionCancelled,
                        names,
                        doer.acting(Some(&server.id)),
                    ));
                }
            }
        }
        let id = model.id.clone();
        for (kind, names, acting) in found {
            self.committed.push(Expected {
                tenant: id.clone(),
                key: key(kind, &names, &acting),
                at: now,
            });
        }
    }

    /// Records a tenant's creation by `created_by`.
    pub(crate) fn expect_created(
        &mut self,
        env: &mut Env,
        tenant: &TenantId,
        created_by: crate::tenant::model::CreatedBy,
    ) {
        let now = env.shared.clock.now();
        let acting = match created_by {
            crate::tenant::model::CreatedBy::Secret => person_key(
                mttx_api_backend::identity::creation::SETUP_SECRET_PROVIDER,
                &mttx_api_backend::identity::creation::SecretHash::of(
                    crate::access::OPERATOR_SECRET,
                )
                .to_hex(),
            ),
            crate::tenant::model::CreatedBy::Account(actor) => {
                person_key(&self.server_mattrax_identity(env), actor.email().as_str())
            }
        };
        self.committed.push(Expected {
            tenant: tenant.clone(),
            key: key(AuditKind::TenantCreated, &Names::default(), &acting),
            at: now,
        });
    }

    /// Records the tenants a read-back of the depot found created.
    pub(crate) fn expect_resynced(
        &mut self,
        env: &mut Env,
        created: Vec<(TenantId, crate::tenant::model::CreatedBy)>,
    ) {
        for (tenant, created_by) in created {
            self.expect_created(env, &tenant, created_by);
        }
    }

    /// Records the approval a racing request committed, by the tenant's creator, which is who the
    /// race sends.
    pub(crate) fn expect_approval(&mut self, env: &mut Env, tenant: usize, version: u32) {
        let model = &env.tenants.at(tenant);
        let Some(deployment) = model
            .deployment(version)
            .and_then(|deployment| deployment.id.clone())
        else {
            return;
        };
        let acting = self.person(env, model.creator);
        let now = env.shared.clock.now();
        self.committed.push(Expected {
            tenant: model.id.clone(),
            key: key(
                AuditKind::DeploymentApproved,
                &Names::deployment(deployment.to_string()),
                &acting,
            ),
            at: now,
        });
        self.approvals_recorded.set(true);
    }

    /// Attaches a tailing client: starts the poller, then connects every live tenant. A trial with
    /// no client attached has no poller, so its idle time advances in large steps.
    pub(crate) fn open_tails(&mut self, env: &mut Env) -> Result<(), Failure> {
        if self.poller.is_none() {
            self.start_poller(env);
        }
        self.refresh_tails(env)
    }

    /// Detaches the tailing client: stops the poller and forgets its connections.
    pub(crate) fn close_tails(&mut self) {
        self.stop_poller();
        locked(&self.tails).clear();
    }

    /// Connects an attached client to each live tenant that doesn't have a connection yet, and
    /// reports the first poll failure the poller saw. Does nothing with no client attached.
    pub(crate) fn refresh_tails(&mut self, env: &mut Env) -> Result<(), Failure> {
        if !self.polling() {
            return Ok(());
        }
        let now = env.shared.clock.now();
        let mut tails = locked(&self.tails);
        for model in env.tenants.iter().filter(|model| !model.purged) {
            tails.entry(model.id.clone()).or_insert_with(|| Tail {
                connected_at: now,
                follow: Follow::start(now, Start::Now),
                delivered: BTreeSet::new(),
            });
        }
        drop(tails);
        match std::mem::take(&mut *locked(&self.errors))
            .into_iter()
            .next()
        {
            Some(error) => Err(Failure::new("audit-read", error)),
            None => Ok(()),
        }
    }

    /// Starts the task that polls every connection each `TAIL_INTERVAL` of model time. The
    /// clock can jump further than the overlap in one step, so a poll per step would miss events.
    #[expect(
        clippy::disallowed_methods,
        reason = "the tailing client runs for as long as it is attached, as a replica's connection does; close_tails aborts it"
    )]
    fn start_poller(&mut self, env: &mut Env) {
        let depot = Arc::clone(&env.shared.depot);
        let tails = Arc::clone(&self.tails);
        let errors = Arc::clone(&self.errors);
        self.poller = Some(tokio::spawn(async move {
            loop {
                tokio::time::sleep(TAIL_INTERVAL).await;
                if let Err(error) = poll_connections(&depot, &tails).await {
                    locked(&errors).push(error);
                }
            }
        }));
    }
}

impl AuditLedger {
    /// Whether the tailing clients' poller is running: a standing client, not leftover work.
    pub(crate) fn polling(&self) -> bool {
        self.poller.is_some()
    }

    /// Stops the poller, so the final poll is the only read left.
    pub(crate) fn stop_poller(&mut self) {
        if let Some(poller) = self.poller.take() {
            poller.abort();
        }
    }
}

impl Drop for AuditLedger {
    fn drop(&mut self) {
        self.stop_poller();
    }
}

impl AuditLedger {
    /// Every event a tenant's log holds, oldest first.
    pub(crate) async fn audit_events(
        &self,
        env: &Env,
        tenant: &TenantId,
    ) -> Result<Vec<AuditEvent>, Failure> {
        let mut events = Vec::new();
        let mut cursor = None;
        loop {
            let page = env
                .shared
                .depot
                .audit_list(tenant, &AuditFilter::All, cursor, PAGE)
                .await
                .map_err(read_failure)?;
            events.extend(page.items);
            match page.next {
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
        events.reverse();
        Ok(events)
    }

    /// The audit log's properties, after every step.
    pub(crate) async fn check_audit(&mut self, env: &mut Env) -> Result<(), Failure> {
        self.take_refusals(env);
        if let Some(purged_at) = self.purged_at {
            self.purged_at = None;
            self.check_retention(env, purged_at).await?;
        }
        let mut logs: BTreeMap<TenantId, Vec<AuditEvent>> = BTreeMap::new();
        for index in 0..env.tenants.count() {
            let model = &env.tenants.at(index);
            let id = model.id.clone();
            if model.purged {
                self.forget(&id);
                continue;
            }
            let events = self.audit_events(env, &id).await?;
            if let Some(stray) = events.iter().find(|event| event.tenant != id) {
                return Err(Failure::new(
                    "audit-isolation",
                    format!(
                        "tenant {id}'s log holds an event of tenant {}",
                        stray.tenant
                    ),
                ));
            }
            self.check_committed(&id, &events)?;
            self.check_denials(env, index, &id, &events)?;
            logs.insert(id, events);
        }
        let pairs = isolation_pairs(logs.keys());
        let one: Vec<(TenantId, TenantId)> = if pairs.is_empty() {
            Vec::new()
        } else {
            vec![pairs[env.schedule.steps() % pairs.len()].clone()]
        };
        self.check_isolation(env, &logs, &one).await?;
        self.refresh_tails(env)
    }

    /// Every committed change the model observes has exactly one event in its tenant's log, with
    /// the same kind, names and actor. An event the model didn't expect is as much a failure.
    pub(crate) async fn purge_ran(&mut self, env: &mut Env) -> Result<(), Failure> {
        self.purged_at = Some(env.shared.clock.now());
        env.observe.cover("job-purge");
        resync_purged(env, true).await
    }

    fn check_committed(&self, id: &TenantId, events: &[AuditEvent]) -> Result<(), Failure> {
        let mut actual: Vec<String> = events
            .iter()
            .filter(|event| OBSERVED.contains(&event.data.kind()))
            .map(event_key)
            .collect();
        let mut expected: Vec<String> = self
            .committed
            .iter()
            .filter(|expected| &expected.tenant == id)
            .map(|expected| expected.key.clone())
            .collect();
        actual.sort();
        expected.sort();
        if actual == expected {
            return Ok(());
        }
        Err(Failure::new(
            "audit-committed",
            format!(
                "tenant {id}'s log is missing {:?} and holds unexpected {:?}",
                difference(&expected, &actual),
                difference(&actual, &expected),
            ),
        ))
    }

    /// Every denial the log holds was a real refusal, and every refusal the server gave a route
    /// the model drove is in the log.
    fn check_denials(
        &mut self,
        env: &mut Env,
        index: usize,
        id: &TenantId,
        events: &[AuditEvent],
    ) -> Result<(), Failure> {
        let denials: Vec<&AuditEvent> = events
            .iter()
            .filter(|event| event.data.kind() == AuditKind::AuthAccessDenied)
            .collect();
        if !denials.is_empty() {
            env.observe.cover("audit-denied");
        }
        let now = administrators(env.tenants.at(index));
        self.judge_forward(env, index, id, &denials, &now)?;
        let mut actual: Vec<String> = denials
            .iter()
            .filter_map(|event| denial_route(event))
            .map(|route| key(AuditKind::AuthAccessDenied, &Names::default(), &route))
            .collect();
        let mut expected: Vec<String> = self
            .denials
            .iter()
            .filter(|expected| &expected.tenant == id)
            .map(|expected| expected.key.clone())
            .collect();
        actual.sort();
        expected.sort();
        if actual == expected {
            return Ok(());
        }
        Err(Failure::new(
            "audit-denials",
            format!(
                "tenant {id}'s log is missing refusals {:?} and holds unexpected {:?}",
                difference(&expected, &actual),
                difference(&actual, &expected),
            ),
        ))
    }

    /// Judges the denials a step's refused requests produced, against the administrators the step
    /// began with: a request that ran before the step's own changes was refused by the old state.
    pub(crate) async fn judge_step(&mut self, env: &mut Env) -> Result<(), Failure> {
        let refused = self.take_refusals(env);
        let before = self.before_step.borrow().clone();
        for id in refused {
            let Some(index) = env.tenants.iter().position(|tenant| tenant.id == id) else {
                continue;
            };
            let events = self.audit_events(env, &id).await?;
            let admins = before.get(index).cloned().unwrap_or_default();
            let denials: Vec<&AuditEvent> = events
                .iter()
                .filter(|event| event.data.kind() == AuditKind::AuthAccessDenied)
                .collect();
            self.judge_forward(env, index, &id, &denials, &admins)?;
        }
        Ok(())
    }

    /// Judges each denial not judged yet: a denial of an administrator is a real refusal only when
    /// the actor administered the tenant both before the step and after it.
    fn judge_forward(
        &mut self,
        env: &mut Env,
        index: usize,
        id: &TenantId,
        denials: &[&AuditEvent],
        before: &BTreeSet<Actor>,
    ) -> Result<(), Failure> {
        let fresh: Vec<&AuditEvent> = denials
            .iter()
            .copied()
            .filter(|event| !self.judged.contains(&event.id))
            .collect();
        for event in &fresh {
            let Some(actor) = Actor::ALL
                .into_iter()
                .find(|actor| self.person(env, *actor) == actor_key(&event.actor))
            else {
                continue;
            };
            let permission = match &event.data {
                AuditData::AuthAccessDenied { permission, .. } => permission.as_deref(),
                _ => None,
            };
            let refused = match (env.role_of(actor, index), permission) {
                (Some(Role::Administrator), _) if before.contains(&actor) => {
                    Some("an administrator")
                }
                (Some(Role::SelfEnrollment), Some("devices:self-enroll")) => {
                    Some("a self-enrolling user refused self-enrollment")
                }
                _ => None,
            };
            if let Some(who) = refused {
                return Err(Failure::new(
                    "audit-denials",
                    format!("tenant {id} recorded a denial of {who}: {}", event.summary),
                ));
            }
        }
        self.judged
            .extend(fresh.iter().map(|event| event.id.clone()));
        Ok(())
    }

    /// A tenant's events never appear in another tenant's log, by ID, by a filter on one of its
    /// devices, or by a listing.
    async fn check_isolation(
        &self,
        env: &Env,
        logs: &BTreeMap<TenantId, Vec<AuditEvent>>,
        pairs: &[(TenantId, TenantId)],
    ) -> Result<(), Failure> {
        let now = env.shared.clock.now();
        for (id, other) in pairs {
            let Some(event) = logs.get(other).and_then(|events| events.first()) else {
                continue;
            };
            let found = env
                .shared
                .depot
                .audit_get(id, &event.id)
                .await
                .map_err(read_failure)?;
            if found.is_some() {
                return Err(Failure::new(
                    "audit-isolation",
                    format!("tenant {id} reads event {} of tenant {other}", event.id),
                ));
            }
            let Some(device) = event.data.subjects().device else {
                continue;
            };
            let filter = query::parse(&format!("device:{device}"), now)
                .map_err(|error| Failure::new("audit-isolation", error.to_string()))?;
            let page = env
                .shared
                .depot
                .audit_list(id, &filter, None, PAGE)
                .await
                .map_err(read_failure)?;
            if let Some(leaked) = page.items.first() {
                return Err(Failure::new(
                    "audit-isolation",
                    format!(
                        "tenant {id} lists event {} of tenant {other} for device {device}",
                        leaked.id
                    ),
                ));
            }
        }
        Ok(())
    }

    /// The retention of a tenant's active configuration, which the default when it sets none.
    async fn retention_days(&self, env: &Env, index: usize) -> Result<u32, Failure> {
        let model = &env.tenants.at(index);
        let Some(id) = model.active.and_then(|version| {
            model
                .deployment(version)
                .and_then(|deployment| deployment.id.clone())
        }) else {
            return Ok(DEFAULT_AUDIT_RETENTION_DAYS);
        };
        let fail = |message: String| Failure::new("audit-retention", message);
        let artefacts = env
            .shared
            .depot
            .deployment_artefacts(&model.id, &id)
            .await
            .map_err(read_failure)?
            .ok_or_else(|| fail(format!("deployment {id} of tenant {} is missing", model.id)))?;
        let key = mttx_api_backend::deploy::keys::object_key(
            &model.id,
            ObjectKind::Config,
            &artefacts.config,
        );
        let bytes = env
            .shared
            .storage
            .get(&key)
            .await
            .map_err(|error| fail(error.to_string()))?
            .ok_or_else(|| fail(format!("the configuration of deployment {id} is missing")))?;
        let config: mttx_config_schema::ResolvedConfig =
            serde_json::from_slice(&bytes).map_err(|error| fail(error.to_string()))?;
        Ok(mttx_config_schema::audit_retention_days(&config.tenant))
    }

    /// After a purge at `purged_at`, no event of a tenant is older than its retention, and the
    /// model stops expecting the events the purge removed.
    async fn check_retention(
        &mut self,
        env: &mut Env,
        purged_at: Timestamp,
    ) -> Result<(), Failure> {
        for index in 0..env.tenants.count() {
            let model = &env.tenants.at(index);
            if model.purged {
                continue;
            }
            let id = model.id.clone();
            let days = self.retention_days(env, index).await?;
            let cutoff = purged_at.add_days(-i64::from(days));
            let events = self.audit_events(env, &id).await?;
            if let Some(old) = events.iter().find(|event| event.at < cutoff) {
                return Err(Failure::new(
                    "audit-retention",
                    format!(
                        "tenant {id} keeps {days} days, but after the purge at {purged_at:?} still holds an event from {:?}",
                        old.at
                    ),
                ));
            }
            let before = self.committed.len() + self.denials.len();
            self.committed
                .retain(|expected| expected.tenant != id || expected.at >= cutoff);
            self.denials
                .retain(|expected| expected.tenant != id || expected.at >= cutoff);
            if self.committed.len() + self.denials.len() < before {
                env.observe.cover("audit-purged");
            }
        }
        Ok(())
    }

    /// Once the faults stop, every tailing client has delivered exactly the events committed
    /// while it was connected.
    pub(crate) async fn converged_audit(&mut self, env: &mut Env) -> Result<(), Failure> {
        self.refresh_tails(env)?;
        self.stop_poller();
        poll_connections(&env.shared.depot, &self.tails)
            .await
            .map_err(|error| Failure::new("audit-read", error))?;
        let tails: BTreeMap<TenantId, _> = locked(&self.tails).clone().into_iter().collect();
        let mut logs: BTreeMap<TenantId, Vec<AuditEvent>> = BTreeMap::new();
        for tenant in env.tenants.iter().filter(|tenant| !tenant.purged) {
            let events = self.audit_events(env, &tenant.id).await?;
            logs.insert(tenant.id.clone(), events);
        }
        let all = isolation_pairs(logs.keys());
        self.check_isolation(env, &logs, &all).await?;
        if tails
            .values()
            .any(|connection| !connection.delivered.is_empty())
        {
            env.observe.cover("audit-tail-delivered");
        }
        for (id, connection) in tails {
            let events = self.audit_events(env, &id).await?;
            let committed: Vec<AuditEventId> = events
                .iter()
                .filter(|event| event.at >= connection.connected_at)
                .map(|event| event.id.clone())
                .collect();
            let missing: Vec<&AuditEventId> = committed
                .iter()
                .filter(|id| !connection.delivered.contains(*id))
                .collect();
            let unexpected = connection
                .delivered
                .iter()
                .filter(|delivered| !committed.contains(delivered))
                .count();
            if !missing.is_empty() || unexpected > 0 {
                return Err(Failure::new(
                    "audit-tail",
                    format!(
                        "a tail of tenant {id} missed {missing:?} and delivered {unexpected} event(s) the log doesn't hold"
                    ),
                ));
            }
        }
        Ok(())
    }
}

/// The most events one read pages through at a time.
const PAGE: u32 = 500;

/// The entries of `left` that `right` doesn't account for, counting each entry as many times as it appears.
fn difference(left: &[String], right: &[String]) -> Vec<String> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for item in right {
        *counts.entry(item).or_default() += 1;
    }
    let mut extra = Vec::new();
    for item in left {
        match counts.get_mut(item.as_str()) {
            Some(count) if *count > 0 => *count -= 1,
            _ => extra.push(item.clone()),
        }
    }
    extra
}

fn read_failure(error: impl std::fmt::Display) -> Failure {
    Failure::new("audit-read", error.to_string())
}

/// Every ordered pair of distinct tenants, the pairs isolation is checked over.
fn isolation_pairs<'a>(ids: impl Iterator<Item = &'a TenantId>) -> Vec<(TenantId, TenantId)> {
    let ids: Vec<&TenantId> = ids.collect();
    ids.iter()
        .flat_map(|id| {
            ids.iter()
                .filter(move |other| *other != id)
                .map(move |other| ((*id).clone(), (*other).clone()))
        })
        .collect()
}

/// Marks the tenants a purge removed. A tenant may only go once its restore
/// window has passed; with `complete`, every such tenant must have gone.
pub(crate) async fn resync_purged(env: &mut Env, complete: bool) -> Result<(), Failure> {
    let now = env.shared.now_unix();
    for tenant in 0..env.tenants.count() {
        let Some(deleted_at) = env.tenants.at(tenant).deleted_at else {
            continue;
        };
        if env.tenants.at(tenant).purged {
            continue;
        }
        let id = env.tenants.at(tenant).id.clone();
        let present = env
            .shared
            .depot
            .tenant_record(&id)
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?
            .map(|record| record.tenant)
            .is_some();
        let age = now - deleted_at;
        if !present {
            if age < crate::run::config::RESTORE_WINDOW - 1 {
                return Err(Failure::new(
                    "purge-window",
                    format!("tenant {id} was purged {age}s after it was deleted"),
                ));
            }
            env.tenants.at_mut(tenant).purged = true;
            env.tenants.at_mut(tenant).domain = false;
            env.observe.cover("tenant-purged");
        } else if complete && age > crate::run::config::RESTORE_WINDOW + 1 {
            return Err(Failure::new(
                "purge-window",
                format!("tenant {id}, deleted {age}s ago, survived a purge"),
            ));
        }
    }
    Ok(())
}

/// The actors who are administrators of a tenant under its active configuration.
fn administrators(tenant: &TenantModel) -> BTreeSet<Actor> {
    Actor::ALL
        .into_iter()
        .filter(|actor| {
            tenant.live()
                && tenant
                    .active()
                    .and_then(|deployment| deployment.access.get(actor))
                    == Some(&Role::Administrator)
        })
        .collect()
}
