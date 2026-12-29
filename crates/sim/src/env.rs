//! The state every domain shares: the replicas, the people's sessions, the
//! model of tenants and what the trial records. Its fields are private, so the
//! domains reach them through the operations below.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use mttx_api_backend::state::ApiState;
use mttx_depot::Depot;
use mttx_domain::{Clock, Entropy, TenantId};
use mttx_storage::Storage;
use mttx_testkit::Credential;

use crate::base::config::WorldConfig;
use crate::base::failure::Failure;
use crate::base::people::Actor;
use crate::base::seams::Background;
use crate::cli::Routers;
use crate::fakes::dns::Dns;
use crate::faults::{CrashGate, Sched};
use crate::idp::SimIdp;
use crate::net::Net;
use crate::state::tenant::TenantModel;
use crate::world::{CliModel, Intent, Replica, Session, Shared};
use mttx_api_backend::Authority;

/// The state every domain shares: the replicas, the people's sessions, the
/// model of tenants, and what the trial records.
pub(crate) struct Env {
    shared: Shared,
    replicas: Vec<Replica>,
    /// Each actor's sessions that haven't ended. Some may be unusable for now:
    /// stale while the IdP is down.
    actors: BTreeMap<Actor, Vec<Session>>,
    /// Sessions that were signed out. None of them may ever work again.
    signed_out: Vec<(Actor, Credential)>,
    /// Sessions the server ended on its own: too old, or refused by the IdP.
    ended: Vec<(Actor, Credential)>,
    /// Every secret ever issued. No response may contain one.
    secrets: Vec<String>,
    tenants: Vec<TenantModel>,
    /// In worlds whose people sign in through a tenant provider, the tenant
    /// their sessions come from. No action touches it, and no actor has
    /// access to it, as a tenant another team runs on the same server.
    home: Option<TenantId>,
    /// The replicas' routers, as the CLI's network sees them.
    routers: Arc<Routers>,
    clis: BTreeMap<Actor, CliModel>,
    coverage: BTreeSet<&'static str>,
    /// The seed the world was built from.
    seed: u64,
    /// The secret hashes of sessions the server will refresh on their next
    /// request whose refresh another request has claimed.
    refresh_claims: BTreeSet<String>,
    /// The secret hashes of sessions whose stored claims are due a refresh.
    due: BTreeSet<String>,
    /// Steps applied so far. Rotates the replica that answers denied probes.
    steps: usize,
    /// Whether the step being run injected an outage, so a 503 is expected.
    outage: bool,
    /// The last check of the Cloud Services allowance.
    allowance_checked: Option<crate::properties::AllowanceCheck>,
    /// Counts commits and crashes a delivery after its k-th.
    gate: Arc<CrashGate>,
    /// The solo request in flight whose reply the model hasn't read back. A call
    /// that times out, or a crash after a commit, leaves it for resync.
    intent: Option<Intent>,
    /// Interleaves concurrent steps and records the picks.
    sched: Sched,
    /// Every transition a machine built, and whether its table allows it.
    observed: Rc<RefCell<Vec<mttx_machine::observe::Observed>>>,
    /// The DNS resolver the server verifies domains with.
    dns: Arc<Dns>,
}

impl Env {
    pub(crate) fn cover(&mut self, label: &'static str) {
        self.coverage.insert(label);
    }

    pub(crate) fn covered(&self) -> &BTreeSet<&'static str> {
        &self.coverage
    }

    pub(crate) fn tenant(&self, index: usize) -> &TenantModel {
        &self.tenants[index]
    }

    pub(crate) fn tenant_mut(&mut self, index: usize) -> &mut TenantModel {
        &mut self.tenants[index]
    }

    pub(crate) fn tenant_get(&self, index: usize) -> Option<&TenantModel> {
        self.tenants.get(index)
    }

    pub(crate) fn tenant_slice(&self) -> &[TenantModel] {
        &self.tenants
    }

    pub(crate) fn tenant_count(&self) -> usize {
        self.tenants.len()
    }

    pub(crate) fn tenants(&self) -> std::slice::Iter<'_, TenantModel> {
        self.tenants.iter()
    }

    pub(crate) fn push_tenant(&mut self, tenant: TenantModel) {
        self.tenants.push(tenant);
    }

    pub(crate) fn replica(&self, index: usize) -> &Replica {
        &self.replicas[index]
    }

    pub(crate) fn replace_replica(&mut self, index: usize, replica: Replica) {
        self.replicas[index] = replica;
    }

    pub(crate) fn replica_count(&self) -> usize {
        self.replicas.len()
    }

    pub(crate) fn replicas(&self) -> std::slice::Iter<'_, Replica> {
        self.replicas.iter()
    }

    pub(crate) fn clock(&self) -> &Arc<dyn Clock> {
        &self.shared.clock
    }

    pub(crate) fn entropy(&self) -> &Arc<dyn Entropy> {
        &self.shared.entropy
    }

    pub(crate) fn idp(&self) -> &Arc<SimIdp> {
        &self.shared.idp
    }

    pub(crate) fn depot(&self) -> &Arc<Depot> {
        &self.shared.depot
    }

    pub(crate) fn storage(&self) -> &Arc<dyn Storage> {
        &self.shared.storage
    }

    pub(crate) fn background(&self) -> &Arc<Background> {
        &self.shared.background
    }

    pub(crate) fn net(&self) -> &Arc<Net> {
        &self.shared.net
    }

    pub(crate) fn config(&self) -> &WorldConfig {
        &self.shared.config
    }

    pub(crate) async fn state_for(
        &self,
        replica: usize,
        services: bool,
    ) -> Result<(Arc<ApiState>, Authority), Failure> {
        self.shared.state(replica, services).await
    }
}

impl Env {
    pub(crate) fn new(
        shared: Shared,
        replicas: Vec<Replica>,
        routers: Arc<Routers>,
        seed: u64,
        gate: Arc<CrashGate>,
        observed: Rc<RefCell<Vec<mttx_machine::observe::Observed>>>,
        dns: Arc<Dns>,
    ) -> Self {
        Self {
            shared,
            replicas,
            actors: BTreeMap::new(),
            intent: None,
            signed_out: Vec::new(),
            ended: Vec::new(),
            secrets: Vec::new(),
            tenants: Vec::new(),
            home: None,
            routers,
            clis: BTreeMap::new(),
            coverage: BTreeSet::new(),
            seed,
            refresh_claims: BTreeSet::new(),
            due: BTreeSet::new(),
            steps: 0,
            outage: false,
            allowance_checked: None,
            gate,
            sched: Sched::default(),
            observed,
            dns,
        }
    }

    pub(crate) fn steps(&self) -> usize {
        self.steps
    }

    pub(crate) fn advance_step(&mut self) {
        self.steps += 1;
    }

    pub(crate) fn outage(&self) -> bool {
        self.outage
    }

    pub(crate) fn set_outage(&mut self, outage: bool) {
        self.outage = outage;
    }

    pub(crate) fn seed(&self) -> u64 {
        self.seed
    }

    pub(crate) fn gate(&self) -> &CrashGate {
        &self.gate
    }

    pub(crate) fn sched(&self) -> &Sched {
        &self.sched
    }

    pub(crate) fn take_observed(&self) -> Vec<mttx_machine::observe::Observed> {
        std::mem::take(&mut *self.observed.borrow_mut())
    }

    pub(crate) fn dns(&self) -> &Arc<Dns> {
        &self.dns
    }

    pub(crate) fn home(&self) -> Option<&TenantId> {
        self.home.as_ref()
    }

    pub(crate) fn set_home(&mut self, id: TenantId) {
        self.home = Some(id);
    }

    pub(crate) fn set_intent(&mut self, intent: Option<Intent>) {
        self.intent = intent;
    }

    pub(crate) fn take_intent(&mut self) -> Option<Intent> {
        self.intent.take()
    }

    pub(crate) fn remember_secret(&mut self, secret: String) {
        self.secrets.push(secret);
    }

    pub(crate) fn secrets(&self) -> std::slice::Iter<'_, String> {
        self.secrets.iter()
    }

    pub(crate) fn routers(&self) -> Arc<Routers> {
        Arc::clone(&self.routers)
    }

    pub(crate) fn take_refusals(&self) -> Vec<(String, Option<String>)> {
        self.routers.take_refusals()
    }

    pub(crate) fn take_errors(&self) -> Vec<String> {
        self.routers.take_errors()
    }

    pub(crate) fn sessions(&self) -> std::collections::btree_map::Iter<'_, Actor, Vec<Session>> {
        self.actors.iter()
    }

    pub(crate) fn sessions_of(&self, actor: Actor) -> Option<&Vec<Session>> {
        self.actors.get(&actor)
    }

    pub(crate) fn sessions_mut(&mut self, actor: Actor) -> Option<&mut Vec<Session>> {
        self.actors.get_mut(&actor)
    }

    pub(crate) fn push_session(&mut self, actor: Actor, session: Session) {
        self.actors.entry(actor).or_default().push(session);
    }

    pub(crate) fn end_session(&mut self, actor: Actor, credential: Credential) {
        self.ended.push((actor, credential));
    }

    pub(crate) fn sign_out(&mut self, actor: Actor, credential: Credential) {
        self.signed_out.push((actor, credential));
    }

    pub(crate) fn ended(&self) -> &[(Actor, Credential)] {
        &self.ended
    }

    pub(crate) fn signed_out(&self) -> &[(Actor, Credential)] {
        &self.signed_out
    }

    pub(crate) fn cli(&self, actor: Actor) -> Option<&CliModel> {
        self.clis.get(&actor)
    }

    pub(crate) fn cli_or_insert(
        &mut self,
        actor: Actor,
        make: impl FnOnce() -> CliModel,
    ) -> &mut CliModel {
        self.clis.entry(actor).or_insert_with(make)
    }

    pub(crate) fn is_due(&self, key: &str) -> bool {
        self.due.contains(key)
    }

    pub(crate) fn is_refreshing(&self, key: &str) -> bool {
        self.refresh_claims.contains(key)
    }

    pub(crate) fn set_refresh_claims(
        &mut self,
        refreshing: BTreeSet<String>,
        due: BTreeSet<String>,
    ) {
        self.refresh_claims = refreshing;
        self.due = due;
    }

    pub(crate) fn take_allowance_checked(&mut self) -> Option<crate::properties::AllowanceCheck> {
        self.allowance_checked.take()
    }

    pub(crate) fn set_allowance_checked(
        &mut self,
        check: Option<crate::properties::AllowanceCheck>,
    ) {
        self.allowance_checked = check;
    }
}
