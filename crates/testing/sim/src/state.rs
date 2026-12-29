//! The state every domain shares, and the requests the domains send through it.
//! `Env` holds one field per concern, each
//! with its own operations: the shared infrastructure, the tenant table, the
//! replicas, the people's sessions and their revocations, the CLIs, the trial's
//! schedule, its observations and its outages. The root answers only the
//! questions that cross concerns.

use mttx_machine::sim::CallFate;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use mttx_api_backend::state::ApiState;
use mttx_depot::Depot;
use mttx_domain::{Clock, Entropy, TenantId};
use mttx_storage::Storage;
use mttx_testkit::Credential;

use crate::access::{Actor, PUBLIC_URL, Role};
use crate::infra::cli::{MemFiles, Routers};
use crate::infra::dns::Dns;
use crate::infra::fake_services::ServicesFake;
use crate::infra::idp::SimIdp;
use crate::infra::net::Net;
use crate::reply::{Auth, Failure, Reply};
use crate::run::config::SESSION_COOKIE;
use crate::run::config::{Provider, WorldConfig};
use crate::run::trace::Prepared;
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

use http::Method;
use mttx_api_backend::Authority;
use mttx_depot::Page;
use mttx_domain::DeploymentId;
use mttx_testkit::TestRequest;
use serde_json::Value;

/// The requests a client or browser sends the replicas, judged against the world.
pub(crate) struct Requests<'a> {
    pub(crate) env: &'a Env,
}

/// The world's state, one field per concern.
pub(crate) struct Env {
    pub(crate) shared: Shared,
    pub(crate) tenants: Tenants,
    pub(crate) replicas: Replicas,
    pub(crate) sessions: Sessions,
    pub(crate) revoked: Revoked,
    pub(crate) secrets: Secrets,
    pub(crate) clis: Clis,
    pub(crate) refresh: Refresh,
    pub(crate) sign_in: SignIn,
    pub(crate) schedule: Schedule,
    pub(crate) observe: Observe,
    pub(crate) outage: Outage,
}

/// The model of every tenant the trial has created, in creation order.
pub(crate) struct Tenants {
    models: Vec<TenantModel>,
}

impl Tenants {
    pub(crate) fn at(&self, index: usize) -> &TenantModel {
        &self.models[index]
    }

    pub(crate) fn at_mut(&mut self, index: usize) -> &mut TenantModel {
        &mut self.models[index]
    }

    pub(crate) fn get(&self, index: usize) -> Option<&TenantModel> {
        self.models.get(index)
    }

    pub(crate) fn count(&self) -> usize {
        self.models.len()
    }

    pub(crate) fn push(&mut self, tenant: TenantModel) {
        self.models.push(tenant);
    }

    pub(crate) fn iter(&self) -> std::slice::Iter<'_, TenantModel> {
        self.models.iter()
    }

    pub(crate) fn indices_where(&self, keep: impl Fn(&TenantModel) -> bool) -> Vec<usize> {
        self.models
            .iter()
            .enumerate()
            .filter(|(_, tenant)| keep(tenant))
            .map(|(index, _)| index)
            .collect()
    }
}

/// The replicas, which answer every request the world sends.
pub(crate) struct Replicas {
    items: Vec<Replica>,
}

impl Replicas {
    pub(crate) fn at(&self, index: usize) -> &Replica {
        &self.items[index]
    }

    pub(crate) fn replace(&mut self, index: usize, replica: Replica) {
        self.items[index] = replica;
    }

    pub(crate) fn count(&self) -> usize {
        self.items.len()
    }

    pub(crate) fn iter(&self) -> std::slice::Iter<'_, Replica> {
        self.items.iter()
    }

    pub(crate) fn slot(&self, index: usize) -> usize {
        index % self.count()
    }

    pub(crate) fn people_identity(&self, provider: Provider) -> String {
        match provider {
            Provider::Tenant => mttx_config_schema::oidc_identity(
                crate::run::config::ISSUER,
                crate::access::CLIENT_ID,
            ),
            Provider::Mattrax => self
                .iter()
                .find_map(|replica| replica.state.mattrax_identity())
                .unwrap_or_default(),
        }
    }

    /// The ID a creation of tenant index `tenant` names: the tenant's own, or
    /// a new one past the last.
    pub(crate) fn creation_id(&self, tenants: &Tenants, tenant: usize) -> TenantId {
        if tenant < tenants.count() {
            tenants.at(tenant).id.clone()
        } else {
            self.at(0).state.new_id::<TenantId>()
        }
    }
}

/// The sessions each actor holds that haven't ended.
pub(crate) struct Sessions {
    actors: BTreeMap<Actor, Vec<Session>>,
}

impl Sessions {
    pub(crate) fn of(&self, actor: Actor) -> Option<&Vec<Session>> {
        self.actors.get(&actor)
    }

    pub(crate) fn of_mut(&mut self, actor: Actor) -> Option<&mut Vec<Session>> {
        self.actors.get_mut(&actor)
    }

    pub(crate) fn iter(&self) -> std::collections::btree_map::Iter<'_, Actor, Vec<Session>> {
        self.actors.iter()
    }

    pub(crate) fn push(&mut self, actor: Actor, session: Session) {
        self.actors.entry(actor).or_default().push(session);
    }
}

/// Sessions that ended on the server or were signed out. None of them may ever work again.
pub(crate) struct Revoked {
    ended: Vec<(Actor, Credential)>,
    signed_out: Vec<(Actor, Credential)>,
}

impl Revoked {
    /// Ended by the server on its own: too old, or refused by the IdP.
    pub(crate) fn end(&mut self, actor: Actor, credential: Credential) {
        self.ended.push((actor, credential));
    }

    pub(crate) fn sign_out(&mut self, actor: Actor, credential: Credential) {
        self.signed_out.push((actor, credential));
    }

    pub(crate) fn ended(&self) -> Vec<(Actor, Credential)> {
        self.ended.clone()
    }

    pub(crate) fn signed_out(&self) -> Vec<(Actor, Credential)> {
        self.signed_out.clone()
    }
}

/// Every secret ever issued. No response may contain one.
pub(crate) struct Secrets {
    issued: Vec<String>,
}

impl Secrets {
    pub(crate) fn remember(&mut self, secret: String) {
        self.issued.push(secret);
    }

    pub(crate) fn iter(&self) -> std::slice::Iter<'_, String> {
        self.issued.iter()
    }
}

/// Each person's CLI.
pub(crate) struct Clis {
    map: BTreeMap<Actor, CliModel>,
}

impl Clis {
    pub(crate) fn cli(&self, actor: Actor) -> Option<&CliModel> {
        self.map.get(&actor)
    }

    pub(crate) fn cli_or_insert(
        &mut self,
        actor: Actor,
        make: impl FnOnce() -> CliModel,
    ) -> &mut CliModel {
        self.map.entry(actor).or_insert_with(make)
    }

    pub(crate) fn session(&self, actor: Actor) -> Option<&CliSession> {
        self.cli(actor)?.session.as_ref()
    }

    pub(crate) fn account(&self, actor: Actor) -> bool {
        self.cli(actor).is_some_and(|cli| cli.account)
    }

    /// Whether the CLI's session is one the server accepts now, in a tenant that still exists.
    pub(crate) fn session_usable(&self, env: &Env, actor: Actor) -> bool {
        let Some(session) = self.session(actor) else {
            return false;
        };
        env.usable(
            actor,
            SessionRef {
                refresh: &session.refresh,
                secret: &session.secret,
            },
        ) && session.tenant.as_ref().is_none_or(|tenant| {
            env.tenants
                .iter()
                .any(|model| &model.id == tenant && model.live())
        })
    }
}

/// The sessions whose claims are being refreshed, and those that are due.
pub(crate) struct Refresh {
    refreshing: BTreeSet<String>,
    due: BTreeSet<String>,
}

impl Refresh {
    pub(crate) fn is_due(&self, key: &str) -> bool {
        self.due.contains(key)
    }

    pub(crate) fn is_refreshing(&self, key: &str) -> bool {
        self.refreshing.contains(key)
    }

    pub(crate) fn set(&mut self, refreshing: BTreeSet<String>, due: BTreeSet<String>) {
        self.refreshing = refreshing;
        self.due = due;
    }

    /// Reads which sessions' claims the server holds as due for a refresh,
    /// and which of those another request has claimed to refresh.
    pub(crate) async fn load(
        &mut self,
        replica: &ApiState,
        now: mttx_domain::Timestamp,
    ) -> Result<(), Failure> {
        let stale = sessions::stale(&replica.env(), now)
            .await
            .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
        self.set(stale.refreshing, stale.due);
        Ok(())
    }
}

/// Whether the server's sign-in is tied to a tenant's provider.
pub(crate) struct SignIn {
    tenant: Option<TenantId>,
}

impl SignIn {
    pub(crate) fn is_home(&self, id: &str) -> bool {
        self.tenant.as_ref().is_some_and(|home| home.as_str() == id)
    }

    pub(crate) fn home_tenant(&self) -> Option<TenantId> {
        self.tenant.clone()
    }

    pub(crate) fn set(&mut self, tenant: TenantId) {
        self.tenant = Some(tenant);
    }
}

/// The trial's schedule: its steps, its crash gate and the task picker.
pub(crate) struct Schedule {
    steps: usize,
    gate: Arc<CrashGate>,
    sched: Sched,
}

impl Schedule {
    pub(crate) fn steps(&self) -> usize {
        self.steps
    }

    pub(crate) fn advance_step(&mut self) {
        self.steps += 1;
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
}

/// What the trial observes: coverage, machine transitions and the replies the replicas gave.
pub(crate) struct Observe {
    coverage: BTreeSet<&'static str>,
    observed: Rc<RefCell<Vec<mttx_machine::observe::Observed>>>,
    responses: RefCell<Vec<(String, u16, Option<String>)>>,
}

impl Observe {
    pub(crate) fn cover(&mut self, label: &'static str) {
        self.coverage.insert(label);
    }

    pub(crate) fn covered_labels(&self) -> BTreeSet<&'static str> {
        self.coverage.clone()
    }

    pub(crate) fn take_observed(&self) -> Vec<mttx_machine::observe::Observed> {
        std::mem::take(&mut *self.observed.borrow_mut())
    }

    pub(crate) fn record_response(&self, path: &str, status: u16, code: Option<&str>) {
        self.responses
            .borrow_mut()
            .push((path.to_owned(), status, code.map(str::to_owned)));
    }

    /// The responses since the last check, and the refusals the routers saw.
    pub(crate) fn take_refusals(&self, routers: &Routers) -> Vec<(String, u16, Option<String>)> {
        let mut taken = std::mem::take(&mut *self.responses.borrow_mut());
        taken.extend(
            routers
                .take_refusals()
                .into_iter()
                .map(|(path, code)| (path, 403, code)),
        );
        taken
    }
}

/// Whether the network or the IdP is injecting an outage this step.
pub(crate) struct Outage {
    injected: bool,
}

impl Outage {
    pub(crate) fn begin(&mut self, net: &Net, calls: Vec<CallFate>, timeouts: bool) {
        net.set_fates(calls);
        self.injected = timeouts;
    }

    pub(crate) fn end(&mut self, net: &Net) -> bool {
        net.set_fates(Vec::new());
        let timed_out = !net.take_timed_out().is_empty();
        self.injected = false;
        timed_out
    }

    pub(crate) fn heal(&mut self, idp: &SimIdp) {
        idp.set_down(false);
        self.injected = false;
    }

    /// Whether a response with `status` and error `code` is an outage the world injected,
    /// or one the IdP's outage explains.
    pub(crate) fn refusal(&self, status: u16, code: Option<&str>, idp_down: bool) -> bool {
        (status == 502 || status == 503)
            && (self.injected || (idp_down && code == Some("idp-unavailable")))
    }
}

impl Env {
    pub(crate) fn new(
        shared: Shared,
        replicas: Vec<Replica>,
        gate: Arc<CrashGate>,
        observed: Rc<RefCell<Vec<mttx_machine::observe::Observed>>>,
    ) -> Self {
        Self {
            shared,
            tenants: Tenants { models: Vec::new() },
            replicas: Replicas { items: replicas },
            sessions: Sessions {
                actors: BTreeMap::new(),
            },
            revoked: Revoked {
                ended: Vec::new(),
                signed_out: Vec::new(),
            },
            secrets: Secrets { issued: Vec::new() },
            clis: Clis {
                map: BTreeMap::new(),
            },
            refresh: Refresh {
                refreshing: BTreeSet::new(),
                due: BTreeSet::new(),
            },
            sign_in: SignIn { tenant: None },
            schedule: Schedule {
                steps: 0,
                gate,
                sched: Sched::default(),
            },
            observe: Observe {
                coverage: BTreeSet::new(),
                observed,
                responses: RefCell::new(Vec::new()),
            },
            outage: Outage { injected: false },
        }
    }

    /// Whether the server accepts this session now on every replica: young enough,
    /// and either fresh or refreshable at an IdP that still knows the user.
    pub(crate) fn usable(&self, actor: Actor, session: SessionRef<'_>) -> bool {
        let age = session.age(self);
        age <= MAX_SESSION_AGE
            && !session.refreshing(self)
            && (!session.needs_refresh(self)
                || (!self.shared.idp_down_anywhere(&self.replicas)
                    && self.shared.idp.is_active(actor.email().as_str())))
    }

    /// The actor's sessions the server accepts right now.
    pub(crate) fn credentials(&self, actor: Actor) -> Vec<&Credential> {
        self.sessions
            .of(actor)
            .into_iter()
            .flatten()
            .filter(|session| self.usable(actor, session.view()))
            .map(|session| &session.credential)
            .collect()
    }

    pub(crate) fn role_of(&self, actor: Actor, tenant: usize) -> Option<Role> {
        let model = self.tenants.get(tenant)?;
        if !model.live() {
            return None;
        }
        model
            .active()
            .map(|deployment| &deployment.access)
            .and_then(|access| access.get(&actor))
            .copied()
    }

    /// The tenants that `actor` should see: those whose active configuration names them.
    pub(crate) fn visible(&self, actor: Actor) -> BTreeSet<TenantId> {
        self.tenants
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

    /// Runs `f` with the outage injected if `on`, restoring the prior setting after.
    pub(crate) async fn with_outage<T>(
        &mut self,
        on: bool,
        f: impl AsyncFnOnce(&mut Env) -> T,
    ) -> T {
        let prior = self.outage.injected;
        self.outage.injected = prior || on;
        let value = f(self).await;
        self.outage.injected = prior;
        value
    }

    pub(crate) fn requests(&self) -> Requests<'_> {
        Requests { env: self }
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

impl SessionRef<'_> {
    /// Seconds since the IdP last vouched for this session's claims, which is
    /// when the server last checked them.
    pub(crate) fn age(self, env: &Env) -> i64 {
        env.shared.now_unix()
            - env
                .shared
                .idp
                .confirmed_at(self.refresh)
                .unwrap_or(i64::MIN / 2)
    }

    /// Whether the server will refresh this session's claims on its next
    /// request: the IdP confirmed them too long ago, or the server never
    /// stored a confirmation the IdP gave, because the request crashed.
    pub(crate) fn needs_refresh(self, env: &Env) -> bool {
        self.age(env) > REFRESH_AFTER || env.refresh.is_due(&sessions::session_key(self.secret))
    }

    /// Whether another request holds the claim to refresh this session's
    /// claims, as last read from the depot. While it does and the claims are
    /// due, the server answers `503 session-refreshing`.
    pub(crate) fn refreshing(self, env: &Env) -> bool {
        env.refresh
            .is_refreshing(&sessions::session_key(self.secret))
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
    /// The world's seed, which the trial derives its choices from.
    pub seed: u64,
    /// The replicas' routers, as the CLI's network sees them.
    pub routers: Arc<Routers>,
    /// The DNS resolver the server verifies domains with.
    pub dns: Arc<Dns>,
}

impl Shared {
    /// A replica's state. With `services` off, the replica runs with
    /// `MATTRAX_SERVICES=off` whatever the world's config says.
    pub(crate) async fn replica_state(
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
        settings.tenant_creators = Some(crate::access::creators_setting(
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

    pub(crate) fn now_unix(&self) -> i64 {
        self.clock.now().to_offset_date_time().unix_timestamp()
    }

    pub(crate) fn jti(&self) -> String {
        mttx_domain::new_ulid(&*self.clock, &*self.entropy).to_string()
    }

    pub(crate) fn people_provider(&self) -> &'static str {
        match self.config.provider {
            Provider::Tenant => crate::run::config::PROVIDER_ID,
            Provider::Mattrax => mttx_config_schema::MATTRAX_PROVIDER,
        }
    }

    /// Whether the depot holds `tenant` as soft-deleted, or not at all.
    pub(crate) async fn tenant_deleted(&self, id: &TenantId) -> Result<bool, Failure> {
        Ok(self
            .depot
            .tenant_record(id)
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?
            .map(|record| record.tenant)
            .is_none_or(|record| record.deleted_at.is_some()))
    }

    /// Whether some replica can't reach the people's IdP.
    pub(crate) fn idp_down_anywhere(&self, replicas: &Replicas) -> bool {
        (0..replicas.count()).any(|replica| self.idp_down_for(replicas, replica))
    }

    /// Whether `replica` can't reach the people's IdP: it is down, or the people sign
    /// in through Mattrax SSO and the replica hasn't had its client secret from Cloud
    /// Services' `hello` since it started.
    pub(crate) fn idp_down_for(&self, replicas: &Replicas, replica: usize) -> bool {
        self.idp.is_down()
            || (self.config.provider == Provider::Mattrax
                && replicas
                    .at(replicas.slot(replica))
                    .state
                    .cloud
                    .services
                    .client_secret()
                    .is_none())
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

impl Requests<'_> {
    /// Sends one request to `replica`. Fails the trial on a 5xx or on any
    /// response that contains a session secret.
    /// Commits the draft a create request returned, as a client does once the draft's files are
    /// uploaded. A create that didn't return a draft is returned unchanged.
    pub(crate) async fn commit_created(
        &self,
        cloud: &ServicesFake,
        replica: usize,
        deployments: &str,
        auth: Auth<'_>,
        created: Reply,
    ) -> Result<Reply, Failure> {
        let Some(id) = created.body.get("id").and_then(Value::as_str) else {
            return Ok(created);
        };
        if !(200..300).contains(&created.status) {
            return Ok(created);
        }
        self.call(
            cloud,
            replica,
            Method::POST,
            &format!("{deployments}/{id}/commit"),
            auth,
            None,
        )
        .await
    }

    pub(crate) async fn call(
        &self,
        cloud: &ServicesFake,
        replica: usize,
        method: Method,
        path: &str,
        auth: Auth<'_>,
        body: Option<Value>,
    ) -> Result<Reply, Failure> {
        let replica = self.env.replicas.slot(replica);
        let url = format!("{PUBLIC_URL}{path}");
        let mut request: TestRequest<'_> =
            TestRequest::new(&*self.env.replicas.at(replica).router, method.clone(), path);
        let label = format!("{method} {path} on replica {replica}");
        match auth {
            Auth::Bearer(credential) => {
                let proof = credential.key.proof_at(
                    method.as_str(),
                    &url,
                    Some(&credential.secret),
                    self.env.shared.now_unix(),
                    &self.env.shared.jti(),
                );
                request = request
                    .header("authorization", format!("DPoP {}", credential.secret))
                    .header("dpop", proof);
            }
            Auth::Cookie(credential, origin) => {
                request = request
                    .header("cookie", format!("{SESSION_COOKIE}={}", credential.secret))
                    .header("origin", origin);
            }
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        self.finish(cloud, path, &label, request).await
    }

    /// Sends a browser's request to `replica`, with the headers it carries.
    pub(crate) async fn browser(
        &self,
        cloud: &ServicesFake,
        replica: usize,
        method: Method,
        path: &str,
        headers: &[(&'static str, String)],
        body: Option<Value>,
    ) -> Result<Reply, Failure> {
        let replica = self.env.replicas.slot(replica);
        let label = format!("{method} {path} on replica {replica}");
        let mut request: TestRequest<'_> =
            TestRequest::new(&*self.env.replicas.at(replica).router, method, path);
        for (name, value) in headers {
            request = request.header(name, value.clone());
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        self.finish(cloud, path, &label, request).await
    }

    /// Sends `request` and judges the response: no 5xx without an injected
    /// outage, and no secret the world issued echoed back.
    /// Sends a request for \`path\` and judges the reply. Every refusal of a tenant route is noted,
    /// whichever transport sent it, so the audit check can match each denial the server logged.
    pub(crate) async fn finish(
        &self,
        cloud: &ServicesFake,
        path: &str,
        label: &str,
        request: TestRequest<'_>,
    ) -> Result<Reply, Failure> {
        let response = request.send().await;
        let text = response.text();
        let reply = self.judge(
            cloud,
            label,
            response.status.as_u16(),
            response.headers,
            &text,
        )?;
        self.env
            .observe
            .record_response(path, reply.status, reply.code());
        Ok(reply)
    }

    /// Judges a response: no 5xx without an injected outage, and no secret the
    /// world issued echoed back.
    pub(crate) fn judge(
        &self,
        cloud: &ServicesFake,
        label: &str,
        status: u16,
        headers: http::HeaderMap,
        text: &str,
    ) -> Result<Reply, Failure> {
        let reply = Reply {
            status,
            headers,
            body: serde_json::from_str(text).unwrap_or(Value::Null),
        };
        let outage = self.env.outage.refusal(
            status,
            reply.code(),
            self.env.shared.idp_down_anywhere(&self.env.replicas),
        );
        let ungreeted = self.env.replicas.iter().any(|replica| {
            replica.state.services_enabled()
                && replica.state.cloud.services.client_secret().is_none()
        });
        let outage = outage
            || ((cloud.unverifiable() || ungreeted)
                && status == 503
                && text.contains("\"services-unavailable\""))
            || (status == 503 && reply.code() == Some("session-refreshing"));
        if status >= 500 && !outage {
            return Err(Failure::new(
                "no-5xx",
                format!("{label} returned {status}: {text}"),
            ));
        }
        for secret in self.env.secrets.iter() {
            if text.contains(secret.as_str()) {
                return Err(Failure::new(
                    "no-secret-echo",
                    format!("{label} echoed a secret"),
                ));
            }
        }
        Ok(reply)
    }

    /// Runs background work and the replicas' connections until neither
    /// moves: every frame each side sent has been handled.
    pub(crate) async fn settle_connections(&self, cloud: &ServicesFake) {
        let mut still = 0;
        let mut last = None;
        while still < 4 {
            self.env.shared.background.settle().await;
            tokio::task::yield_now().await;
            let now = cloud.cloud().settle_mark();
            if last == Some(now) {
                still += 1;
            } else {
                still = 0;
                last = Some(now);
            }
        }
    }
}

impl Requests<'_> {
    /// Sends one prepared request to its replica.
    pub(crate) async fn send(
        &self,
        cloud: &ServicesFake,
        request: &Prepared,
    ) -> Result<Reply, Failure> {
        self.call(
            cloud,
            request.replica,
            request.method.clone(),
            &request.path,
            Auth::Bearer(&request.credential),
            request.body.clone(),
        )
        .await
    }
}
