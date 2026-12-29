//! The state every domain shares: the replicas, the people's sessions, the
//! model of tenants and what the trial records. Its fields are private, so the
//! domains reach them through the operations below.

use mttx_machine::sim::CallFate;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use mttx_api_backend::state::ApiState;
use mttx_depot::Depot;
use mttx_depot::Page;
use mttx_domain::DeploymentId;
use mttx_domain::{Clock, Entropy, TenantId};
use mttx_storage::Storage;
use mttx_testkit::Credential;

use crate::access::people::Actor;
use crate::access::people::Role;
use crate::infra::cli::{MemFiles, Routers};
use crate::infra::dns::Dns;
use crate::infra::idp::SimIdp;
use crate::infra::net::Net;
use crate::reply::Failure;
use crate::run::config::Provider;
use crate::run::config::WorldConfig;
use crate::seams::faults::{CrashGate, GateReport, Sched, Task};
use crate::seams::source::Background;
use crate::tenant::model::TenantModel;
use mttx_api_backend::app_router;
use mttx_api_backend::crypto::SecretCrypto;
use mttx_api_backend::identity::sessions;
use mttx_api_backend::settings::Settings;
use mttx_api_backend::state::Seams;
use mttx_api_backend::validate_app_access;
use mttx_machine::sim::Picker;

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
    pub(crate) tenant_models: Vec<TenantModel>,
    /// In worlds whose people sign in through a tenant provider, the tenant
    /// their sessions come from. No action touches it, and no actor has
    /// access to it, as a tenant another team runs on the same server.
    pub(crate) sign_in_tenant: Option<TenantId>,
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
    outage_injected: bool,
    /// Counts commits and crashes a delivery after its k-th.
    gate: Arc<CrashGate>,
    /// The solo request in flight whose reply the model hasn't read back. A call
    /// Interleaves concurrent steps and records the picks.
    sched: Sched,
    /// Every transition a machine built, and whether its table allows it.
    observed: Rc<RefCell<Vec<mttx_machine::observe::Observed>>>,
    /// The DNS resolver the server verifies domains with.
    dns: Arc<Dns>,
    /// Every response a replica answered since the last check, as the path, status and error code.
    responses: RefCell<Vec<(String, u16, Option<String>)>>,
}

impl Env {
    pub(crate) fn cover(&mut self, label: &'static str) {
        self.coverage.insert(label);
    }

    pub(crate) fn covered_labels(&self) -> BTreeSet<&'static str> {
        self.coverage.clone()
    }

    pub(crate) fn tenant(&self, index: usize) -> &TenantModel {
        &self.tenant_models[index]
    }

    pub(crate) fn tenant_mut(&mut self, index: usize) -> &mut TenantModel {
        &mut self.tenant_models[index]
    }

    pub(crate) fn tenant_get(&self, index: usize) -> Option<&TenantModel> {
        self.tenant_models.get(index)
    }

    pub(crate) fn tenant_count(&self) -> usize {
        self.tenant_models.len()
    }

    pub(crate) fn tenants_where(
        &self,
        keep: impl Fn(&TenantModel) -> bool,
    ) -> impl Iterator<Item = &TenantModel> {
        self.tenant_models.iter().filter(move |tenant| keep(tenant))
    }

    pub(crate) fn tenant_index_where(&self, keep: impl Fn(&TenantModel) -> bool) -> Option<usize> {
        self.tenant_models.iter().position(keep)
    }

    pub(crate) fn tenant_indices_where(&self, keep: impl Fn(&TenantModel) -> bool) -> Vec<usize> {
        self.tenant_models
            .iter()
            .enumerate()
            .filter(|(_, tenant)| keep(tenant))
            .map(|(index, _)| index)
            .collect()
    }

    pub(crate) fn push_tenant(&mut self, tenant: TenantModel) {
        self.tenant_models.push(tenant);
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
            signed_out: Vec::new(),
            ended: Vec::new(),
            secrets: Vec::new(),
            tenant_models: Vec::new(),
            sign_in_tenant: None,
            routers,
            clis: BTreeMap::new(),
            coverage: BTreeSet::new(),
            seed,
            refresh_claims: BTreeSet::new(),
            due: BTreeSet::new(),
            steps: 0,
            outage_injected: false,
            gate,
            sched: Sched::default(),
            observed,
            dns,
            responses: RefCell::new(Vec::new()),
        }
    }

    pub(crate) fn record_response(&self, path: &str, status: u16, code: Option<&str>) {
        self.responses
            .borrow_mut()
            .push((path.to_owned(), status, code.map(str::to_owned)));
    }

    pub(crate) fn take_refusals(&self) -> Vec<(String, u16, Option<String>)> {
        let mut taken = std::mem::take(&mut *self.responses.borrow_mut());
        taken.extend(
            self.routers
                .take_refusals()
                .into_iter()
                .map(|(path, code)| (path, 403, code)),
        );
        taken
    }

    /// Whether the depot holds `tenant` as soft-deleted, or not at all.
    pub(crate) async fn tenant_deleted(&self, tenant: usize) -> Result<bool, Failure> {
        let id = self.tenant(tenant).id.clone();
        Ok(self
            .depot()
            .tenant_record(&id)
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?
            .map(|record| record.tenant)
            .is_none_or(|record| record.deleted_at.is_some()))
    }

    pub(crate) fn people_identity(&self) -> String {
        match self.config().provider {
            Provider::Tenant => mttx_config_schema::oidc_identity(
                crate::run::config::ISSUER,
                crate::access::grants::CLIENT_ID,
            ),
            Provider::Mattrax => self
                .replicas()
                .find_map(|replica| replica.state.mattrax_identity())
                .unwrap_or_default(),
        }
    }

    pub(crate) fn steps(&self) -> usize {
        self.steps
    }

    pub(crate) fn advance_step(&mut self) {
        self.steps += 1;
    }

    /// Whether a response with `status` and error `code` is an outage the world injected,
    /// or one the IdP's outage explains.
    pub(crate) fn outage_refusal(&self, status: u16, code: Option<&str>) -> bool {
        (status == 502 || status == 503)
            && (self.outage_injected
                || (self.idp_down_anywhere() && code == Some("idp-unavailable")))
    }

    pub(crate) async fn with_outage<T>(
        &mut self,
        on: bool,
        f: impl AsyncFnOnce(&mut Env) -> T,
    ) -> T {
        let prior = self.outage_injected;
        self.outage_injected = prior || on;
        let value = f(self).await;
        self.outage_injected = prior;
        value
    }

    pub(crate) fn begin_delivery(&mut self, calls: Vec<CallFate>, timeouts: bool) {
        self.net().set_fates(calls);
        self.outage_injected = timeouts;
    }

    pub(crate) fn end_delivery(&mut self) -> bool {
        self.net().set_fates(Vec::new());
        let timed_out = !self.net().take_timed_out().is_empty();
        self.outage_injected = false;
        timed_out
    }

    pub(crate) fn heal_network(&mut self) {
        self.idp().set_down(false);
        self.outage_injected = false;
    }

    pub(crate) fn seed(&self) -> u64 {
        self.seed
    }

    pub(crate) fn arm_crash(&self, after: Option<u32>) {
        self.gate.arm(after);
    }

    pub(crate) fn disarm_crash(&self) -> GateReport {
        self.gate.disarm()
    }

    pub(crate) fn set_picker(&self, picker: Box<dyn Picker>) {
        self.sched.set(picker);
    }

    pub(crate) async fn run_tasks<'a, T>(
        &self,
        tasks: Vec<(String, Task<'a, T>)>,
    ) -> Result<Vec<T>, Failure> {
        self.sched.run(tasks).await
    }

    pub(crate) fn take_schedule_log(&self) -> Vec<(String, usize)> {
        self.sched.take_log()
    }

    pub(crate) fn take_observed(&self) -> Vec<mttx_machine::observe::Observed> {
        std::mem::take(&mut *self.observed.borrow_mut())
    }

    pub(crate) fn publish_dns(&self, tenant: &str) {
        self.dns.publish(tenant);
    }

    pub(crate) fn is_home(&self, id: &str) -> bool {
        self.sign_in_tenant
            .as_ref()
            .is_some_and(|home| home.as_str() == id)
    }

    pub(crate) fn home_tenant(&self) -> Option<TenantId> {
        self.sign_in_tenant.clone()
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

    pub(crate) fn ended_sessions(&self) -> Vec<(Actor, Credential)> {
        self.ended.clone()
    }

    pub(crate) fn signed_out_sessions(&self) -> Vec<(Actor, Credential)> {
        self.signed_out.clone()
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
}

impl Env {
    pub(crate) fn now_unix(&self) -> i64 {
        self.clock().now().to_offset_date_time().unix_timestamp()
    }

    /// Seconds since the IdP last vouched for this session's claims, which is
    /// when the server last checked them.
    pub(crate) fn age(&self, session: SessionRef<'_>) -> i64 {
        self.now_unix()
            - self
                .idp()
                .confirmed_at(session.refresh)
                .unwrap_or(i64::MIN / 2)
    }

    /// Whether the server accepts this session now on every replica: young enough,
    /// and either fresh or refreshable at an IdP that still knows the user.
    pub(crate) fn usable(&self, actor: Actor, session: SessionRef<'_>) -> bool {
        let age = self.age(session);
        age <= MAX_SESSION_AGE
            && !self.refreshing(session)
            && (!self.needs_refresh(session)
                || (!self.idp_down_anywhere() && self.idp().is_active(actor.email().as_str())))
    }

    /// Whether `replica` can't reach the people's IdP: it is down, or the people sign
    /// in through Mattrax SSO and the replica hasn't had its client secret from Cloud
    /// Services' `hello` since it started.
    pub(crate) fn idp_down_for(&self, replica: usize) -> bool {
        self.idp().is_down()
            || (self.config().provider == Provider::Mattrax
                && self
                    .replica(self.replica_slot(replica))
                    .state
                    .cloud
                    .services
                    .client_secret()
                    .is_none())
    }

    /// Whether some replica can't reach the people's IdP.
    pub(crate) fn idp_down_anywhere(&self) -> bool {
        (0..self.replica_count()).any(|replica| self.idp_down_for(replica))
    }

    /// Whether the server will refresh this session's claims on its next
    /// request: the IdP confirmed them too long ago, or the server never
    /// stored a confirmation the IdP gave, because the request crashed.
    pub(crate) fn needs_refresh(&self, session: SessionRef<'_>) -> bool {
        self.age(session) > REFRESH_AFTER || self.is_due(&sessions::session_key(session.secret))
    }

    /// Whether another request holds the claim to refresh this session's
    /// claims, as last read from the depot. While it does and the claims are
    /// due, the server answers `503 session-refreshing`.
    pub(crate) fn refreshing(&self, session: SessionRef<'_>) -> bool {
        self.is_refreshing(&sessions::session_key(session.secret))
    }

    /// The actor's sessions the server accepts right now.
    pub(crate) fn credentials(&self, actor: Actor) -> Vec<&Credential> {
        self.sessions_of(actor)
            .into_iter()
            .flatten()
            .filter(|session| self.usable(actor, session.view()))
            .map(|session| &session.credential)
            .collect()
    }

    pub(crate) fn first_credential(&self, actor: Actor) -> Option<&Credential> {
        self.credentials(actor).into_iter().next()
    }

    pub(crate) fn replica_slot(&self, index: usize) -> usize {
        index % self.replica_count()
    }

    pub(crate) fn tenant_slot(&self, index: usize) -> Option<usize> {
        (index < self.tenant_count()).then_some(index)
    }

    pub(crate) fn role_of(&self, actor: Actor, tenant: usize) -> Option<Role> {
        if !self.tenant(tenant).live() {
            return None;
        }
        self.tenant(tenant)
            .active()
            .map(|deployment| &deployment.access)
            .and_then(|access| access.get(&actor))
            .copied()
    }

    /// The tenants that `actor` should see: those whose active configuration names them.
    pub(crate) fn visible(&self, actor: Actor) -> BTreeSet<TenantId> {
        self.tenant_models
            .iter()
            .filter(|tenant| tenant.live())
            .filter(|tenant| {
                tenant
                    .active()
                    .map(|deployment| &deployment.access)
                    .is_some_and(|access| access.contains_key(&actor))
            })
            .map(|tenant| tenant.id.clone())
            .collect()
    }

    pub(crate) fn iat(&self) -> i64 {
        self.clock().now().to_offset_date_time().unix_timestamp()
    }

    pub(crate) fn jti(&self) -> String {
        mttx_domain::new_ulid(&**self.clock(), &**self.entropy()).to_string()
    }

    /// Reads which sessions' claims the server holds as due for a refresh,
    /// and which of those another request has claimed to refresh.
    pub(crate) async fn load_refresh_claims(&mut self) -> Result<(), Failure> {
        let now = self.clock().now();
        let stale = sessions::stale(&self.replica(0).state.env(), now)
            .await
            .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
        self.set_refresh_claims(stale.refreshing, stale.due);
        Ok(())
    }

    /// The ID a creation of tenant index `tenant` names: the tenant's own, or
    /// a new one past the last.
    pub(crate) fn creation_id(&self, tenant: usize) -> TenantId {
        match self.tenant_slot(tenant) {
            Some(index) => self.tenant(index).id.clone(),
            None => self.replica(0).state.new_id::<TenantId>(),
        }
    }
}

/// The server provider's `max_session_age` (the default, 12 hours).
pub(crate) const MAX_SESSION_AGE: i64 = 12 * 3600;

/// Claims older than this are refreshed with the IdP before a request uses them.
pub(crate) const REFRESH_AFTER: i64 = sessions::REFRESH_AFTER_SECONDS;

const CRYPTO_KEY: [u8; 32] = [7; 32];

/// One sign-in: the credential the client holds and the IdP grant behind it.
#[derive(Clone)]
pub(crate) struct Session {
    pub credential: Credential,
    pub refresh: String,
}

impl Session {
    pub(crate) fn view(&self) -> SessionRef<'_> {
        SessionRef {
            refresh: &self.refresh,
            secret: &self.credential.secret,
        }
    }
}

/// What the server checks a session by: the IdP grant behind its claims and
/// the secret the session was issued with.
#[derive(Clone, Copy)]
pub(crate) struct SessionRef<'a> {
    pub refresh: &'a str,
    pub secret: &'a str,
}

pub(crate) struct Replica {
    pub state: Arc<ApiState>,
    pub authority: Authority,
    pub router: Arc<ruse::Router>,
    /// Whether this replica runs with Cloud Services on.
    pub services: bool,
    /// The replica's connection to Cloud Services, as `mattrax serve` runs
    /// it. It returns at once with Cloud Services off.
    pub connection: tokio::task::JoinHandle<()>,
}

impl Replica {
    pub(crate) fn new(state: Arc<ApiState>, authority: Authority, services: bool) -> Self {
        validate_app_access(Arc::clone(&state), authority.clone())
            .expect("the app declares its access control");
        let router = Arc::new(app_router(Arc::clone(&state), authority.clone()));
        #[expect(
            clippy::disallowed_methods,
            reason = "the connection runs for the replica's life on the trial's runtime, as mattrax serve runs it; the world settles it after every step and aborts it with the replica"
        )]
        let connection = tokio::spawn(mttx_api_backend::jobs::services::run(Arc::clone(&state)));
        Self {
            state,
            authority,
            router,
            services,
            connection,
        }
    }
}

impl Drop for Replica {
    fn drop(&mut self) {
        self.connection.abort();
    }
}

/// The session a CLI holds through the people's provider, as the world knows it.
#[derive(Clone)]
pub(crate) struct CliSession {
    /// The IdP grant behind the session.
    pub(crate) refresh: String,
    /// The session token the CLI stored.
    pub(crate) secret: String,
    /// The tenant whose provider it came through (`None` for `mattrax`).
    pub(crate) tenant: Option<TenantId>,
}

/// One person's CLI: its credentials file, the session it holds and whether
/// it's signed in to the Mattrax account.
pub(crate) struct CliModel {
    pub(crate) files: Arc<MemFiles>,
    pub(crate) session: Option<CliSession>,
    pub(crate) account: bool,
}

/// Everything the replicas share, kept so a replica can be rebuilt.
pub(crate) struct Shared {
    /// The settings with Cloud Services as the world's config says.
    pub settings: Settings,
    pub storage: Arc<dyn Storage>,
    pub depot: Arc<Depot>,
    pub clock: Arc<dyn Clock>,
    pub entropy: Arc<dyn Entropy>,
    pub background: Arc<Background>,
    /// The people's IdP: the tenants' own, or Mattrax SSO.
    pub idp: Arc<SimIdp>,
    pub net: Arc<Net>,
    pub config: WorldConfig,
    /// Prepares a replica's state the way its app needs, such as trusting the device CA.
    pub(crate) prepare: fn(&mut Arc<ApiState>) -> Result<(), Failure>,
}

impl Shared {
    /// A replica's state. With `services` off, the replica runs with
    /// `MATTRAX_SERVICES=off` whatever the world's config says.
    pub(crate) async fn state(
        &self,
        replica: usize,
        services: bool,
    ) -> Result<(Arc<ApiState>, Authority), Failure> {
        let seams = Seams {
            clock: Arc::clone(&self.clock),
            entropy: Arc::clone(&self.entropy),
            egress: Arc::new(crate::infra::net::ReplicaNet {
                net: Arc::clone(&self.net),
                replica,
            }) as Arc<dyn mttx_egress::Egress>,
            spawner: Arc::clone(&self.background) as Arc<dyn mttx_api_backend::state::Spawner>,
            sleeper: Arc::new(mttx_api_backend::state::TokioSleeper),
        };
        let mut settings = self.settings.clone();
        let services = services || self.config.provider == Provider::Mattrax;
        if !services {
            settings.services_url = None;
        }
        settings.tenant_creators = Some(crate::access::creators::creators_setting(
            self.config.services,
            services,
        ));
        let (mut state, authority) = ApiState::compose(
            &settings,
            Arc::clone(&self.storage),
            Arc::clone(&self.depot),
            SecretCrypto::new(CRYPTO_KEY, Arc::clone(&self.entropy)),
            seams,
        )
        .await
        .map_err(|error| Failure::new("setup", error))?;
        (self.prepare)(&mut state)?;
        Ok((state, authority))
    }
}

impl Env {
    pub(crate) fn people_provider(&self) -> &'static str {
        match self.config().provider {
            Provider::Tenant => crate::run::config::PROVIDER_ID,
            Provider::Mattrax => mttx_config_schema::MATTRAX_PROVIDER,
        }
    }

    pub(crate) fn cli_session(&self, actor: Actor) -> Option<&CliSession> {
        self.cli(actor)?.session.as_ref()
    }

    pub(crate) fn cli_account(&self, actor: Actor) -> bool {
        self.cli(actor).is_some_and(|cli| cli.account)
    }

    pub(crate) fn cli_session_usable(&self, actor: Actor) -> bool {
        let Some(session) = self.cli_session(actor) else {
            return false;
        };
        self.usable(
            actor,
            SessionRef {
                refresh: &session.refresh,
                secret: &session.secret,
            },
        ) && session.tenant.as_ref().is_none_or(|tenant| {
            self.tenant_index_where(|model| &model.id == tenant && model.live())
                .is_some()
        })
    }
}

pub(crate) async fn deployment_ids(
    depot: &Depot,
    tenant: &TenantId,
) -> Result<Vec<DeploymentId>, mttx_depot::Error> {
    let mut ids = Vec::new();
    let mut cursor = None;
    loop {
        let page = depot
            .deployment_list(
                &mttx_testkit::tenant_grant::<mttx_authz::DeploymentsRead>(tenant),
                Page { limit: 100, cursor },
            )
            .await?;
        ids.extend(page.items.iter().map(|deployment| deployment.id.clone()));
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => {
                ids.sort();
                return Ok(ids);
            }
        }
    }
}
