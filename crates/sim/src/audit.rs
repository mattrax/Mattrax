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
use crate::state::tenant::TenantModel;
use crate::world::World;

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
    /// The refusals the server answered since the last check: the tenant, and the route refused.
    pub(crate) refusals: RefCell<Vec<(TenantId, String)>>,
}

impl AuditLedger {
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

impl World {
    /// The Mattrax SSO identity of the server, which signs in its Mattrax accounts.
    pub(crate) fn server_mattrax_identity(&self) -> String {
        self.env
            .replicas
            .iter()
            .find_map(|replica| replica.state.mattrax_identity())
            .unwrap_or_default()
    }

    /// The key of a person who signed in through the people's provider.
    pub(crate) fn person(&self, actor: Actor) -> String {
        person_key(&self.people_identity(), actor.email().as_str())
    }

    /// Each tenant's model as it is before a step.
    pub(crate) fn audit_marks(&self) -> Vec<Mark> {
        *self.audit.before_step.borrow_mut() = (0..self.env.tenants.len())
            .map(|index| self.env.tenants[index].administrators())
            .collect();
        self.audit.approvals_recorded.set(false);
        self.env.tenants.iter().map(Mark::of).collect()
    }

    /// Records the changes each tenant made since `marks`, all by `doer`.
    pub(crate) fn expect_marked(&mut self, marks: &[Mark], doer: &Doer, approver: &Doer) {
        for (index, mark) in marks.iter().enumerate() {
            self.expect_changes(index, mark, doer, approver);
        }
    }

    /// Who an action's committed changes are made by.
    pub(crate) fn doer_of(&self, action: &crate::trace::Action) -> Doer {
        use crate::apple::AppleAction;
        use crate::trace::{Action, Job};
        match action {
            Action::Approve { actor, .. }
            | Action::DeleteTenant { actor, .. }
            | Action::RestoreTenant { actor, .. }
            | Action::QueueDeviceAction { actor, .. }
            | Action::CancelDeviceAction { actor, .. } => Doer::Person(self.person(*actor)),
            Action::EnrollAndroid { .. } | Action::CheckIn { .. } => Doer::Device,
            Action::Ci(CiAction::Call { token, .. }) => Doer::Person(person_key(
                &format!(
                    "oidc-token:{}#{}",
                    token.issuer.url(),
                    token.audience.value()
                ),
                &token.subject.value(),
            )),
            Action::ConcurrentApprove { tenant, .. } => self
                .env
                .tenants
                .get(*tenant)
                .map_or(Doer::Unknown, |model| {
                    Doer::Person(self.person(model.creator))
                }),
            Action::RunJob {
                job: Job::Sweep, ..
            } => Doer::System(SystemTask::Sweep),
            Action::RunJob {
                job: Job::Worker, ..
            } => Doer::System(SystemTask::Approval),
            Action::Apple(AppleAction::QueueAction { actor, .. })
            | Action::Apple(AppleAction::CancelAction { actor, .. }) => {
                Doer::Person(self.person(*actor))
            }
            Action::Apple(AppleAction::EnableApple { tenant, .. }) => self
                .env
                .tenants
                .get(*tenant)
                .map_or(Doer::Unknown, |model| {
                    Doer::Person(self.person(model.creator))
                }),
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
        tenant: usize,
        before: &Mark,
        doer: &Doer,
        approver: &Doer,
    ) {
        let now = self.env.shared.clock.now();
        let model = &self.env.tenants[tenant];
        let mut found: Vec<(AuditKind, Names, String)> = Vec::new();
        if before.active != model.active
            && !self.audit.approvals_recorded.get()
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
            self.audit.committed.push(Expected {
                tenant: id.clone(),
                key: key(kind, &names, &acting),
                at: now,
            });
        }
    }

    /// Notes a response that refused a tenant route for lack of permission, from the route it
    /// was for. The server records one `auth.access_denied` event for each such refusal.
    pub(crate) fn note_refusal(&self, path: &str, status: u16, code: Option<&str>) {
        let refused = status == 403
            && matches!(
                code,
                Some("insufficient-permission" | "no-access" | "not-allowed")
            );
        let tenant = path
            .strip_prefix("/api/v1/tenants/")
            .and_then(|rest| rest.split(['/', '?']).next())
            .and_then(|id| TenantId::parse(id).ok());
        if let (true, Some(tenant)) = (refused, tenant) {
            self.audit.refusals.borrow_mut().push((tenant, route(path)));
        }
    }

    /// Records one `auth.access_denied` event for each refusal noted since the last check.
    pub(crate) fn take_refusals(&mut self) -> BTreeSet<TenantId> {
        for (path, code) in self.env.routers.take_refusals() {
            self.note_refusal(&path, 403, code.as_deref());
        }
        let refusals = std::mem::take(&mut *self.audit.refusals.borrow_mut());
        let tenants: BTreeSet<TenantId> =
            refusals.iter().map(|(tenant, _)| tenant.clone()).collect();
        for (tenant, path) in refusals {
            let now = self.env.shared.clock.now();
            self.audit.denials.push(Expected {
                tenant,
                key: key(AuditKind::AuthAccessDenied, &Names::default(), &path),
                at: now,
            });
        }
        tenants
    }

    /// Records a tenant's creation by `created_by`.
    pub(crate) fn expect_created(
        &mut self,
        tenant: &TenantId,
        created_by: crate::state::tenant::CreatedBy,
    ) {
        let now = self.env.shared.clock.now();
        let acting = match created_by {
            crate::state::tenant::CreatedBy::Secret => person_key(
                mttx_api_backend::identity::creation::SETUP_SECRET_PROVIDER,
                &mttx_api_backend::identity::creation::SecretHash::of(crate::creators::OPERATOR_SECRET)
                    .to_hex(),
            ),
            crate::state::tenant::CreatedBy::Account(actor) => {
                person_key(&self.server_mattrax_identity(), actor.email().as_str())
            }
        };
        self.audit.committed.push(Expected {
            tenant: tenant.clone(),
            key: key(AuditKind::TenantCreated, &Names::default(), &acting),
            at: now,
        });
    }

    /// Records the approval a racing request committed, by the tenant's creator, which is who the
    /// race sends.
    pub(crate) fn expect_approval(&mut self, tenant: usize, version: u32) {
        let model = &self.env.tenants[tenant];
        let Some(deployment) = model.deployment_id(version) else {
            return;
        };
        let acting = self.person(model.creator);
        let now = self.env.shared.clock.now();
        self.audit.committed.push(Expected {
            tenant: model.id.clone(),
            key: key(
                AuditKind::DeploymentApproved,
                &Names::deployment(deployment.to_string()),
                &acting,
            ),
            at: now,
        });
        self.audit.approvals_recorded.set(true);
    }

    /// Attaches a tailing client: starts the poller, then connects every live tenant. A trial with
    /// no client attached has no poller, so its idle time advances in large steps.
    pub(crate) fn open_tails(&mut self) -> Result<(), Failure> {
        if self.audit.poller.is_none() {
            self.start_poller();
        }
        self.refresh_tails()
    }

    /// Detaches the tailing client: stops the poller and forgets its connections.
    pub(crate) fn close_tails(&mut self) {
        self.audit.stop_poller();
        locked(&self.audit.tails).clear();
    }

    /// Connects an attached client to each live tenant that doesn't have a connection yet, and
    /// reports the first poll failure the poller saw. Does nothing with no client attached.
    pub(crate) fn refresh_tails(&mut self) -> Result<(), Failure> {
        if !self.audit.polling() {
            return Ok(());
        }
        let now = self.env.shared.clock.now();
        let mut tails = locked(&self.audit.tails);
        for model in self.env.tenants.iter().filter(|model| !model.purged) {
            tails.entry(model.id.clone()).or_insert_with(|| Tail {
                connected_at: now,
                follow: Follow::start(now, Start::Now),
                delivered: BTreeSet::new(),
            });
        }
        drop(tails);
        match std::mem::take(&mut *locked(&self.audit.errors))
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
    fn start_poller(&mut self) {
        let depot = Arc::clone(&self.env.shared.depot);
        let tails = Arc::clone(&self.audit.tails);
        let errors = Arc::clone(&self.audit.errors);
        self.audit.poller = Some(tokio::spawn(async move {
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
