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

use crate::base::failure::Failure;
use crate::base::people::Actor;
use crate::ci::CiAction;
use crate::env::Env;
use crate::state::tenant::TenantModel;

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
    pub(crate) purged_at: Option<Timestamp>,
}

impl AuditLedger {
    /// Records one `auth.access_denied` event for each refusal the server answered since the
    /// last check. A refusal is a 403 with a permission code on a tenant route.
    pub(crate) fn take_refusals(&mut self, env: &Env) -> BTreeSet<TenantId> {
        let refusals: Vec<(TenantId, String)> = env
            .take_refusals()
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
            let now = env.clock().now();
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
                        .server()
                        .map(|server| (server.id.clone(), server.state))
                })
                .collect(),
            actions: model
                .devices
                .iter()
                .filter_map(|device| device.server().map(|server| (device, server)))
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
        env.replicas()
            .find_map(|replica| replica.state.mattrax_identity())
            .unwrap_or_default()
    }

    /// The key of a person who signed in through the people's provider.
    pub(crate) fn person(&self, env: &Env, actor: Actor) -> String {
        person_key(&env.people_identity(), actor.email().as_str())
    }

    /// Each tenant's model as it is before a step.
    pub(crate) fn audit_marks(&self, env: &Env) -> Vec<Mark> {
        *self.before_step.borrow_mut() = (0..env.tenant_count())
            .map(|index| env.tenant(index).administrators())
            .collect();
        self.approvals_recorded.set(false);
        env.tenants().map(Mark::of).collect()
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
    pub(crate) fn doer_of(&self, env: &Env, action: &crate::trace::Action) -> Doer {
        use crate::apple::AppleAction;
        use crate::trace::{Action, Job};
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
                env.tenant_get(*tenant).map_or(Doer::Unknown, |model| {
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
                env.tenant_get(*tenant).map_or(Doer::Unknown, |model| {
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
        let now = env.clock().now();
        let model = &env.tenant(tenant);
        let mut found: Vec<(AuditKind, Names, String)> = Vec::new();
        if before.active != model.active
            && !self.approvals_recorded.get()
            && let Some(version) = model.active
            && let Some(deployment) = model.deployment_id(version)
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
            let Some(server) = device.server() else {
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
        created_by: crate::state::tenant::CreatedBy,
    ) {
        let now = env.clock().now();
        let acting = match created_by {
            crate::state::tenant::CreatedBy::Secret => person_key(
                mttx_api_backend::identity::creation::SETUP_SECRET_PROVIDER,
                &mttx_api_backend::identity::creation::SecretHash::of(
                    crate::creators::OPERATOR_SECRET,
                )
                .to_hex(),
            ),
            crate::state::tenant::CreatedBy::Account(actor) => {
                person_key(&self.server_mattrax_identity(env), actor.email().as_str())
            }
        };
        self.committed.push(Expected {
            tenant: tenant.clone(),
            key: key(AuditKind::TenantCreated, &Names::default(), &acting),
            at: now,
        });
    }

    /// Records the approval a racing request committed, by the tenant's creator, which is who the
    /// race sends.
    pub(crate) fn expect_approval(&mut self, env: &mut Env, tenant: usize, version: u32) {
        let model = &env.tenant(tenant);
        let Some(deployment) = model.deployment_id(version) else {
            return;
        };
        let acting = self.person(env, model.creator);
        let now = env.clock().now();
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
        let now = env.clock().now();
        let mut tails = locked(&self.tails);
        for model in env.tenants().filter(|model| !model.purged) {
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
        let depot = Arc::clone(&env.depot());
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
