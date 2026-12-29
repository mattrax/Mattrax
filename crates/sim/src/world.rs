//! The Mattrax world: server replicas on one depot, the people who use them, a
//! model of what each action should have done, and the checks run after every
//! step. Everything runs on the calling task, so a trial is a pure function of
//! its seed and its actions.

use crate::state::tenant::{
    AndroidDevice, DeploymentModel, DeviceModel, Platform, ServerDevice, TenantModel,
};

use crate::base::config::{
    PUBLIC_HOST, PUBLIC_URL, Provider, SERVICES_HOST, SERVICES_URL, ServicesMode, TENANT_NAME,
    WorldConfig, config_json, sso_provider,
};
use crate::base::failure::{
    Auth, Failure, Reply, confirmed, expect, expect_code, expect_denied, refreshing,
};

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use http::{Method, StatusCode};
use mttx_api_backend::Authority;
use mttx_api_backend::crypto::SecretCrypto;
use mttx_api_backend::settings::Settings;
use mttx_api_backend::state::{ApiState, Seams};
use mttx_api_backend::{app_router, identity::sessions, install_tls_provider, validate_app_access};
use mttx_depot::{CommandState, Depot};
use mttx_domain::{Clock, DeviceActionKind, DevicePlatform, DeviceState, Entropy, TenantId};
use mttx_storage::Storage;
use mttx_testkit::{Credential, DpopKey, TestRequest};
use serde_json::{Value, json};

use crate::base::people::{Actor, Grant, Role};
use crate::base::seams::{Background, SimEntropy, VirtualClock};
use crate::cli::{MemFiles, ReplicaEgress, Routers};
use crate::creators::{Creator, OPERATOR_SECRET, WRONG_SECRET};
use crate::faults::{CrashGate, Sched};
use crate::idp;
use crate::idp::SimIdp;
use crate::net::Net;
use crate::race::Prepared;
use crate::state::grants::Extras;
use crate::state::judge::{genesis_of, id_of};
use crate::state::tenant::CreatedBy;
use crate::trace::Action;
use crate::trace::EnrollTwist;
use android_dm_policy::DeviceFacts;
use android_dm_policy::ManagementMode;
use android_dm_protocol::{
    DeviceDescriptor, EncryptedResponse, EnrollmentCompleteResponse, MDM_PREFIX, SyncRequest,
    envelope,
};
use mttx_api_backend::http::sign_in::handoffs::HANDOFF_COOKIE;
use mttx_api_backend::identity::sign_in;
use mttx_api_backend::identity::sign_in::Origin;
use mttx_api_backend::identity::sso::BINDING_COOKIE;
use mttx_client::Context;
use mttx_domain::EntropyRng;
use mttx_services_sdk::Allowance;
use mttx_testkit::{DeviceKey, EnrollmentStart};

const CLI_CREDENTIALS: &str = "/home/sim/.config/mattrax/credentials.json";

const CRYPTO_KEY: [u8; 32] = [7; 32];
/// The home tenant's administrator, who is none of the actors.
const HOME_ADMIN: &str = "operator@example.test";
pub(crate) const EVIL_ORIGIN: &str = "https://evil.example";
pub(crate) const SESSION_COOKIE: &str = "__Host-mattrax_session";
/// The server provider's `max_session_age` (the default, 12 hours).
pub(crate) const MAX_SESSION_AGE: i64 = 12 * 3600;
/// Claims older than this are refreshed with the IdP before a request uses them.
const REFRESH_AFTER: i64 = sessions::REFRESH_AFTER_SECONDS;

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

/// The longest single clock advance: two days, past every session lifetime.
pub const MAX_ADVANCE: u64 = 2 * 24 * 3600;

/// The most days one `AgeDays` step moves the clock: past the 90-day default retention.
pub const MAX_AGE_DAYS: u64 = 120;

/// What a request sent to the server is meant to make the model record.
#[derive(Clone, Debug)]
pub(crate) enum Intent {
    /// A tenant creation: the ID it asks for, who asked, and the creator the
    /// server records if it trusts the grant.
    Creation {
        id: TenantId,
        actor: Actor,
        created_by: Option<CreatedBy>,
    },
    /// A deployment on tenant index `tenant`. Its version is 0 until the depot names it.
    Deployment {
        tenant: usize,
        deployment: DeploymentModel,
    },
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

/// What a module needs to build its part of a world.
pub(crate) struct Ctx<'a> {
    pub clock: &'a Arc<dyn Clock>,
    pub entropy: &'a Arc<dyn Entropy>,
    pub net: &'a Arc<Net>,
    pub idp: &'a Arc<SimIdp>,
    pub config: WorldConfig,
}

/// The session a CLI holds through the people's provider, as the world knows it.
#[derive(Clone)]
struct CliSession {
    /// The IdP grant behind the session.
    refresh: String,
    /// The session token the CLI stored.
    secret: String,
    /// The tenant whose provider it came through (`None` for `mattrax`).
    tenant: Option<TenantId>,
}

/// One person's CLI: its credentials file, the session it holds and whether
/// it's signed in to the Mattrax account.
pub(crate) struct CliModel {
    files: Arc<MemFiles>,
    session: Option<CliSession>,
    account: bool,
}

/// The sessions a CLI stores for the world's server: each one's token, by
/// provider identity.
fn stored_sessions(context: &Context) -> Result<BTreeMap<String, String>, Failure> {
    Ok(mttx_client::Credentials::load(context)
        .map_err(|error| Failure::new("cli", error))?
        .sessions(PUBLIC_URL)
        .map(|(identity, credential)| (identity.to_string(), credential.token.clone()))
        .collect())
}

/// A sign-in replaces only the session for its own server and provider: every
/// other stored session is untouched, and the new one is stored under its
/// provider. `signed` is the new session's provider identity and token.
fn judge_replacement(
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
    signed: Option<(&str, &str)>,
) -> Result<(), Failure> {
    let mut expected = before.clone();
    if let Some((identity, token)) = signed {
        expected.insert(identity.to_owned(), token.to_owned());
    }
    if *after != expected {
        return Err(Failure::new(
            "sign-in-replaces-same-provider",
            format!(
                "a sign-in through {:?} left the CLI with sessions through {:?}, before it held {:?}",
                signed.map(|(identity, _)| identity),
                after.keys().collect::<Vec<_>>(),
                before.keys().collect::<Vec<_>>()
            ),
        ));
    }
    Ok(())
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
            egress: Arc::new(crate::net::ReplicaNet {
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
        settings.tenant_creators = Some(crate::creators::creators_setting(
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
        crate::apple::trust_device_ca(&mut state)?;
        Ok((state, authority))
    }
}

/// The state every domain shares: the replicas, the people's sessions, the
/// model of tenants, and what the trial records.
pub(crate) struct Env {
    shared: Shared,
    replicas: Vec<Replica>,
    /// Each actor's sessions that haven't ended. Some may be unusable for now:
    /// stale while the IdP is down.
    pub(crate) actors: BTreeMap<Actor, Vec<Session>>,
    /// Sessions that were signed out. None of them may ever work again.
    pub(crate) signed_out: Vec<(Actor, Credential)>,
    /// Sessions the server ended on its own: too old, or refused by the IdP.
    pub(crate) ended: Vec<(Actor, Credential)>,
    /// Every secret ever issued. No response may contain one.
    pub(crate) secrets: Vec<String>,
    tenants: Vec<TenantModel>,
    /// In worlds whose people sign in through a tenant provider, the tenant
    /// their sessions come from. No action touches it, and no actor has
    /// access to it, as a tenant another team runs on the same server.
    pub(crate) home: Option<TenantId>,
    /// The replicas' routers, as the CLI's network sees them.
    pub(crate) routers: Arc<Routers>,
    pub(crate) clis: BTreeMap<Actor, CliModel>,
    coverage: BTreeSet<&'static str>,
    /// The seed the world was built from.
    pub(crate) seed: u64,
    /// The secret hashes of sessions the server will refresh on their next
    /// request whose refresh another request has claimed.
    pub(crate) refresh_claims: BTreeSet<String>,
    /// The secret hashes of sessions whose stored claims are due a refresh.
    pub(crate) due: BTreeSet<String>,
    /// Steps applied so far. Rotates the replica that answers denied probes.
    pub(crate) steps: usize,
    /// Whether the step being run injected an outage, so a 503 is expected.
    pub(crate) outage: bool,
    /// The last check of the Cloud Services allowance.
    pub(crate) allowance_checked: Option<crate::properties::AllowanceCheck>,
    /// Counts commits and crashes a delivery after its k-th.
    pub(crate) gate: Arc<CrashGate>,
    /// The solo request in flight whose reply the model hasn't read back. A call
    /// that times out, or a crash after a commit, leaves it for resync.
    pub(crate) intent: Option<Intent>,
    /// Interleaves concurrent steps and records the picks.
    pub(crate) sched: Sched,
    /// Every transition a machine built, and whether its table allows it.
    pub(crate) observed: std::rc::Rc<std::cell::RefCell<Vec<mttx_machine::observe::Observed>>>,
    /// The DNS resolver the server verifies domains with.
    pub(crate) dns: Arc<crate::lifecycle::Dns>,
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

/// One trial's world.
pub struct World {
    pub(crate) env: Env,
    _observer: mttx_machine::observe::Installed,
    pub(crate) services: crate::services::ServicesWorld,
    pub(crate) apple: crate::apple::AppleWorld,
    pub(crate) ci: crate::ci::CiWorld,
    pub(crate) saml: crate::saml::SamlWorld,
    /// What the audit log must hold, and the tailing clients.
    pub(crate) audit: crate::audit::AuditLedger,
}

impl World {
    /// Builds `replicas` servers on one in-memory depot, with the environment
    /// the seed picks, and signs every actor in.
    pub async fn new(seed: u64, replicas: usize) -> Result<Self, Failure> {
        Self::with_config(seed, replicas, WorldConfig::from_seed(seed)).await
    }

    /// Builds a world with an explicit environment.
    pub async fn with_config(
        seed: u64,
        replicas: usize,
        config: WorldConfig,
    ) -> Result<Self, Failure> {
        install_tls_provider();
        let clock: Arc<dyn Clock> = Arc::new(VirtualClock::new());
        let entropy: Arc<dyn Entropy> = Arc::new(SimEntropy::new(seed));
        let gate = Arc::new(CrashGate::default());
        let depot: Arc<Depot> = Arc::new(
            Depot::connect_sqlite_same_thread_gated(
                "sqlite::memory:",
                Arc::clone(&clock),
                Arc::clone(&entropy),
                Arc::clone(&gate) as Arc<dyn mttx_sql::sqlite::CommitGate>,
            )
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?,
        );
        let observed = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = std::rc::Rc::clone(&observed);
        let observer = mttx_machine::observe::install(move |transition| {
            sink.borrow_mut().push(transition);
        });
        let mut settings = Settings::for_tests(PUBLIC_URL);
        let net = Arc::new(Net::default());
        let dns = Arc::new(crate::lifecycle::Dns::default());
        net.register(
            crate::lifecycle::DNS_HOST,
            Arc::clone(&dns) as Arc<dyn mttx_egress::Egress>,
        );
        settings.dns_url = format!("https://{}/dns-query", crate::lifecycle::DNS_HOST);
        let idp = match config.provider {
            Provider::Tenant => {
                let idp = Arc::new(SimIdp::new(Arc::clone(&clock), Arc::clone(&entropy)));
                net.register(idp::HOST, Arc::clone(&idp) as Arc<dyn mttx_egress::Egress>);
                idp
            }
            Provider::Mattrax => Arc::new(SimIdp::mattrax_sso(
                SERVICES_URL,
                Arc::clone(&clock),
                Arc::clone(&entropy),
            )),
        };
        settings.services_url = match config.services {
            ServicesMode::Off => None,
            ServicesMode::SelfHosted | ServicesMode::Cloud => Some(SERVICES_URL.to_owned()),
        };
        let ctx = Ctx {
            clock: &clock,
            entropy: &entropy,
            net: &net,
            idp: &idp,
            config,
        };
        let services = crate::services::ServicesWorld::new(&ctx);
        let apple = crate::apple::AppleWorld::new(&ctx);
        let ci = crate::ci::CiWorld::new(&ctx);
        let saml = crate::saml::SamlWorld::new(&ctx);
        let shared = Shared {
            settings,
            storage: Arc::new(mttx_storage::MemoryStorage::default()),
            depot,
            clock,
            entropy,
            background: Arc::new(Background::default()),
            idp,
            net,
            config,
        };
        let services_on = config.services != ServicesMode::Off;
        let mut built = Vec::new();
        let routers = Arc::new(Routers::default());
        for index in 0..replicas.max(1) {
            let (state, authority) = shared.state(index, services_on).await?;
            let replica = Replica::new(state, authority, services_on);
            routers.set(index, Arc::clone(&replica.router));
            built.push(replica);
        }
        let mut world = Self {
            env: Env {
                shared,
                replicas: built,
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
            },
            _observer: observer,
            audit: crate::audit::AuditLedger::default(),
            services,
            apple,
            ci,
            saml,
        };
        world.settle_connections().await;
        if config.provider == Provider::Tenant {
            world.create_home().await?;
        }
        for actor in Actor::ALL {
            world.sign_in(actor).await?;
        }
        Ok(world)
    }

    /// Creates the home tenant with the operator's setup secret: its genesis names the
    /// `sso` provider and makes someone who isn't an actor its administrator.
    async fn create_home(&mut self) -> Result<(), Failure> {
        let id = self.env.replica(0).state.new_id::<TenantId>();
        let mut config = json!({ "tenant": {
            "id": id,
            "name": "Home",
            "access": [{ "provider": crate::base::config::PROVIDER_ID, "email": HOME_ADMIN, "role": Role::Administrator.name() }],
        } });
        config["tenant"]["providers"] = json!([sso_provider()]);
        let reply = self
            .browser(
                0,
                Method::POST,
                "/api/v1/tenants",
                &[],
                Some(
                    json!({ "tenant_id": id, "name": "Home", "setup_secret": OPERATOR_SECRET, "config": config }),
                ),
            )
            .await?;
        expect(&reply, "setup", |status| status == 201)?;
        self.env.home = Some(id);
        Ok(())
    }

    /// The identity key of the people's provider, as sessions record it.
    pub(crate) fn people_identity(&self) -> String {
        match self.config().provider {
            Provider::Tenant => mttx_config_schema::oidc_identity(
                crate::base::config::ISSUER,
                crate::base::config::CLIENT_ID,
            ),
            Provider::Mattrax => self
                .env
                .replicas()
                .find_map(|replica| replica.state.mattrax_identity())
                .unwrap_or_default(),
        }
    }

    /// The provider ID access entries for the people name.
    pub(crate) fn people_provider(&self) -> &'static str {
        match self.config().provider {
            Provider::Tenant => crate::base::config::PROVIDER_ID,
            Provider::Mattrax => mttx_config_schema::MATTRAX_PROVIDER,
        }
    }

    /// The body of `POST /internal/auth/sso/start` through the people's provider:
    /// `mattrax`, or the `sso` provider of `tenant` (the home tenant when none
    /// is given).
    pub(crate) fn sso_start_body(&self, tenant: Option<&str>, handoff: Option<&str>) -> Value {
        let mut body = match (
            self.config().provider,
            tenant.or(self.env.home.as_ref().map(TenantId::as_str)),
        ) {
            (Provider::Tenant, Some(tenant)) => json!({
                "provider": crate::base::config::PROVIDER_ID,
                "tenant": tenant,
                "return_to": "/",
            }),
            _ => json!({ "provider": mttx_config_schema::MATTRAX_PROVIDER, "return_to": "/" }),
        };
        if let Some(handoff) = handoff {
            body["handoff"] = json!(handoff);
        }
        body
    }

    /// The environment this world was built with.
    pub fn config(&self) -> WorldConfig {
        self.env.config().clone()
    }

    /// The requirements this world has reached so far, such as `cross-site-refused`.
    pub fn coverage(&self) -> &BTreeSet<&'static str> {
        self.env.covered()
    }

    /// Whether any replica has seen every `coverage` label the trial needs.
    pub fn replicas(&self) -> usize {
        self.env.replica_count()
    }

    /// Signs `actor` in at the IdP and creates a DPoP-bound session holding the
    /// IdP's refresh token, as the CLI's device flow does.
    pub(crate) async fn sign_in(&mut self, actor: Actor) -> Result<(), Failure> {
        let Some(refresh) = self.env.idp().sign_in(actor.email().as_str()) else {
            self.env.cover("idp-refused-sign-in");
            return Ok(());
        };
        let key = DpopKey::generate_from(&**self.env.entropy());
        let email = actor.email();
        let state = Arc::clone(&self.env.replica(0).state);
        let claims =
            json!({ "sub": email.as_str(), "email": email.as_str(), "email_verified": true });
        let identity =
            sign_in::identity_from_claims(&self.people_identity(), email.as_str(), &claims);
        let origin = match &self.env.home {
            Some(home) => Origin::Tenant(home.clone(), crate::base::config::PROVIDER_ID.to_owned()),
            None => Origin::Mattrax,
        };
        let sealed = state
            .secrets
            .crypto
            .encrypt_string(sign_in::SECRET_PURPOSE, &refresh)
            .map_err(|error| Failure::new("sign-in", format!("{error:?}")))?;
        let secret = sessions::create(
            &state.env(),
            &sign_in::SignIn {
                identity,
                origin,
                idp_refresh_token: Some(sealed),
            },
            Some(key.thumbprint()),
        )
        .await
        .map_err(|error| Failure::new("sign-in", format!("{error:?}")))?;
        self.env.secrets.push(secret.clone());
        self.env.secrets.push(refresh.clone());
        self.env.actors.entry(actor).or_default().push(Session {
            credential: Credential { secret, key },
            refresh,
        });
        Ok(())
    }

    pub(crate) fn now_unix(&self) -> i64 {
        self.env
            .clock()
            .now()
            .to_offset_date_time()
            .unix_timestamp()
    }

    /// Seconds since the IdP last vouched for this session's claims, which is
    /// when the server last checked them.
    pub(crate) fn age(&self, session: SessionRef<'_>) -> i64 {
        self.now_unix()
            - self
                .env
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
                || (!self.idp_down_anywhere() && self.env.idp().is_active(actor.email().as_str())))
    }

    /// Whether `replica` can't reach the people's IdP: it is down, or the people sign
    /// in through Mattrax SSO and the replica hasn't had its client secret from Cloud
    /// Services' `hello` since it started.
    pub(crate) fn idp_down_for(&self, replica: usize) -> bool {
        self.env.idp().is_down()
            || (self.config().provider == Provider::Mattrax
                && self
                    .env
                    .replica(self.replica(replica))
                    .state
                    .cloud
                    .services
                    .client_secret()
                    .is_none())
    }

    /// Whether some replica can't reach the people's IdP.
    pub(crate) fn idp_down_anywhere(&self) -> bool {
        (0..self.env.replica_count()).any(|replica| self.idp_down_for(replica))
    }

    /// Whether the server will refresh this session's claims on its next
    /// request: the IdP confirmed them too long ago, or the server never
    /// stored a confirmation the IdP gave, because the request crashed.
    pub(crate) fn needs_refresh(&self, session: SessionRef<'_>) -> bool {
        self.age(session) > REFRESH_AFTER
            || self
                .env
                .due
                .contains(&sessions::session_key(session.secret))
    }

    /// Whether another request holds the claim to refresh this session's
    /// claims, as last read from the depot. While it does and the claims are
    /// due, the server answers `503 session-refreshing`.
    pub(crate) fn refreshing(&self, session: SessionRef<'_>) -> bool {
        self.env
            .refresh_claims
            .contains(&sessions::session_key(session.secret))
    }

    /// Reads which sessions' claims the server holds as due for a refresh,
    /// and which of those another request has claimed to refresh.
    pub(crate) async fn load_refresh_claims(&mut self) -> Result<(), Failure> {
        let now = self.env.clock().now();
        let stale = sessions::stale(&self.env.replica(0).state.env(), now)
            .await
            .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
        self.env.refresh_claims = stale.refreshing;
        self.env.due = stale.due;
        Ok(())
    }

    pub(crate) fn replica(&self, index: usize) -> usize {
        index % self.env.replica_count()
    }

    /// The actor's sessions the server accepts right now.
    pub(crate) fn credentials(&self, actor: Actor) -> Vec<&Credential> {
        self.env
            .actors
            .get(&actor)
            .into_iter()
            .flatten()
            .filter(|session| self.usable(actor, session.view()))
            .map(|session| &session.credential)
            .collect()
    }

    pub(crate) fn first_credential(&self, actor: Actor) -> Option<&Credential> {
        self.credentials(actor).into_iter().next()
    }

    pub(crate) fn tenant(&self, index: usize) -> Option<usize> {
        (index < self.env.tenant_count()).then_some(index)
    }

    pub(crate) fn role_of(&self, actor: Actor, tenant: usize) -> Option<Role> {
        if !self.env.tenant(tenant).live() {
            return None;
        }
        self.env
            .tenant(tenant)
            .active_access()
            .and_then(|access| access.get(&actor))
            .copied()
    }

    /// The tenants that `actor` should see: those whose active configuration names them.
    pub(crate) fn visible(&self, actor: Actor) -> BTreeSet<TenantId> {
        self.env
            .tenants()
            .filter(|tenant| tenant.live())
            .filter(|tenant| {
                tenant
                    .active_access()
                    .is_some_and(|access| access.contains_key(&actor))
            })
            .map(|tenant| tenant.id.clone())
            .collect()
    }

    pub(crate) fn iat(&self) -> i64 {
        self.env
            .clock()
            .now()
            .to_offset_date_time()
            .unix_timestamp()
    }

    pub(crate) fn jti(&self) -> String {
        mttx_domain::new_ulid(&**self.env.clock(), &**self.env.entropy()).to_string()
    }

    /// Sends one request to `replica`. Fails the trial on a 5xx or on any
    /// response that contains a session secret.
    /// Commits the draft a create request returned, as a client does once the draft's files are
    /// uploaded. A create that didn't return a draft is returned unchanged.
    pub(crate) async fn commit_created(
        &self,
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
        replica: usize,
        method: Method,
        path: &str,
        auth: Auth<'_>,
        body: Option<Value>,
    ) -> Result<Reply, Failure> {
        let replica = self.replica(replica);
        let url = format!("{PUBLIC_URL}{path}");
        let mut request: TestRequest<'_> =
            TestRequest::new(&*self.env.replica(replica).router, method.clone(), path);
        let label = format!("{method} {path} on replica {replica}");
        match auth {
            Auth::Bearer(credential) => {
                let proof = credential.key.proof_at(
                    method.as_str(),
                    &url,
                    Some(&credential.secret),
                    self.iat(),
                    &self.jti(),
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
        self.finish(path, &label, request).await
    }

    /// Sends a browser's request to `replica`, with the headers it carries.
    pub(crate) async fn browser(
        &self,
        replica: usize,
        method: Method,
        path: &str,
        headers: &[(&'static str, String)],
        body: Option<Value>,
    ) -> Result<Reply, Failure> {
        let replica = self.replica(replica);
        let label = format!("{method} {path} on replica {replica}");
        let mut request: TestRequest<'_> =
            TestRequest::new(&*self.env.replica(replica).router, method, path);
        for (name, value) in headers {
            request = request.header(name, value.clone());
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        self.finish(path, &label, request).await
    }

    /// Sends `request` and judges the response: no 5xx without an injected
    /// outage, and no secret the world issued echoed back.
    /// Sends a request for \`path\` and judges the reply. Every refusal of a tenant route is noted,
    /// whichever transport sent it, so the audit check can match each denial the server logged.
    pub(crate) async fn finish(
        &self,
        path: &str,
        label: &str,
        request: TestRequest<'_>,
    ) -> Result<Reply, Failure> {
        let response = request.send().await;
        let text = response.text();
        let reply = self.judge(label, response.status.as_u16(), response.headers, &text)?;
        self.note_refusal(path, reply.status, reply.code());
        Ok(reply)
    }

    /// Judges a response: no 5xx without an injected outage, and no secret the
    /// world issued echoed back.
    pub(crate) fn judge(
        &self,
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
        let outage = (status == 502 || status == 503)
            && (self.env.outage
                || (self.idp_down_anywhere() && reply.code() == Some("idp-unavailable")));
        let ungreeted = self.env.replicas().any(|replica| {
            replica.state.services_enabled()
                && replica.state.cloud.services.client_secret().is_none()
        });
        let outage = outage
            || ((self.services.unverifiable() || ungreeted)
                && status == 503
                && text.contains("\"services-unavailable\""))
            || (status == 503 && reply.code() == Some("session-refreshing"));
        if status >= 500 && !outage {
            return Err(Failure::new(
                "no-5xx",
                format!("{label} returned {status}: {text}"),
            ));
        }
        for secret in &self.env.secrets {
            if text.contains(secret.as_str()) {
                return Err(Failure::new(
                    "no-secret-echo",
                    format!("{label} echoed a secret"),
                ));
            }
        }
        Ok(reply)
    }

    /// A browser signs in through the people's provider, from `tenant`'s
    /// sign-in page when given, to decide `handoff`, and confirms it with
    /// `user_code`, after a wrong code first when `wrong_code_first`. Returns
    /// `None` when the IdP refused the sign-in.
    #[expect(
        clippy::too_many_arguments,
        reason = "each argument is a separate choice of the flow being judged"
    )]
    pub(crate) async fn browser_confirm(
        &self,
        replica: usize,
        actor: Actor,
        tenant: Option<&str>,
        handoff: &str,
        user_code: &str,
        device_user: Option<&str>,
        wrong_code_first: bool,
    ) -> Result<Option<Reply>, Failure> {
        let origin = ("origin", PUBLIC_URL.to_owned());
        let start = self
            .browser(
                replica,
                Method::POST,
                "/internal/auth/sso/start",
                std::slice::from_ref(&origin),
                Some(self.sso_start_body(tenant, Some(handoff))),
            )
            .await?;
        if start.status != 303 {
            if self.idp_down_for(replica) {
                return Ok(None);
            }
            return Err(Failure::new(
                "sign-in",
                format!(
                    "starting a sign-in returned {} {}",
                    start.status, start.body
                ),
            ));
        }
        let location = start
            .header("location")
            .and_then(|location| url::Url::parse(location).ok())
            .ok_or_else(|| Failure::new("sign-in", "the sign-in start has no redirect"))?;
        let query = |key: &str| {
            location
                .query_pairs()
                .find_map(|(name, value)| (name == key).then(|| value.into_owned()))
        };
        let (Some(nonce), Some(state), Some(binding)) =
            (query("nonce"), query("state"), start.cookie(BINDING_COOKIE))
        else {
            return Err(Failure::new(
                "sign-in",
                format!(
                    "the sign-in start redirected to {location} without a nonce, state or binding"
                ),
            ));
        };
        let Some(code) = self.env.idp().authorize(actor.email().as_str(), &nonce) else {
            return Ok(None);
        };
        let callback = self
            .browser(
                replica,
                Method::GET,
                &format!("/auth/sso/callback?code={code}&state={state}"),
                &[("cookie", format!("{BINDING_COOKIE}={binding}"))],
                None,
            )
            .await?;
        let Some(handoff_cookie) = callback.cookie(HANDOFF_COOKIE) else {
            if (400..500).contains(&callback.status) {
                return Ok(Some(callback));
            }
            return Err(Failure::new(
                "sign-in",
                format!(
                    "the callback returned {} {} without an handoff cookie",
                    callback.status, callback.body
                ),
            ));
        };
        let headers = [
            origin,
            ("cookie", format!("{HANDOFF_COOKIE}={handoff_cookie}")),
        ];
        let path = format!("/internal/handoffs/{handoff}/confirm");
        let decide = |code: String| {
            let mut body = json!({ "user_code": code });
            if let Some(ownership) = device_user {
                body["ownership"] = json!(ownership);
            }
            body
        };
        if wrong_code_first {
            let wrong = self
                .browser(
                    replica,
                    Method::POST,
                    &path,
                    &headers,
                    Some(decide("WRONG-CODE".to_owned())),
                )
                .await?;
            if confirmed(&wrong) {
                return Err(Failure::new(
                    "single-use",
                    format!("a wrong code confirmed {handoff}: {}", wrong.body),
                ));
            }
        }
        let decided = self
            .browser(
                replica,
                Method::POST,
                &path,
                &headers,
                Some(decide(user_code.to_owned())),
            )
            .await?;
        if wrong_code_first && confirmed(&decided) {
            return Err(Failure::new(
                "single-use",
                format!("handoff {handoff} was confirmed after a wrong code denied it"),
            ));
        }
        if confirmed(&decided) {
            let again = self
                .browser(
                    replica,
                    Method::POST,
                    &path,
                    &headers,
                    Some(decide(user_code.to_owned())),
                )
                .await?;
            if confirmed(&again) {
                return Err(Failure::new(
                    "single-use",
                    format!("handoff {handoff} was confirmed twice"),
                ));
            }
        }
        Ok(Some(decided))
    }

    pub(crate) fn cli_context(&self, actor: Actor, replica: usize) -> Context {
        let files = self
            .env
            .clis
            .get(&actor)
            .map(|cli| Arc::clone(&cli.files))
            .unwrap_or_else(|| Arc::new(MemFiles::new(Arc::clone(&self.env.clock()))));
        let services_on = self.config().services != ServicesMode::Off;
        Context {
            clock: Arc::clone(&self.env.clock()),
            entropy: Arc::clone(&self.env.entropy()),
            egress: Arc::new(ReplicaEgress {
                routers: Arc::clone(&self.env.routers),
                replica: self.replica(replica),
                host: PUBLIC_HOST,
                services: services_on.then(|| {
                    (
                        SERVICES_HOST,
                        Arc::clone(&self.services.fake) as Arc<dyn mttx_egress::Egress>,
                    )
                }),
            }),
            files: files as Arc<dyn mttx_client::Files>,
            credentials_path: CLI_CREDENTIALS.into(),
            oidc_token: None,
            github_oidc: None,
            services_url: services_on.then(|| SERVICES_URL.to_owned()),
        }
    }

    /// The actor's CLI, made with an empty credentials file if it has none.
    fn cli(&mut self, actor: Actor) -> &mut CliModel {
        let clock = Arc::clone(&self.env.clock());
        self.env.clis.entry(actor).or_insert_with(|| CliModel {
            files: Arc::new(MemFiles::new(clock)),
            session: None,
            account: false,
        })
    }

    /// Whether the actor's CLI holds a session through the people's provider
    /// that the server accepts now.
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
            self.env
                .tenants()
                .any(|model| &model.id == tenant && model.live())
        })
    }

    fn cli_session(&self, actor: Actor) -> Option<&CliSession> {
        self.env.clis.get(&actor)?.session.as_ref()
    }

    /// Whether the actor's CLI is signed in to the Mattrax account.
    pub(crate) fn cli_account(&self, actor: Actor) -> bool {
        self.env.clis.get(&actor).is_some_and(|cli| cli.account)
    }

    /// Whether the actor's CLI holds a device-flow session another request is
    /// refreshing, which answers `503` until it's done.
    fn cli_refreshing(&self, actor: Actor) -> bool {
        self.cli_session(actor).is_some_and(|session| {
            self.refreshing(SessionRef {
                refresh: &session.refresh,
                secret: &session.secret,
            })
        })
    }

    /// Whether anything outside the server would make a CLI step fail: an
    /// outage, or an IdP that no longer knows the actor. Another request
    /// refreshing the CLI's session also makes the step fail with `503`.
    fn cli_disturbed(&mut self, actor: Actor) -> bool {
        if self.cli_refreshing(actor) {
            self.env.cover("cli-session-refreshing");
            return true;
        }
        self.idp_down_anywhere()
            || self.services.is_down()
            || !self.env.idp().is_active(actor.email().as_str())
    }

    /// Fails the step if the CLI saw a server error that no outage explains.
    pub(crate) fn cli_errors(&self) -> Result<(), Failure> {
        let errors = self.env.routers.take_errors();
        let unexplained: Vec<&String> = errors
            .iter()
            .filter(|error| !(self.idp_down_anywhere() && error.contains("idp-unavailable")))
            .collect();
        if unexplained.is_empty() {
            Ok(())
        } else {
            Err(Failure::new(
                "no-5xx",
                format!("the CLI saw {unexplained:?}"),
            ))
        }
    }

    /// `mttx auth login`: the Mattrax account with `account`; otherwise the
    /// server's device sign-in, from one of the actor's tenants when people
    /// sign in through a tenant provider, confirmed in a browser.
    async fn cli_sign_in(
        &mut self,
        actor: Actor,
        replica: usize,
        wrong_code: bool,
        account: bool,
    ) -> Result<(), Failure> {
        if account {
            return self.cli_account_sign_in(actor, wrong_code).await;
        }
        if self.cli_session_usable(actor) {
            return Ok(());
        }
        let tenant_id = match self.config().provider {
            Provider::Tenant => match self.visible(actor).into_iter().next() {
                Some(tenant) => Some(tenant),
                None => return Ok(()),
            },
            Provider::Mattrax => None,
        };
        self.cli(actor);
        let context = self.cli_context(actor, replica);
        let before = stored_sessions(&context)?;
        let (decision, signed) = {
            let (sender, receiver) = tokio::sync::oneshot::channel::<(String, String)>();
            let cli = mttx_client::signin::sign_in(
                &context,
                PUBLIC_URL,
                tenant_id.as_ref(),
                move |authorization| {
                    let _ = sender.send((
                        authorization.user_code.clone(),
                        authorization.verification_uri_complete.clone(),
                    ));
                },
            );
            tokio::pin!(cli);
            let browser = async {
                let Ok((user_code, handoff_url)) = receiver.await else {
                    return Ok(None);
                };
                let handoff = handoff_url
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                self.browser_confirm(
                    replica,
                    actor,
                    tenant_id.as_ref().map(TenantId::as_str),
                    &handoff,
                    &user_code,
                    None,
                    wrong_code,
                )
                .await
            };
            tokio::pin!(browser);
            let mut finished = None;
            let confirmed = std::future::poll_fn(|cx| {
                if finished.is_none()
                    && let std::task::Poll::Ready(signed) = cli.as_mut().poll(cx)
                {
                    finished = Some(signed);
                }
                browser.as_mut().poll(cx)
            })
            .await;
            let decided = matches!(&confirmed, Ok(Some(_)));
            let signed = match finished {
                Some(signed) => Some(signed),
                None if decided => Some(cli.await),
                None => None,
            };
            (confirmed, signed)
        };
        self.cli_errors()?;
        let Some(reply) = decision? else {
            self.env.cover("cli-sign-in-refused");
            return Ok(());
        };
        let signed = signed.ok_or_else(|| {
            Failure::new(
                "cli-sign-in",
                "the handoff was decided but the CLI never finished",
            )
        })?;
        if wrong_code {
            if signed.is_ok() {
                return Err(Failure::new(
                    "single-use",
                    "the CLI signed in after a wrong code denied its handoff",
                ));
            }
            judge_replacement(&before, &stored_sessions(&context)?, None)?;
            self.env.cover("wrong-code");
            return Ok(());
        }
        if !confirmed(&reply) {
            return Err(Failure::new(
                "handoff",
                format!(
                    "confirming the CLI returned {} {}",
                    reply.status, reply.body
                ),
            ));
        }
        let credential = signed.map_err(|error| Failure::new("cli-sign-in", error.to_string()))?;
        let after = stored_sessions(&context)?;
        let identity = after
            .iter()
            .find(|(_, token)| **token == credential.token)
            .map(|(identity, _)| identity.clone())
            .unwrap_or_default();
        if credential.email.as_deref() != Some(actor.email().as_str())
            || identity != self.people_identity()
        {
            return Err(Failure::new(
                "cli-identity",
                format!(
                    "{actor:?} signed in to the CLI as {:?} through {identity}",
                    credential.email
                ),
            ));
        }
        judge_replacement(&before, &after, Some((&identity, &credential.token)))?;
        let refresh = self
            .env
            .idp()
            .latest_grant(actor.email().as_str())
            .ok_or_else(|| Failure::new("cli-sign-in", "the IdP granted nothing"))?;
        self.env.secrets.push(credential.token.clone());
        self.env.secrets.push(refresh.clone());
        self.cli(actor).session = Some(CliSession {
            refresh,
            secret: credential.token,
            tenant: tenant_id,
        });
        self.env.cover("cli-sign-in");
        Ok(())
    }

    /// `mttx auth login` with no server: the Mattrax account's device sign-in
    /// on Cloud Services, confirmed on mattrax.app, or denied there after a
    /// wrong code. No server session changes.
    async fn cli_account_sign_in(&mut self, actor: Actor, wrong_code: bool) -> Result<(), Failure> {
        if self.config().services == ServicesMode::Off
            || self.cli_account(actor)
            || self.services.is_down()
            || !self.services.fake.account_active(actor.email().as_str())
        {
            return Ok(());
        }
        self.cli(actor);
        let context = self.cli_context(actor, 0);
        let before = stored_sessions(&context)?;
        let fake = Arc::clone(&self.services.fake);
        let (sender, receiver) = tokio::sync::oneshot::channel::<String>();
        let mut sender = Some(sender);
        let cli = mttx_client::account::sign_in_account(&context, move |user_code, _| {
            if let Some(sender) = sender.take() {
                let _ = sender.send(user_code.to_owned());
            }
        });
        let browser = async {
            if let Ok(user_code) = receiver.await {
                fake.decide_device(&user_code, actor.email().as_str(), !wrong_code);
            }
        };
        let (signed, ()) = tokio::join!(cli, browser);
        let after = stored_sessions(&context)?;
        judge_replacement(&before, &after, None)?;
        if wrong_code {
            if signed.is_ok() {
                return Err(Failure::new(
                    "single-use",
                    "the CLI signed in to the Mattrax account after the handoff was denied",
                ));
            }
            self.env.cover("cli-account-denied");
            return Ok(());
        }
        let stored = signed.map_err(|error| Failure::new("cli-account", error.to_string()))?;
        if stored.email.as_deref() != Some(actor.email().as_str()) {
            return Err(Failure::new(
                "cli-identity",
                format!(
                    "{actor:?} signed in to the Mattrax account as {:?}",
                    stored.email
                ),
            ));
        }
        self.env.secrets.push(stored.token.clone());
        self.cli(actor).account = true;
        self.env.cover("cli-account-sign-in");
        Ok(())
    }

    /// `mttx tenants list`: the CLI lists exactly the tenants the active
    /// configurations grant the actor through what it holds. With the account,
    /// `mattrax` is listed through a fresh ID token rather than a stored session.
    async fn cli_list_tenants(&mut self, actor: Actor, replica: usize) -> Result<(), Failure> {
        let Some(cli) = self.env.clis.get(&actor) else {
            return Ok(());
        };
        let (session, account) = (cli.session.clone(), cli.account);
        if (session.is_none() && !account) || self.cli_disturbed(actor) {
            return Ok(());
        }
        let mattrax = self.config().provider == Provider::Mattrax;
        let session_ok = self.cli_session_usable(actor);
        let sees = session_ok || (mattrax && account);
        let context = self.cli_context(actor, replica);
        let listed =
            mttx_client::tenants::list_all(&context, PUBLIC_URL, mttx_api::ListState::Active)
                .await
                .map(|listed| listed.list);
        self.cli_errors()?;
        let listed: BTreeSet<String> = listed
            .map_err(|error| Failure::new("cli", format!("listing tenants: {error}")))?
            .items
            .into_iter()
            .map(|entry| entry.tenant.id.as_str().to_owned())
            .collect();
        let expected: BTreeSet<String> = if sees {
            self.visible(actor)
                .iter()
                .map(ToString::to_string)
                .collect()
        } else {
            BTreeSet::new()
        };
        if listed != expected {
            return Err(Failure::new(
                "tenant-list",
                format!(
                    "the CLI lists {listed:?} to {actor:?}, the active configurations grant {expected:?} (session usable: {session_ok}, account: {account})"
                ),
            ));
        }
        if mattrax && account {
            self.env.cover("cli-account-token");
        }
        self.env.cover("cli-list");
        Ok(())
    }

    /// A tenant command on the actor's CLI: it chooses its credential from the
    /// tenant's providers and uses it, renewing through the account when a
    /// sign-in through `mattrax` ended. The credential it picks is always one
    /// of the tenant's providers, and it asks for a sign-in only when nothing
    /// it holds would do.
    async fn cli_show_tenant(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(());
        };
        if !self.env.tenant(tenant).live() || self.cli_disturbed(actor) {
            return Ok(());
        }
        let id = self.env.tenant(tenant).id.clone();
        self.cli(actor);
        let context = self.cli_context(actor, replica);
        let offered = mttx_client::Client::new(PUBLIC_URL, context.clone())
            .auth_providers(mttx_api::SignInProvidersQuery {
                tenant: Some(id.clone()),
            })
            .await
            .map_err(|error| Failure::new("cli", format!("reading sign-in options: {error}")))?;
        let identities: BTreeSet<String> = offered
            .iter()
            .map(|provider| provider.identity.clone())
            .collect();
        let offers_mattrax = offered
            .iter()
            .any(|provider| provider.id == mttx_config_schema::MATTRAX_PROVIDER);
        let stored: BTreeSet<String> = stored_sessions(&context)?.into_keys().collect();
        let account = self.cli_account(actor);
        let session_ok = self.cli_session_usable(actor);
        let chosen = mttx_client::select::tenant_client(&context, PUBLIC_URL, &id).await;
        self.cli_errors()?;
        let client = match chosen {
            Ok(client) => client,
            Err(mttx_client::Error::TenantSignInNeeded { mattrax, .. }) => {
                if stored.iter().any(|identity| identities.contains(identity))
                    || (account && offers_mattrax)
                    || mattrax != offers_mattrax
                {
                    return Err(Failure::new(
                        "cli-credential-offered",
                        format!(
                            "the CLI asked for a sign-in to {id} though it holds {stored:?} (account: {account}) and the tenant offers {identities:?}"
                        ),
                    ));
                }
                self.env.cover("cli-sign-in-needed");
                return Ok(());
            }
            Err(error) => {
                return Err(Failure::new(
                    "cli",
                    format!("choosing a credential for {id}: {error}"),
                ));
            }
        };
        let identity = client
            .stored()
            .map(|(identity, _)| identity.to_string())
            .unwrap_or_default();
        if !identities.contains(&identity) {
            return Err(Failure::new(
                "cli-credential-offered",
                format!(
                    "the CLI chose a session through {identity:?} for {id}, which offers {identities:?}"
                ),
            ));
        }
        let through_account = !stored.contains(&identity);
        if through_account {
            self.env.cover("cli-account-token");
        }
        let mut renewed = false;
        let mut answered_expired = false;
        let shown = match client
            .get_tenant(mttx_api::TenantPath { tenant: id.clone() })
            .await
        {
            Err(error) if matches!(error, mttx_client::Error::SessionExpired { .. }) => {
                answered_expired = true;
                match mttx_client::select::renew(&context, &client)
                    .await
                    .map_err(|error| Failure::new("cli", format!("renewing: {error}")))?
                {
                    Some(again) => {
                        renewed = true;
                        again
                            .get_tenant(mttx_api::TenantPath { tenant: id.clone() })
                            .await
                    }
                    None => Err(error),
                }
            }
            other => other,
        };
        self.cli_errors()?;
        let mattrax = self.config().provider == Provider::Mattrax;
        let mattrax_identity = offered
            .iter()
            .find(|provider| provider.id == mttx_config_schema::MATTRAX_PROVIDER)
            .map(|provider| provider.identity.as_str());
        let renewable = mattrax
            && account
            && mattrax_identity == Some(identity.as_str())
            && !self.services.is_down();
        if answered_expired && renewable && !renewed {
            return Err(Failure::new(
                "cli-renew",
                format!(
                    "the server answered session-expired to {id} and the CLI holds a Mattrax account, but it didn't renew"
                ),
            ));
        }
        if renewed {
            if !(mattrax && account) {
                return Err(Failure::new(
                    "cli-renew",
                    format!("the CLI renewed through a Mattrax account it doesn't hold for {id}"),
                ));
            }
            self.env.cover("cli-account-renewed");
        }
        let people = identity == self.people_identity();
        let reliable = through_account || (people && (session_ok || (mattrax && account)));
        let readable = self.visible(actor).contains(&id)
            && self.role_of(actor, tenant) == Some(Role::Administrator);
        if reliable && shown.is_ok() != readable {
            return Err(Failure::new(
                "cli-tenant",
                format!(
                    "{actor:?}'s CLI read {id} through {identity}: {:?}; the active configuration lets it read: {readable}",
                    shown.err().map(|error| error.to_string())
                ),
            ));
        }
        self.env.cover("cli-tenant-credential");
        Ok(())
    }

    /// `mttx auth logout`: every server session ends on every replica at once.
    /// With `account`, the Mattrax account signs out of Cloud Services instead.
    async fn cli_sign_out(
        &mut self,
        actor: Actor,
        replica: usize,
        account: bool,
    ) -> Result<(), Failure> {
        if account {
            if !self.cli_account(actor) {
                return Ok(());
            }
            let context = self.cli_context(actor, replica);
            let down = self.services.is_down();
            let signed_out = mttx_client::sign_out_account(&context)
                .await
                .map_err(|error| Failure::new("cli", error.to_string()))?;
            let token = signed_out
                .account
                .as_ref()
                .map(|account| account.token.clone())
                .unwrap_or_default();
            if signed_out.logout_error.is_some() != down
                || mttx_client::Credentials::load(&context)
                    .map_err(|error| Failure::new("cli", error))?
                    .account
                    .is_some()
                || (!down && self.services.fake.account_user(&token).is_some())
            {
                return Err(Failure::new(
                    "account-sign-out",
                    format!(
                        "signing the Mattrax account out (Cloud Services down: {down}) ended with {:?}",
                        signed_out.logout_error.map(|error| error.to_string())
                    ),
                ));
            }
            self.cli(actor).account = false;
            self.env.cover("cli-account-sign-out");
            return Ok(());
        }
        if !self.cli_session_usable(actor) {
            return Ok(());
        }
        let context = self.cli_context(actor, replica);
        let stored: Vec<_> = mttx_client::Credentials::load(&context)
            .map_err(|error| Failure::new("cli", error))?
            .sessions(PUBLIC_URL)
            .map(|(identity, credential)| (identity.clone(), credential.clone()))
            .collect();
        let signed_out = mttx_client::sign_out(&context, PUBLIC_URL, None)
            .await
            .map_err(|error| Failure::new("cli", error.to_string()))?;
        self.cli_errors()?;
        let people = self.people_identity();
        if let Some(error) = signed_out
            .sessions
            .into_iter()
            .filter(|session| session.identity.to_string() == people)
            .find_map(|session| session.logout_error)
        {
            return Err(Failure::new(
                "sign-out",
                format!("the CLI couldn't sign out: {error}"),
            ));
        }
        self.cli(actor).session = None;
        for (identity, credential) in stored {
            for other in 0..self.env.replica_count() {
                let client = mttx_client::Client::with_credential(
                    PUBLIC_URL,
                    self.cli_context(actor, other),
                    Some((identity.clone(), credential.clone())),
                );
                match client.session().await {
                    Err(mttx_client::CallError::Api(failure))
                        if failure.status == StatusCode::UNAUTHORIZED => {}
                    Err(error) => {
                        return Err(Failure::new(
                            "sign-out-immediate",
                            format!(
                                "a signed-out CLI session failed on replica {other} with {}",
                                mttx_client::Error::from(error)
                            ),
                        ));
                    }
                    Ok(_) => {
                        return Err(Failure::new(
                            "sign-out-immediate",
                            format!(
                                "a signed-out CLI session of {actor:?} still works on replica {other}"
                            ),
                        ));
                    }
                }
            }
        }
        self.cli_errors()?;
        self.env.cover("cli-sign-out");
        Ok(())
    }
    /// Applies one action, then drains the server's background work. A step
    /// whose names point at nothing does nothing, which keeps shrunk traces valid.
    pub async fn act(&mut self, action: &Action) -> Result<(), Failure> {
        let doer = self.doer_of(action);
        let marks = self.audit_marks();
        self.act_step(action).await?;
        self.expect_marked(&marks, &doer, &doer);
        self.judge_step().await?;
        Ok(())
    }

    async fn act_step(&mut self, action: &Action) -> Result<(), Failure> {
        match action {
            Action::SignIn { actor } => self.sign_in(*actor).await?,
            Action::CliSignIn {
                actor,
                replica,
                wrong_code,
                account,
            } => {
                self.cli_sign_in(*actor, *replica, *wrong_code, *account)
                    .await?
            }
            Action::CliListTenants { actor, replica } => {
                self.cli_list_tenants(*actor, *replica).await?
            }
            Action::CliShowTenant {
                actor,
                replica,
                tenant,
            } => self.cli_show_tenant(*actor, *replica, *tenant).await?,
            Action::CliSignOut {
                actor,
                replica,
                account,
            } => self.cli_sign_out(*actor, *replica, *account).await?,
            Action::IdpRemove { actor } => {
                self.env.idp().remove(actor.email().as_str());
            }
            Action::IdpRestore { actor } => {
                self.env.idp().restore(actor.email().as_str());
            }
            Action::IdpOutage { down } => {
                self.env.idp().set_down(*down);
            }
            Action::SignOut {
                actor,
                replica,
                index,
            } => self.sign_out(*actor, *replica, *index).await?,
            Action::CreateTenant {
                actor,
                replica,
                tenant,
                creator,
            } => {
                self.create_tenant(*actor, *replica, *tenant, *creator)
                    .await?
            }
            Action::Deploy { .. } => self.solo(action).await?,
            Action::DeleteTenant { .. } => self.solo(action).await?,
            Action::RestoreTenant { .. } => self.solo(action).await?,
            Action::EnrollByDomain {
                actor,
                replica,
                tenant,
            } => self.enroll_by_domain(*actor, *replica, *tenant).await?,
            Action::QueueDeviceAction { .. } => self.solo(action).await?,
            Action::CancelDeviceAction { .. } => self.solo(action).await?,
            Action::RunJob { replica, job } => self.run_job(*replica, *job).await?,
            Action::RestartWithEnv { replica, services } => {
                self.restart_with_env(*replica, *services).await?
            }
            Action::Csrf {
                actor,
                replica,
                tenant,
                target,
            } => self.csrf(*actor, *replica, *tenant, *target).await?,
            Action::Services(action) => self.act_services(action).await?,
            Action::Apple(action) => self.act_apple(action).await?,
            Action::Ci(action) => self.act_ci(action).await?,
            Action::Saml(action) => self.act_saml(action).await?,
            Action::Draft(action) => self.act_draft(action).await?,
            Action::CheckIn {
                replica,
                tenant,
                device,
                replay,
            } => self.check_in(*replica, *tenant, *device, *replay).await?,
            Action::EnrollAndroid {
                actor,
                replica,
                tenant,
                shared,
                twist,
            } => {
                self.enroll_android(*actor, *replica, *tenant, *shared, *twist, false)
                    .await?
            }
            Action::Approve { .. } => self.solo(action).await?,
            Action::ConcurrentApprove {
                tenant,
                first,
                second,
                replicas,
            } => {
                self.concurrent_approve(*tenant, *first, *second, *replicas)
                    .await?
            }
            Action::CrossSiteWrite {
                actor,
                replica,
                tenant,
                index,
            } => {
                self.cross_site_write(*actor, *replica, *tenant, *index)
                    .await?
            }
            Action::RefreshRace {
                actor,
                index,
                replicas,
                wait,
            } => {
                if *wait > 0 {
                    tokio::time::advance(Duration::from_secs((*wait).min(MAX_ADVANCE))).await;
                    self.load_refresh_claims().await?;
                }
                self.refresh_race(*actor, *index, *replicas).await?
            }
            Action::Restart { replica } => {
                self.restart_replica(*replica).await?;
                self.env.cover("restart");
            }
            Action::OpenTail => {
                self.open_tails()?;
                self.env.cover("tail-open");
            }
            Action::CloseTail => {
                self.close_tails();
                self.env.cover("tail-closed");
            }
            Action::AgeDays { days } => {
                tokio::time::advance(Duration::from_secs((*days).clamp(1, MAX_AGE_DAYS) * 86_400))
                    .await;
                self.load_refresh_claims().await?;
                self.env.cover("aged-out");
            }
            Action::Advance { seconds } => {
                tokio::time::advance(Duration::from_secs((*seconds).clamp(1, MAX_ADVANCE))).await;
                self.load_refresh_claims().await?;
            }
        };
        self.env.background().settle().await;
        self.env.steps += 1;
        Ok(())
    }

    /// Rebuilds a replica with empty caches, on the same depot.
    pub(crate) async fn restart_replica(&mut self, replica: usize) -> Result<(), Failure> {
        let index = self.replica(replica);
        let services = self.env.replica(index).services;
        let (state, authority) = self.env.state_for(index, services).await?;
        self.env
            .replace_replica(index, Replica::new(state, authority, services));
        self.env
            .routers
            .set(index, Arc::clone(&self.env.replica(index).router));
        Ok(())
    }

    /// Two requests with one session reach two replicas at once. When the
    /// session's claims need a refresh, both race to refresh them with the
    /// IdP; each answer must still be what the IdP and the clock say.
    async fn refresh_race(
        &mut self,
        actor: Actor,
        index: usize,
        replicas: (usize, usize),
    ) -> Result<(), Failure> {
        let candidates: Vec<usize> = self
            .env
            .actors
            .get(&actor)
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(_, session)| self.age(session.view()) <= MAX_SESSION_AGE)
            .map(|(position, _)| position)
            .collect();
        if candidates.is_empty() {
            return Ok(());
        }
        let position = candidates[index % candidates.len()];
        let Some(session) = self
            .env
            .actors
            .get(&actor)
            .and_then(|sessions| sessions.get(position))
            .cloned()
        else {
            return Ok(());
        };
        let view = session.view();
        let age = self.age(view);
        let refresh = self.needs_refresh(view);
        let held = self.refreshing(view);
        let active = self.env.idp().is_active(actor.email().as_str());
        let expected_on = |replica: usize| match (refresh, held, self.idp_down_for(replica), active)
        {
            (false, ..) => 200,
            (true, true, ..) => 503,
            (true, false, true, _) => 503,
            (true, false, false, true) => 200,
            (true, false, false, false) => 401,
        };
        let (a, b) = (self.replica(replicas.0), self.replica(replicas.1));
        let expected = [expected_on(a), expected_on(b)];
        let down = self.idp_down_for(a) || self.idp_down_for(b);
        let replies = self
            .env
            .sched
            .run(vec![
                (
                    format!("list tenants on replica-{a}"),
                    Box::pin(self.call(
                        a,
                        Method::GET,
                        "/api/v1/tenants",
                        Auth::Bearer(&session.credential),
                        None,
                    )) as crate::faults::Task<'_, Result<Reply, Failure>>,
                ),
                (
                    format!("list tenants on replica-{b}"),
                    Box::pin(self.call(
                        b,
                        Method::GET,
                        "/api/v1/tenants",
                        Auth::Bearer(&session.credential),
                        None,
                    )),
                ),
            ])
            .await?;
        let mut answered = false;
        for (reply, expected) in replies.into_iter().zip(expected) {
            let reply = reply?;
            let lost = refresh && refreshing(&reply);
            if lost {
                self.env.cover("session-refreshing");
            }
            let wanted =
                reply.status == expected && (expected != 503 || held == refreshing(&reply));
            answered |= wanted;
            if !wanted && !lost {
                return Err(Failure::new(
                    "sessions-follow-idp",
                    format!(
                        "racing requests of {actor:?} with claims {age}s old (IdP down: {down}, claim held: {held}) got {} {}, the IdP says {expected}",
                        reply.status, reply.body
                    ),
                ));
            }
        }
        if !answered {
            return Err(Failure::new(
                "sessions-follow-idp",
                format!(
                    "neither racing request of {actor:?} refreshed claims {age}s old; both were told another was refreshing"
                ),
            ));
        }
        if refresh && !down {
            self.env.cover("refresh-race");
        }
        if expected.contains(&401)
            && !held
            && let Some(sessions) = self.env.actors.get_mut(&actor)
        {
            let ended = sessions.remove(position);
            self.env.ended.push((actor, ended.credential));
        }
        Ok(())
    }

    async fn sign_out(
        &mut self,
        actor: Actor,
        replica: usize,
        index: usize,
    ) -> Result<(), Failure> {
        let usable: Vec<usize> = self
            .env
            .actors
            .get(&actor)
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(_, session)| self.usable(actor, session.view()))
            .map(|(position, _)| position)
            .collect();
        if usable.len() < 2 {
            return Ok(());
        }
        let position = usable[index % usable.len()];
        let credential = self
            .env
            .actors
            .get_mut(&actor)
            .map(|sessions| sessions.remove(position).credential)
            .ok_or_else(|| Failure::new("setup", "actor has no sessions"))?;
        let reply = self
            .call(
                replica,
                Method::DELETE,
                "/api/v1/auth/session",
                Auth::Bearer(&credential),
                None,
            )
            .await?;
        expect(&reply, "sign-out", |status| (200..300).contains(&status))?;
        self.env.signed_out.push((actor, credential));
        self.env.cover("sign-out");
        Ok(())
    }

    /// The `POST /tenants` body an actor sends with a grant from `creator`,
    /// and who the server must record as the creator when it trusts the
    /// grant. `None` when Cloud Services grants nothing: it's down, or its
    /// rule doesn't let the actor create tenants on this server.
    pub(crate) fn creation(
        &mut self,
        actor: Actor,
        replica: usize,
        creator: Creator,
        id: &TenantId,
    ) -> Result<Option<(Value, Option<CreatedBy>)>, Failure> {
        let mut body = match creator {
            Creator::Secret => {
                json!({ "tenant_id": id, "name": TENANT_NAME, "setup_secret": OPERATOR_SECRET })
            }
            Creator::WrongSecret => {
                json!({ "tenant_id": id, "name": TENANT_NAME, "setup_secret": WRONG_SECRET })
            }
            Creator::Services => match self.services_grant(actor, replica, id.as_str())? {
                Some((grant, true)) => {
                    json!({ "tenant_id": id, "name": TENANT_NAME, "grant": grant })
                }
                Some((grant, false)) => {
                    let body = json!({ "tenant_id": id, "name": TENANT_NAME, "grant": grant });
                    return Ok(Some((body, None)));
                }
                None => return Ok(None),
            },
        };
        let trusted = self.trusted_creator(actor, replica, creator);
        if creator != Creator::Services || self.config().provider == Provider::Tenant {
            let access = BTreeMap::from([(actor, Role::Administrator)]);
            body["config"] = self.config_with(id, &access, None, false, &Extras::default());
        }
        Ok(Some((body, trusted)))
    }

    /// Who the server records as the creator of a grant from `creator` sent to
    /// `replica` on `actor`'s behalf, or `None` when it mustn't trust it.
    pub(crate) fn trusted_creator(
        &self,
        actor: Actor,
        replica: usize,
        creator: Creator,
    ) -> Option<CreatedBy> {
        let services = self.config().services;
        match creator {
            Creator::Secret => {
                crate::creators::trusts_secret(services).then_some(CreatedBy::Secret)
            }
            Creator::Services => self
                .services_allows(actor, replica)
                .then_some(CreatedBy::Account(actor)),
            Creator::WrongSecret => None,
        }
    }

    /// The status and code the server refuses a creation with, when it must
    /// refuse the grant: `tenant-creation-off` on a replica with Cloud Services off
    /// under Mattrax Cloud, `creator-not-allowed` for a services grant its rule
    /// refuses, and `invalid-grant` otherwise.
    pub(crate) fn refusal_of(&self, creator: Creator, replica: usize) -> (u16, &'static str) {
        if self.config().services == ServicesMode::Cloud && !self.services_on(replica) {
            (403, "tenant-creation-off")
        } else if creator == Creator::Services && self.services_on(replica) {
            (403, "creator-not-allowed")
        } else {
            (401, "invalid-grant")
        }
    }

    /// The ID a creation of tenant index `tenant` names: the tenant's own, or
    /// a new one past the last.
    pub(crate) fn creation_id(&self, tenant: usize) -> TenantId {
        match self.tenant(tenant) {
            Some(index) => self.env.tenant(index).id.clone(),
            None => self.env.replica(0).state.new_id::<TenantId>(),
        }
    }

    async fn create_tenant(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        creator: Creator,
    ) -> Result<(), Failure> {
        let existing = self.tenant(tenant);
        let id = self.creation_id(tenant);
        let Some((body, created_by)) = self.creation(actor, replica, creator, &id)? else {
            return Ok(());
        };
        let reply = self
            .browser(replica, Method::POST, "/api/v1/tenants", &[], Some(body))
            .await?;
        self.judge_creation(existing, &id, (actor, creator, replica), created_by, &reply)
            .await?;
        Ok(())
    }

    /// Judges a creation's reply: a grant the server doesn't trust creates
    /// nothing; a trusted one creates the tenant, returns it again to the
    /// same creator, and refuses another creator the ID.
    pub(crate) async fn judge_creation(
        &mut self,
        existing: Option<usize>,
        id: &TenantId,
        (actor, creator, replica): (Actor, Creator, usize),
        created_by: Option<CreatedBy>,
        reply: &Reply,
    ) -> Result<(), Failure> {
        if creator == Creator::Services
            && self.services_on(replica)
            && reply.status == 503
            && self.services.unverifiable()
        {
            if existing.is_none() && self.tenant_exists(id).await? {
                return Err(Failure::new(
                    "tenant-creators",
                    format!("tenant {id} exists though its creation answered 503"),
                ));
            }
            self.env.cover("services-outage");
            return Ok(());
        }
        let Some(created_by) = created_by else {
            let (status, code) = self.refusal_of(creator, replica);
            expect_code(reply, status, code, "tenant-creators")?;
            if existing.is_none() && self.tenant_exists(id).await? {
                return Err(Failure::new(
                    "tenant-creators",
                    format!("an untrusted grant created tenant {id}"),
                ));
            }
            self.env.cover("grant-refused");
            if code == "creator-not-allowed" {
                self.env.cover("grant-not-allowed");
            }
            return Ok(());
        };
        match existing {
            None => {
                expect(reply, "tenant-create", |status| status == 201)?;
                self.env.push_tenant(TenantModel::genesis(
                    id.to_owned(),
                    genesis_of(reply)?,
                    actor,
                    created_by,
                ));
                self.env.cover(match created_by {
                    CreatedBy::Secret => "created-with-secret",
                    CreatedBy::Account(_) => "created-with-services",
                });
                self.expect_created(id, created_by);
            }
            Some(index) if self.env.tenant(index).purged => {
                expect(reply, "tenant-create", |status| status == 201)?;
                if let Some(key) = self.services.server_key() {
                    self.services.fake.cloud().forget_purge(&key, id.as_str());
                }
                *self.env.tenant_mut(index) =
                    TenantModel::genesis(id.to_owned(), genesis_of(reply)?, actor, created_by);
                self.audit.forget(id);
                self.expect_created(id, created_by);
                self.env.cover("purged-id-reused");
            }
            Some(index) if self.env.tenant(index).created_by == created_by => {
                expect(reply, "tenant-create", |status| {
                    (200..300).contains(&status)
                })?;
                self.env.cover("tenant-retry");
            }
            Some(_) => {
                expect_code(reply, 409, "tenant-id-taken", "tenant-id-taken")?;
                self.env.cover("tenant-id-taken");
            }
        }
        Ok(())
    }

    /// Judges a deployment's reply: an administrator's is stored under the
    /// version the server names, anyone else's is denied.
    pub(crate) fn judge_deploy(
        &mut self,
        request: &Prepared,
        reply: &Reply,
    ) -> Result<(), Failure> {
        let tenant = request.tenant_index();
        if self.role_of(request.actor, tenant) != Some(Role::Administrator) {
            expect_denied(reply, "effective-access")?;
            self.env.cover("denied-write");
            return Ok(());
        }
        expect(reply, "deploy", |status| (200..300).contains(&status))?;
        let Some(Intent::Deployment { deployment, .. }) = &request.intent else {
            return Err(Failure::new(
                "setup",
                "a deployment request carries its deployment",
            ));
        };
        self.env
            .tenant_mut(tenant)
            .record_deployment(id_of(reply)?, deployment);
        Ok(())
    }

    pub(crate) fn judge_approve(
        &mut self,
        request: &Prepared,
        reply: &Reply,
        version: u32,
        force: bool,
    ) -> Result<(), Failure> {
        let tenant = request.tenant_index();
        let actor = request.actor;
        let allowed = self.role_of(actor, tenant) == Some(Role::Administrator);
        if !allowed {
            expect_denied(reply, "effective-access")?;
            self.env.cover("denied-approve");
            return Ok(());
        }
        if self.env.tenant(tenant).deployment(version).is_none() {
            expect(reply, "approve", |status| status == 404)?;
            return Ok(());
        }
        let code = reply.code();
        let keeps_access = self
            .env
            .tenant(tenant)
            .deployment(version)
            .and_then(|deployment| deployment.access.get(&actor))
            == Some(&Role::Administrator);
        if !keeps_access {
            // The approver would lose `deployments:approve`, and `force` can't override that.
            if reply.status == 409 && code == Some("approver-locked-out") {
                self.env.cover("lockout-refused");
                return Ok(());
            }
            return Err(Failure::new(
                "approver-locked-out",
                format!(
                    "{actor:?} approved v{version} out of its own access and got {} {}",
                    reply.status, reply.body
                ),
            ));
        }
        let claims_domain = self
            .env
            .tenant(tenant)
            .deployment(version)
            .is_some_and(|deployment| deployment.extras.domain);
        let domain_held_elsewhere = self
            .env
            .tenants()
            .enumerate()
            .any(|(index, other)| index != tenant && other.domain && !other.purged);
        if (200..300).contains(&reply.status) {
            if claims_domain && domain_held_elsewhere {
                return Err(Failure::new(
                    "domains",
                    format!(
                        "v{version} of {} claimed a domain another tenant holds",
                        self.env.tenant(tenant).id
                    ),
                ));
            }
            self.env.tenant_mut(tenant).active = Some(version);
            self.env.tenant_mut(tenant).domain = claims_domain;
            self.env.cover("deployment-activated");
        } else if reply.status == 409 && code == Some("domain-taken") {
            if !(claims_domain && domain_held_elsewhere) {
                return Err(Failure::new(
                    "domains",
                    format!(
                        "approving v{version} was refused as domain-taken, but nobody else holds it"
                    ),
                ));
            }
            self.env.cover("domain-taken");
        } else if reply.status == 409
            && self.env.tenant(tenant).active == Some(version)
            && code == Some("already-active")
        {
            self.env.cover("already-active");
        } else if reply.status == 409 && !force && code == Some("unacknowledged-warnings") {
            self.env.cover("warnings-need-force");
        } else {
            return Err(Failure::new(
                "approve",
                format!(
                    "approve v{version} returned {} {}",
                    reply.status, reply.body
                ),
            ));
        }
        Ok(())
    }

    async fn concurrent_approve(
        &mut self,
        tenant: usize,
        first: u32,
        second: u32,
        replicas: (usize, usize),
    ) -> Result<(), Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(());
        };
        let model = &self.env.tenant(tenant);
        if !model.live()
            || first == second
            || model.deployment(first).is_none()
            || model.deployment(second).is_none()
        {
            return Ok(());
        }
        let creator = model.creator;
        let (a, b) = (self.replica(replicas.0), self.replica(replicas.1));
        let (Some(first_request), Some(second_request)) = (
            self.request_for(&Action::Approve {
                actor: creator,
                replica: a,
                tenant,
                version: first,
                force: true,
            })?,
            self.request_for(&Action::Approve {
                actor: creator,
                replica: b,
                tenant,
                version: second,
                force: true,
            })?,
        ) else {
            return Ok(());
        };
        let replies = self
            .env
            .sched
            .run(vec![
                (
                    format!("approve v{first} on replica {a}"),
                    Box::pin(self.send(&first_request)) as crate::faults::Task<'_, _>,
                ),
                (
                    format!("approve v{second} on replica {b}"),
                    Box::pin(self.send(&second_request)),
                ),
            ])
            .await?;
        let mut replies = replies.into_iter();
        let (Some(one), Some(two)) = (replies.next(), replies.next()) else {
            return Err(Failure::new("scheduler", "a racing handoff never finished"));
        };
        let (one, two) = (one?, two?);
        for (version, reply) in [(first, &one), (second, &two)] {
            if (200..300).contains(&reply.status) {
                self.expect_approval(tenant, version);
            }
        }
        let active_before = self.env.tenant(tenant).active;
        let held_elsewhere = self
            .env
            .tenants()
            .enumerate()
            .any(|(index, other)| index != tenant && other.domain && !other.purged);
        let mut possible = Vec::new();
        for (reply, version) in [(&one, first), (&two, second)] {
            let code = reply.code();
            let already = reply.status == 409
                && active_before == Some(version)
                && code == Some("already-active");
            let claims = self
                .env
                .tenant(tenant)
                .deployment(version)
                .is_some_and(|deployment| deployment.extras.domain);
            let taken = reply.status == 409 && code == Some("domain-taken");
            if taken && !(claims && held_elsewhere) {
                return Err(Failure::new(
                    "domains",
                    format!(
                        "racing handoff of v{version} was refused as domain-taken, but nobody else holds it"
                    ),
                ));
            }
            if (200..300).contains(&reply.status) || already {
                possible.push(Some(version));
            } else if taken {
                self.env.cover("domain-taken");
            } else if refreshing(reply) {
                self.env.cover("session-refreshing");
            } else {
                return Err(Failure::new(
                    "concurrent-approve",
                    format!(
                        "approve v{version} raced and returned {} {}",
                        reply.status, reply.body
                    ),
                ));
            }
        }
        if possible.is_empty() {
            possible.push(active_before);
        }
        self.env.cover("concurrent-approve");
        let observed = self.observed_active(a, tenant).await?;
        if !possible.contains(&observed) {
            return Err(Failure::new(
                "activation-atomic",
                format!(
                    "after racing approvals of v{first} and v{second}, the tenant is on {observed:?}"
                ),
            ));
        }
        let claims = observed
            .and_then(|version| self.env.tenant(tenant).deployment(version))
            .is_some_and(|deployment| deployment.extras.domain);
        if claims && held_elsewhere {
            return Err(Failure::new(
                "domains",
                format!(
                    "racing approvals left {} on v{observed:?}, which claims a domain another tenant holds",
                    self.env.tenant(tenant).id
                ),
            ));
        }
        self.env.tenant_mut(tenant).active = observed;
        self.env.tenant_mut(tenant).domain = claims;
        Ok(())
    }

    pub(crate) async fn observed_active(
        &self,
        replica: usize,
        tenant: usize,
    ) -> Result<Option<u32>, Failure> {
        let creator = self.env.tenant(tenant).creator;
        let Some(credential) = self.first_credential(creator) else {
            return Err(Failure::new("setup", "creator has no sessions"));
        };
        let id = &self.env.tenant(tenant).id;
        let reply = self
            .call(
                replica,
                Method::GET,
                &format!("/api/v1/tenants/{id}"),
                Auth::Bearer(credential),
                None,
            )
            .await?;
        expect(&reply, "activation-atomic", |status| status == 200)?;
        Ok(reply
            .body
            .pointer("/active_deployment")
            .and_then(Value::as_str)
            .and_then(|id| self.env.tenant(tenant).version_of(id)))
    }

    async fn cross_site_write(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        index: usize,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(());
        };
        let usable = self.credentials(actor);
        if usable.is_empty() {
            return Ok(());
        }
        let credential = usable[index % usable.len()].clone();
        let id = self.env.tenant(tenant).id.clone();
        let access = BTreeMap::from([(self.env.tenant(tenant).creator, Role::Administrator)]);
        let reply = self
            .call(
                replica,
                Method::POST,
                &format!("/api/v1/tenants/{id}/deployments"),
                Auth::Cookie(&credential, EVIL_ORIGIN),
                Some(json!({ "config": config_json(self.config().provider, id.as_str(), &access, None, false), "message": "cross-site" })),
            )
            .await?;
        if (200..300).contains(&reply.status) {
            return Err(Failure::new(
                "csrf",
                format!(
                    "a cross-site write from {EVIL_ORIGIN} returned {}",
                    reply.status
                ),
            ));
        }
        self.env.cover("cross-site-refused");
        Ok(())
    }
}

impl World {
    /// Sends an unauthenticated request to a replica's Android management routes.
    pub(crate) async fn mdm(
        &self,
        replica: usize,
        path: &str,
        body: &Value,
    ) -> Result<Reply, Failure> {
        self.mdm_bytes(replica, path, bytes::Bytes::from(body.to_string()), None)
            .await
    }

    /// Sends `body` to a replica's management routes. With `opener`, a sealed
    /// response is opened with the request's response key first.
    pub(crate) async fn mdm_bytes(
        &self,
        replica: usize,
        path: &str,
        body: bytes::Bytes,
        opener: Option<(&[u8; 32], &[u8; 32])>,
    ) -> Result<Reply, Failure> {
        self.mdm_send(replica, Method::POST, path, body, opener)
            .await
    }

    /// Sends a request to the management routes the server mounts outside the
    /// admin API, as the `mattrax` binary does.
    pub(crate) async fn mdm_send(
        &self,
        replica: usize,
        method: Method,
        path: &str,
        body: bytes::Bytes,
        opener: Option<(&[u8; 32], &[u8; 32])>,
    ) -> Result<Reply, Failure> {
        let replica = self.replica(replica);
        let label = format!("{method} {path} on replica {replica} (management)");
        let uri: http::Uri = format!("https://mdm.test{path}")
            .parse()
            .map_err(|error| Failure::new("setup", format!("{error}")))?;
        let mut headers = http::HeaderMap::new();
        headers.insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("application/json"),
        );
        let response = mttx_api_backend::http::management::handle_request(
            &self.env.replica(replica).state,
            &method,
            &uri,
            &headers,
            None,
            body,
            self.env.replica(replica).authority.clone(),
        )
        .await;
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let bytes = response
            .into_body()
            .collect()
            .await
            .map_err(|error| Failure::new("setup", format!("{label}: {error}")))?;
        let mut text = String::from_utf8_lossy(&bytes).into_owned();
        if let Some((key, context)) = opener
            && let Ok(sealed) = serde_json::from_slice::<EncryptedResponse>(&bytes)
        {
            let opened = envelope::open_response(key, context, &sealed)
                .map_err(|error| Failure::new("envelope", format!("{label}: {error:?}")))?;
            text = String::from_utf8_lossy(&opened).into_owned();
        }
        self.judge(&label, status, headers, &text)
    }

    pub(crate) async fn complete(
        &self,
        replica: usize,
        tenant: &TenantId,
        session: &str,
        key: &DeviceKey,
    ) -> Result<Reply, Failure> {
        let signing_input = envelope::enrollment_proof_signing_input(session, &key.public_key())
            .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
        let proof = envelope::assemble_enrollment_proof(
            &signing_input,
            &key.sign_der(signing_input.as_bytes()),
        )
        .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
        self.mdm(
            replica,
            &format!("{MDM_PREFIX}/enroll/sessions/{session}/complete"),
            &json!({ "tenant_id": tenant, "proof": proof }),
        )
        .await
    }

    /// An Android device enrolls by the tenant's token: it starts, `actor`
    /// confirms in a browser, and it completes. Each answer is judged against
    /// the active configuration: whether enrollment is on, whether the person confirming
    /// may enroll (and enroll shared devices), and `max_devices`.
    pub(crate) async fn enroll_android(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        shared: bool,
        twist: EnrollTwist,
        by_email: bool,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(());
        };
        let model = &self.env.tenant(tenant);
        if model.purged {
            return Ok(());
        }
        let id = model.id.clone();
        if self
            .env
            .depot()
            .tenant_record(&id)
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?
            .map(|record| record.tenant)
            .is_none()
        {
            return Ok(());
        }
        let active = model
            .active
            .and_then(|version| model.deployment(version))
            .cloned();
        let enrolled = model
            .devices
            .iter()
            .filter(|device| device.counted())
            .count();
        let live = model.live();
        let email = actor.email();
        let start = EnrollmentStart {
            key: DeviceKey::generate_from(&**self.env.entropy()),
            mode: ManagementMode::DeviceOwner,
            tenant: (!by_email).then_some(id.clone()),
            email: by_email.then_some(email),
            device: DeviceDescriptor {
                model: "Pixel".to_owned(),
                os: "Android 15 (SDK 35)".to_owned(),
            },
        };
        let request = serde_json::to_value(start.request())
            .map_err(|error| Failure::new("setup", error.to_string()))?;
        let started = self
            .mdm(replica, &format!("{MDM_PREFIX}/enroll/sessions"), &request)
            .await?;
        if !live {
            if started.status != 404 {
                return Err(Failure::new(
                    "enrollment",
                    format!(
                        "starting an enrollment in a deleted tenant returned {} {}",
                        started.status, started.body
                    ),
                ));
            }
            self.env.cover("enroll-deleted-refused");
            return Ok(());
        }
        if by_email
            && started.body.get("tenant_id").and_then(Value::as_str) != Some(id.as_str())
            && started.status == 200
        {
            return Err(Failure::new(
                "domains",
                format!(
                    "enrollment by {} reached {:?}, but {id} holds the domain",
                    actor.email(),
                    started.body.get("tenant_id")
                ),
            ));
        }
        if !active.as_ref().is_some_and(|deployment| deployment.android) {
            expect_code(&started, 409, "android-enrollment-disabled", "enrollment")?;
            self.env.cover("enrollment-disabled");
            return Ok(());
        }
        expect(&started, "enrollment", |status| status == 200)?;
        let (Some(session), Some(user_code)) = (
            started
                .body
                .get("session_id")
                .and_then(Value::as_str)
                .map(str::to_owned),
            started
                .body
                .get("user_code")
                .and_then(Value::as_str)
                .map(str::to_owned),
        ) else {
            return Err(Failure::new(
                "enrollment",
                format!("the enrollment start returned {}", started.body),
            ));
        };
        if twist == EnrollTwist::CompleteEarly {
            let early = self.complete(replica, &id, &session, &start.key).await?;
            expect_code(&early, 409, "handoff-pending", "single-use")?;
            self.env.cover("complete-before-handoff");
        }
        let role = active
            .as_ref()
            .and_then(|deployment| deployment.access.get(&actor))
            .copied();
        let allowed = match role {
            Some(Role::Administrator) => true,
            Some(Role::SelfEnrollment) => !shared,
            None => false,
        };
        let device_user = if shared { "shared" } else { "self" };
        let Some(decided) = self
            .browser_confirm(
                replica,
                actor,
                Some(id.as_str()),
                &session,
                &user_code,
                Some(device_user),
                false,
            )
            .await?
        else {
            self.env.cover("enroll-sign-in-refused");
            return Ok(());
        };
        if !allowed {
            if confirmed(&decided) {
                return Err(Failure::new(
                    "effective-access",
                    format!(
                        "{actor:?} ({role:?}) confirmed a {device_user} enrollment: {}",
                        decided.body
                    ),
                ));
            }
            let completed = self.complete(replica, &id, &session, &start.key).await?;
            if (200..300).contains(&completed.status) {
                return Err(Failure::new(
                    "single-use",
                    format!(
                        "a device completed an enrollment {actor:?} couldn't confirm: {}",
                        completed.body
                    ),
                ));
            }
            self.env.cover("enroll-not-granted");
            return Ok(());
        }
        if !confirmed(&decided) {
            return Err(Failure::new(
                "enrollment",
                format!(
                    "{actor:?} ({role:?}) couldn't confirm a {device_user} enrollment: {} {}",
                    decided.status, decided.body
                ),
            ));
        }
        let full = active
            .as_ref()
            .and_then(|deployment| deployment.max_devices)
            .is_some_and(|max| enrolled >= max as usize);
        let other = (replica + 1) % self.env.replica_count();
        let blocked = self.refused_by_allowance(tenant, replica).await?;
        let mixed = !full
            && matches!(
                twist,
                EnrollTwist::ConcurrentComplete | EnrollTwist::CompleteTwice
            )
            && blocked != self.refused_by_allowance(tenant, other).await?;
        let limited = !full && !mixed && blocked;
        let replies = match twist {
            EnrollTwist::ConcurrentComplete => {
                let replies = self
                    .env
                    .sched
                    .run(vec![
                        (
                            format!("complete on replica {replica}"),
                            Box::pin(self.complete(replica, &id, &session, &start.key))
                                as crate::faults::Task<'_, _>,
                        ),
                        (
                            format!("complete on replica {other}"),
                            Box::pin(self.complete(other, &id, &session, &start.key)),
                        ),
                    ])
                    .await?;
                self.env.cover("concurrent-completion");
                replies.into_iter().collect::<Result<Vec<_>, _>>()?
            }
            EnrollTwist::CompleteTwice => {
                let one = self.complete(replica, &id, &session, &start.key).await?;
                let two = self.complete(other, &id, &session, &start.key).await?;
                self.env.cover("completion-retried");
                vec![one, two]
            }
            EnrollTwist::AgentCrashAfterPersist => {
                let lost = self.complete(replica, &id, &session, &start.key).await?;
                self.env.cover("agent-crash-after-persist");
                let fresh = DeviceKey::generate_from(&**self.env.entropy());
                let again = self.complete(other, &id, &session, &fresh).await?;
                if (200..300).contains(&again.status) {
                    return Err(Failure::new(
                        "single-use",
                        format!(
                            "an handoff completed again with a new key after the agent abandoned it: {}",
                            again.body
                        ),
                    ));
                }
                vec![lost]
            }
            EnrollTwist::None | EnrollTwist::CompleteEarly => {
                vec![self.complete(replica, &id, &session, &start.key).await?]
            }
        };
        let abandoned = twist == EnrollTwist::AgentCrashAfterPersist;
        if full {
            for reply in &replies {
                expect_code(reply, 409, "device-limit-reached", "max-devices")?;
            }
            self.env.cover("max-devices-reached");
            return Ok(());
        }
        if limited {
            for reply in &replies {
                expect_code(reply, 409, "device-limit-reached", "free-devices")?;
            }
            self.env.cover("enrollment-limit-reached");
            return Ok(());
        }
        let replies: Vec<_> = if mixed {
            for reply in &replies {
                let refused = reply.status == 409 && reply.code() == Some("device-limit-reached");
                if reply.status != 200 && !refused {
                    return Err(Failure::new(
                        "free-devices",
                        format!(
                            "completing on replicas that disagree about the allowance returned {} {}",
                            reply.status, reply.body
                        ),
                    ));
                }
            }
            self.env.cover("allowance-differs-by-replica");
            replies
                .into_iter()
                .filter(|reply| reply.status == 200)
                .collect()
        } else {
            replies
        };
        if replies.is_empty() {
            return Ok(());
        }
        let mut ids = BTreeSet::new();
        for reply in &replies {
            expect(reply, "enrollment", |status| status == 200)?;
            let device = reply
                .body
                .get("device_id")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    Failure::new("enrollment", format!("completion returned {}", reply.body))
                })?;
            ids.insert(device.to_owned());
        }
        if ids.len() != 1 {
            return Err(Failure::new(
                "single-use",
                format!("one handoff yielded devices {ids:?}"),
            ));
        }
        let device = ids.into_iter().next().unwrap_or_default();
        let enrolled: EnrollmentCompleteResponse = serde_json::from_value(replies[0].body.clone())
            .map_err(|error| {
                Failure::new(
                    "enrollment",
                    format!("completion returned {}: {error}", replies[0].body),
                )
            })?;
        self.env.tenant_mut(tenant).devices.push(DeviceModel {
            server: Some(ServerDevice {
                id: device,
                state: DeviceState::Enrolled,
                user: (!shared).then_some(actor),
                checked_in: false,
            }),
            platform: Platform::Android(AndroidDevice {
                key: start.key,
                enrolled,
                sequence: 0,
                acks: Vec::new(),
                executed: BTreeMap::new(),
                abandoned,
            }),
            actions: Vec::new(),
        });
        self.env.cover(if shared {
            "enrolled-shared"
        } else {
            "enrolled-self"
        });
        Ok(())
    }

    /// Whether the tenant's Cloud Services allowance refuses a new device on `replica`.
    /// A stored allowance that is valid and admits one more device decides alone.
    /// Otherwise, and for a tenant without one once the replica heard it is hosted,
    /// Cloud Services is asked over the replica's connection. When it can't be, a valid
    /// allowance still decides, an expired one allows its free devices, and none at all
    /// allows no new device.
    pub(crate) async fn refused_by_allowance(
        &mut self,
        tenant: usize,
        replica: usize,
    ) -> Result<bool, Failure> {
        let id = self.env.tenant(tenant).id.clone();
        let stored = mttx_api_backend::jobs::services::allowance(&self.env.replica(0).state, &id)
            .await
            .map_err(|error| Failure::new("setup", error))?;
        let state = &self.env.replica(self.replica(replica)).state;
        let status = state.cloud.services.status();
        let reachable = state.services_enabled() && status.connected;
        let now = self.env.clock().now().unix_timestamp();
        let counted = self.counted(tenant);
        let limit = match stored {
            Some(Allowance::Hosted(hosted)) if hosted.valid_at(now) && hosted.admits(counted) => {
                hosted.allowed_devices
            }
            Some(Allowance::Unlimited) | None if !status.hosted => None,
            _ => match self.services.server_key().filter(|_| reachable) {
                Some(key) => {
                    self.env.cover("allowance-refreshed-live");
                    match self.services.fake.cloud().allowance(&key, id.as_str(), now) {
                        Allowance::Unlimited => None,
                        Allowance::Hosted(fresh) => fresh.allowed_devices,
                    }
                }
                None => match stored {
                    Some(Allowance::Hosted(hosted)) if hosted.valid_at(now) => {
                        hosted.allowed_devices
                    }
                    Some(Allowance::Hosted(hosted)) => {
                        self.env.cover("allowance-expired-offline");
                        Some(hosted.free_devices)
                    }
                    Some(Allowance::Unlimited) | None => Some(0),
                },
            },
        };
        Ok(limit.is_some_and(|limit| counted >= limit))
    }

    /// An enrolled Android device syncs with an authenticated envelope. With
    /// `replay`, the same envelope is sent again to another replica, which
    /// must refuse it.
    pub(crate) async fn check_in(
        &mut self,
        replica: usize,
        tenant: usize,
        device: usize,
        replay: bool,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(());
        };
        let Some(index) = self
            .env
            .tenant(tenant)
            .device_index(DevicePlatform::Android, device)
        else {
            return Ok(());
        };
        let model = self.env.tenant(tenant).devices[index].clone();
        if model.unenrolled() || model.android().abandoned {
            return Ok(());
        }
        let android = model.android();
        let live = self.env.tenant(tenant).live();
        let sequence = android.sequence + 1;
        let path = format!("{MDM_PREFIX}/sync");
        let request = SyncRequest {
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: DeviceFacts {
                os_version: Some("15".to_owned()),
                sdk_int: Some(35),
                management_mode: Some(ManagementMode::DeviceOwner),
                capabilities: Default::default(),
            },
            command_acks: android.acks.clone(),
        };
        let plaintext = serde_json::to_vec(&request)
            .map_err(|error| Failure::new("setup", error.to_string()))?;
        let mut rng = EntropyRng::new(&**self.env.entropy());
        let mut prepared = envelope::prepare_device_request(
            &mut rng,
            &android.enrolled.server_public_key_spki_b64,
            &android.enrolled.tenant_id,
            &android.enrolled.device_id,
            &android.enrolled.server_key_id,
            "POST",
            &path,
            self.env.clock().now(),
            sequence,
            &plaintext,
        )
        .map_err(|error| Failure::new("envelope", format!("{error:?}")))?;
        let signature = android.key.sign(&prepared.signature_message);
        envelope::finish_device_request(&mut prepared, &signature);
        let body = bytes::Bytes::from(
            serde_json::to_vec(&prepared.request)
                .map_err(|error| Failure::new("setup", error.to_string()))?,
        );
        let opener = Some((&prepared.response_key, &prepared.context_hash));
        let reply = self.mdm_bytes(replica, &path, body.clone(), opener).await?;
        if !live {
            if reply.status == 200 {
                return Err(Failure::new(
                    "deleted-is-gone",
                    format!(
                        "a device of deleted tenant {} synced",
                        self.env.tenant(tenant).id
                    ),
                ));
            }
            self.env.tenant_mut(tenant).devices[index]
                .android_mut()
                .sequence = sequence;
            self.env.cover("deleted-device-refused");
            return Ok(());
        }
        if reply.status != 200 {
            return Err(Failure::new(
                "check-in",
                format!(
                    "an enrolled device's sync returned {} {}",
                    reply.status, reply.body
                ),
            ));
        }
        if replay {
            let again = self.mdm_bytes(replica + 1, &path, body, opener).await?;
            if (200..300).contains(&again.status) {
                return Err(Failure::new(
                    "no-replay",
                    format!("a replayed sync envelope was accepted: {}", again.body),
                ));
            }
            self.env.cover("replay-refused");
        }
        let response: android_dm_protocol::SyncResponse =
            serde_json::from_value(reply.body.clone()).map_err(|error| {
                Failure::new(
                    "check-in",
                    format!("the sync response doesn't decode: {error}: {}", reply.body),
                )
            })?;
        for command in &response.commands {
            self.judge_command(tenant, index, command.id().as_str())?;
        }
        let stored = &mut self.env.tenant_mut(tenant).devices[index];
        stored.android_mut().sequence = sequence;
        stored
            .server_mut()
            .expect("an enrolled device has a server row")
            .checked_in = true;
        let acks = std::mem::take(&mut stored.android_mut().acks);
        for ack in acks {
            if let Some(action) = stored
                .actions
                .iter_mut()
                .find(|action| action.id == ack.id.as_str())
            {
                action.state = CommandState::Completed;
            }
        }
        let mut unenroll = false;
        let mut redelivered = false;
        for command in &response.commands {
            let id = command.id().as_str().to_owned();
            let android = stored.android_mut();
            let count = android.executed.entry(id.clone()).or_insert(0);
            if *count == 0 {
                *count = 1;
                let ack = if matches!(command, android_dm_protocol::Command::Unenroll { .. }) {
                    android_dm_protocol::CommandAck {
                        id: command.id().clone(),
                        outcome: android_dm_protocol::CommandOutcome::Received,
                        detail: None,
                    }
                } else {
                    crate::lifecycle::completed(command.id())
                };
                android.acks.push(ack);
            } else {
                redelivered = true;
            }
            if let Some(action) = stored.actions.iter_mut().find(|action| action.id == id)
                && action.state == CommandState::Queued
            {
                action.state = CommandState::Delivered;
                if action.kind == DeviceActionKind::Unenroll
                    && let Some(server) = stored.server_mut()
                    && server.state == DeviceState::Enrolled
                {
                    server.state = DeviceState::Unenrolling;
                }
            }
            if matches!(command, android_dm_protocol::Command::Unenroll { .. }) {
                unenroll = true;
            }
        }
        if redelivered {
            self.env.cover("command-redelivered");
        }
        self.env.cover("check-in");
        if !response.commands.is_empty() {
            self.env.cover("command-delivered");
        }
        if unenroll {
            self.device_leaves(replica, tenant, index).await?;
        }
        Ok(())
    }
}

/// The access a deployment grants: the creator stays an administrator.
pub(crate) fn deploy_access(creator: Actor, grants: &[Grant]) -> BTreeMap<Actor, Role> {
    let mut access = BTreeMap::from([(creator, Role::Administrator)]);
    for grant in grants {
        if grant.actor != creator {
            access.insert(grant.actor, grant.role);
        }
    }
    access
}

impl World {
    /// A configuration whose access grants `access` through the people's
    /// provider, with each module's part from `extras`.
    pub(crate) fn config_with(
        &self,
        tenant: &TenantId,
        access: &BTreeMap<Actor, Role>,
        max_devices: Option<u32>,
        android: bool,
        extras: &Extras,
    ) -> Value {
        let mut config = config_json(
            self.config().provider,
            tenant.as_str(),
            access,
            max_devices,
            android,
        );
        if extras.domain {
            config["tenant"]["domain"] = json!("example.test");
        }
        crate::apple::extend_config(extras.apple, &mut config);
        crate::ci::extend_config(&extras.ci, &mut config);
        crate::saml::extend_config(&self.saml, extras.saml.as_ref(), &mut config);
        config
    }
}
