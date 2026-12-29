//! The Mattrax world: server replicas on one depot, the people who use them, a
//! model of what each action should have done, and the checks run after every
//! step. Everything runs on the calling task, so a trial is a pure function of
//! its seed and its actions.

use crate::apple::AppleWorld;
use crate::audit::AuditLedger;
use crate::ci::CiWorld;
use crate::env::Env;
use crate::lifecycle::{browser_confirm, check_in, enroll_android};
use crate::model::{Tick, crashable, destination, tick};
use crate::saml::SamlWorld;
use crate::seams::Prng;
use crate::services::ServicesWorld;
use crate::tenant::TenantModel;

use crate::config::{
    PUBLIC_HOST, PUBLIC_URL, Provider, SERVICES_HOST, SERVICES_URL, ServicesMode, WorldConfig,
    config_json, sso_provider,
};
use crate::failure::{Auth, Failure, Reply, confirmed, expect, expect_code, refreshing};

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

use http::{Method, StatusCode};
use mttx_api_backend::Authority;
use mttx_api_backend::crypto::SecretCrypto;
use mttx_api_backend::settings::Settings;
use mttx_api_backend::state::{ApiState, Seams};
use mttx_api_backend::{app_router, identity::sessions, install_tls_provider, validate_app_access};
use mttx_depot::Depot;
use mttx_domain::{Clock, Entropy, TenantId};
use mttx_machine::sim::{CallFate, Delivery};
use mttx_storage::Storage;
use mttx_testkit::{Credential, DpopKey};
use serde_json::{Value, json};

use crate::cli::{MemFiles, ReplicaEgress, Routers};
use crate::creators::{Creator, OPERATOR_SECRET};
use crate::ctx::Ctx;
use crate::faults::CrashGate;
use crate::idp;
use crate::idp::SimIdp;
use crate::judge::genesis_of;
use crate::net::Net;
use crate::people::{Actor, Grant, Role};
use crate::seams::{Background, SimEntropy, VirtualClock};
use crate::tenant::CreatedBy;
use crate::trace::Action;
use mttx_api_backend::identity::sign_in;
use mttx_api_backend::identity::sign_in::Origin;
use mttx_client::Context;

const CLI_CREDENTIALS: &str = "/home/sim/.config/mattrax/credentials.json";

const CRYPTO_KEY: [u8; 32] = [7; 32];
/// The home tenant's administrator, who is none of the actors.
const HOME_ADMIN: &str = "operator@example.test";
pub(crate) const EVIL_ORIGIN: &str = "https://evil.example";
pub(crate) const SESSION_COOKIE: &str = "__Host-mattrax_session";
/// The server provider's `max_session_age` (the default, 12 hours).
pub(crate) const MAX_SESSION_AGE: i64 = 12 * 3600;
/// Claims older than this are refreshed with the IdP before a request uses them.
pub(crate) const REFRESH_AFTER: i64 = sessions::REFRESH_AFTER_SECONDS;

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

/// One trial's world.
pub struct World {
    pub(crate) env: Env,
    _observer: mttx_machine::observe::Installed,
    pub(crate) services: ServicesWorld,
    pub(crate) apple: AppleWorld,
    pub(crate) ci: CiWorld,
    pub(crate) saml: SamlWorld,
    /// What the audit log must hold, and the tailing clients.
    pub(crate) audit: AuditLedger,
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
        let dns = Arc::new(crate::dns::Dns::default());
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
        let services = ServicesWorld::new(&ctx);
        let apple = AppleWorld::new(&ctx);
        let ci = CiWorld::new(&ctx);
        let saml = SamlWorld::new(&ctx);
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
            env: Env::new(shared, built, routers, seed, gate, observed, dns),
            _observer: observer,
            audit: AuditLedger::default(),
            services,
            apple,
            ci,
            saml,
        };
        world
            .env
            .settle_connections(&world.services.fake_handle())
            .await;
        if config.provider == Provider::Tenant {
            world.env.create_home(&mut world.services).await?;
        }
        for actor in Actor::ALL {
            sign_in(&mut world.env, actor).await?;
        }
        Ok(world)
    }

    /// The environment this world was built with.
    pub(crate) fn generated_action(&self, prng: &mut Prng) -> Action {
        crate::trial::generate(prng, &self.env, &self.services, &self.saml, &self.apple)
    }

    pub(crate) fn directed_action(&self, prng: &mut Prng, in_flight: &[Action]) -> Action {
        crate::goals::directed(
            prng,
            &self.env,
            &self.services,
            &self.saml,
            &self.apple,
            in_flight,
        )
    }

    pub fn config(&self) -> WorldConfig {
        self.env.config().clone()
    }

    /// The requirements this world has reached so far, such as `cross-site-refused`.

    pub(crate) fn arm_crash(&self, after: Option<u32>) {
        self.env.arm_crash(after);
    }

    pub(crate) fn disarm_crash(&self) -> crate::faults::GateReport {
        self.env.disarm_crash()
    }

    pub(crate) fn set_picker(&self, picker: Box<dyn mttx_machine::sim::Picker>) {
        self.env.set_picker(picker);
    }

    pub(crate) fn take_schedule_log(&self) -> Vec<(String, usize)> {
        self.env.take_schedule_log()
    }

    pub fn coverage(&self) -> BTreeSet<&'static str> {
        self.env.covered_labels()
    }

    /// Whether any replica has seen every `coverage` label the trial needs.
    pub fn replicas(&self) -> usize {
        self.env.replica_count()
    }

    /// Applies one action, then drains the server's background work. A step
    /// whose names point at nothing does nothing, which keeps shrunk traces valid.
    pub async fn act(&mut self, action: &Action) -> Result<(), Failure> {
        let doer = self.audit.doer_of(&mut self.env, action);
        let marks = self.audit.audit_marks(&mut self.env);
        act_step(
            &mut self.env,
            &mut self.services,
            &mut self.saml,
            &mut self.apple,
            &mut self.ci,
            &mut self.audit,
            action,
        )
        .await?;
        self.audit
            .expect_marked(&mut self.env, &marks, &doer, &doer);
        self.audit.judge_step(&mut self.env).await?;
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

impl Env {
    /// Creates the home tenant with the operator's setup secret: its genesis names the
    /// `sso` provider and makes someone who isn't an actor its administrator.
    pub(crate) async fn create_home(
        &mut self,
        services: &mut ServicesWorld,
    ) -> Result<(), Failure> {
        let id = self.replica(0).state.new_id::<TenantId>();
        let mut config = json!({ "tenant": {
        "id": id,
        "name": "Home",
        "access": [{ "provider": crate::config::PROVIDER_ID, "email": HOME_ADMIN, "role": Role::Administrator.name() }],
    } });
        config["tenant"]["providers"] = json!([sso_provider()]);
        let reply = self.browser(&services.fake_handle(),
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
        self.sign_in_tenant = Some(id);
        Ok(())
    }
}

/// The identity key of the people's provider, as sessions record it.
/// The provider ID access entries for the people name.
pub(crate) fn people_provider(env: &Env) -> &'static str {
    match env.config().provider {
        Provider::Tenant => crate::config::PROVIDER_ID,
        Provider::Mattrax => mttx_config_schema::MATTRAX_PROVIDER,
    }
}

/// Signs `actor` in at the IdP and creates a DPoP-bound session holding the
/// IdP's refresh token, as the CLI's device flow does.
pub(crate) async fn sign_in(env: &mut Env, actor: Actor) -> Result<(), Failure> {
    let Some(refresh) = env.idp().sign_in(actor.email().as_str()) else {
        env.cover("idp-refused-sign-in");
        return Ok(());
    };
    let key = DpopKey::generate_from(&**env.entropy());
    let email = actor.email();
    let state = Arc::clone(&env.replica(0).state);
    let claims = json!({ "sub": email.as_str(), "email": email.as_str(), "email_verified": true });
    let identity = sign_in::identity_from_claims(&env.people_identity(), email.as_str(), &claims);
    let origin = match env.home_tenant() {
        Some(home) => Origin::Tenant(home, crate::config::PROVIDER_ID.to_owned()),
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
    env.remember_secret(secret.clone());
    env.remember_secret(refresh.clone());
    env.push_session(
        actor,
        Session {
            credential: Credential { secret, key },
            refresh,
        },
    );
    Ok(())
}

/// A browser signs in through the people's provider, from `tenant`'s
/// sign-in page when given, to decide `handoff`, and confirms it with
/// `user_code`, after a wrong code first when `wrong_code_first`. Returns
/// `None` when the IdP refused the sign-in.
#[expect(
    clippy::too_many_arguments,
    reason = "each argument is a separate choice of the flow being judged"
)]

pub(crate) fn cli_context(
    env: &Env,
    services: &ServicesWorld,
    actor: Actor,
    replica: usize,
) -> Context {
    let files = env
        .cli(actor)
        .map(|cli| Arc::clone(&cli.files))
        .unwrap_or_else(|| Arc::new(MemFiles::new(Arc::clone(&env.clock()))));
    let services_on = env.config().services != ServicesMode::Off;
    Context {
        clock: Arc::clone(&env.clock()),
        entropy: Arc::clone(&env.entropy()),
        egress: Arc::new(ReplicaEgress {
            routers: env.routers(),
            replica: env.replica_slot(replica),
            host: PUBLIC_HOST,
            services: services_on.then(|| {
                (
                    SERVICES_HOST,
                    Arc::clone(&services.fake_handle()) as Arc<dyn mttx_egress::Egress>,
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
pub(crate) fn cli(env: &mut Env, actor: Actor) -> &mut CliModel {
    let clock = Arc::clone(&env.clock());
    env.cli_or_insert(actor, || CliModel {
        files: Arc::new(MemFiles::new(clock)),
        session: None,
        account: false,
    })
}

/// Whether the actor's CLI holds a session through the people's provider
/// that the server accepts now.
pub(crate) fn cli_session_usable(env: &Env, actor: Actor) -> bool {
    let Some(session) = cli_session(env, actor) else {
        return false;
    };
    env.usable(
        actor,
        SessionRef {
            refresh: &session.refresh,
            secret: &session.secret,
        },
    ) && session.tenant.as_ref().is_none_or(|tenant| {
        env.tenant_index_where(|model| &model.id == tenant && model.live())
            .is_some()
    })
}

pub(crate) fn cli_session(env: &Env, actor: Actor) -> Option<&CliSession> {
    env.cli(actor)?.session.as_ref()
}

/// Whether the actor's CLI is signed in to the Mattrax account.
pub(crate) fn cli_account(env: &Env, actor: Actor) -> bool {
    env.cli(actor).is_some_and(|cli| cli.account)
}

/// Whether the actor's CLI holds a device-flow session another request is
/// refreshing, which answers `503` until it's done.
pub(crate) fn cli_refreshing(env: &Env, actor: Actor) -> bool {
    cli_session(env, actor).is_some_and(|session| {
        env.refreshing(SessionRef {
            refresh: &session.refresh,
            secret: &session.secret,
        })
    })
}

/// Whether anything outside the server would make a CLI step fail: an
/// outage, or an IdP that no longer knows the actor. Another request
/// refreshing the CLI's session also makes the step fail with `503`.
pub(crate) fn cli_disturbed(env: &mut Env, services: &mut ServicesWorld, actor: Actor) -> bool {
    if cli_refreshing(env, actor) {
        env.cover("cli-session-refreshing");
        return true;
    }
    env.idp_down_anywhere()
        || services.fake_handle().is_down()
        || !env.idp().is_active(actor.email().as_str())
}

/// Fails the step if the CLI saw a server error that no outage explains.
pub(crate) fn cli_errors(env: &Env) -> Result<(), Failure> {
    let errors = env.take_errors();
    let unexplained: Vec<&String> = errors
        .iter()
        .filter(|error| !(env.idp_down_anywhere() && error.contains("idp-unavailable")))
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
pub(crate) async fn cli_sign_in(
    env: &mut Env,
    services: &mut ServicesWorld,
    actor: Actor,
    replica: usize,
    wrong_code: bool,
    account: bool,
) -> Result<(), Failure> {
    if account {
        return cli_account_sign_in(env, services, actor, wrong_code).await;
    }
    if cli_session_usable(env, actor) {
        return Ok(());
    }
    let tenant_id = match env.config().provider {
        Provider::Tenant => match env.visible(actor).into_iter().next() {
            Some(tenant) => Some(tenant),
            None => return Ok(()),
        },
        Provider::Mattrax => None,
    };
    cli(env, actor);
    let context = cli_context(env, services, actor, replica);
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
            browser_confirm(
                env,
                services,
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
    cli_errors(env)?;
    let Some(reply) = decision? else {
        env.cover("cli-sign-in-refused");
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
        env.cover("wrong-code");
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
        || identity != env.people_identity()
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
    let refresh = env
        .idp()
        .latest_grant(actor.email().as_str())
        .ok_or_else(|| Failure::new("cli-sign-in", "the IdP granted nothing"))?;
    env.remember_secret(credential.token.clone());
    env.remember_secret(refresh.clone());
    cli(env, actor).session = Some(CliSession {
        refresh,
        secret: credential.token,
        tenant: tenant_id,
    });
    env.cover("cli-sign-in");
    Ok(())
}

/// `mttx auth login` with no server: the Mattrax account's device sign-in
/// on Cloud Services, confirmed on mattrax.app, or denied there after a
/// wrong code. No server session changes.
pub(crate) async fn cli_account_sign_in(
    env: &mut Env,
    services: &mut ServicesWorld,
    actor: Actor,
    wrong_code: bool,
) -> Result<(), Failure> {
    if env.config().services == ServicesMode::Off
        || cli_account(env, actor)
        || services.fake_handle().is_down()
        || !services
            .fake_handle()
            .account_active(actor.email().as_str())
    {
        return Ok(());
    }
    cli(env, actor);
    let context = cli_context(env, services, actor, 0);
    let before = stored_sessions(&context)?;
    let fake = Arc::clone(&services.fake_handle());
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
        env.cover("cli-account-denied");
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
    env.remember_secret(stored.token.clone());
    self::cli(env, actor).account = true;
    env.cover("cli-account-sign-in");
    Ok(())
}

/// `mttx tenants list`: the CLI lists exactly the tenants the active
/// configurations grant the actor through what it holds. With the account,
/// `mattrax` is listed through a fresh ID token rather than a stored session.
pub(crate) async fn cli_list_tenants(
    env: &mut Env,
    services: &mut ServicesWorld,
    actor: Actor,
    replica: usize,
) -> Result<(), Failure> {
    let Some(cli) = env.cli(actor) else {
        return Ok(());
    };
    let (session, account) = (cli.session.clone(), cli.account);
    if (session.is_none() && !account) || cli_disturbed(env, services, actor) {
        return Ok(());
    }
    let mattrax = env.config().provider == Provider::Mattrax;
    let session_ok = cli_session_usable(env, actor);
    let sees = session_ok || (mattrax && account);
    let context = cli_context(env, services, actor, replica);
    let listed = mttx_client::tenants::list_all(&context, PUBLIC_URL, mttx_api::ListState::Active)
        .await
        .map(|listed| listed.list);
    cli_errors(env)?;
    let listed: BTreeSet<String> = listed
        .map_err(|error| Failure::new("cli", format!("listing tenants: {error}")))?
        .items
        .into_iter()
        .map(|entry| entry.tenant.id.as_str().to_owned())
        .collect();
    let expected: BTreeSet<String> = if sees {
        env.visible(actor).iter().map(ToString::to_string).collect()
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
        env.cover("cli-account-token");
    }
    env.cover("cli-list");
    Ok(())
}

/// A tenant command on the actor's CLI: it chooses its credential from the
/// tenant's providers and uses it, renewing through the account when a
/// sign-in through `mattrax` ended. The credential it picks is always one
/// of the tenant's providers, and it asks for a sign-in only when nothing
/// it holds would do.
pub(crate) async fn cli_show_tenant(
    env: &mut Env,
    services: &mut ServicesWorld,
    actor: Actor,
    replica: usize,
    tenant: usize,
) -> Result<(), Failure> {
    let Some(tenant) = env.tenant_slot(tenant) else {
        return Ok(());
    };
    if !env.tenant(tenant).live() || cli_disturbed(env, services, actor) {
        return Ok(());
    }
    let id = env.tenant(tenant).id.clone();
    cli(env, actor);
    let context = cli_context(env, services, actor, replica);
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
    let account = cli_account(env, actor);
    let session_ok = cli_session_usable(env, actor);
    let chosen = mttx_client::select::tenant_client(&context, PUBLIC_URL, &id).await;
    cli_errors(env)?;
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
            env.cover("cli-sign-in-needed");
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
        env.cover("cli-account-token");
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
    cli_errors(env)?;
    let mattrax = env.config().provider == Provider::Mattrax;
    let mattrax_identity = offered
        .iter()
        .find(|provider| provider.id == mttx_config_schema::MATTRAX_PROVIDER)
        .map(|provider| provider.identity.as_str());
    let renewable = mattrax
        && account
        && mattrax_identity == Some(identity.as_str())
        && !services.fake_handle().is_down();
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
        env.cover("cli-account-renewed");
    }
    let people = identity == env.people_identity();
    let reliable = through_account || (people && (session_ok || (mattrax && account)));
    let readable =
        env.visible(actor).contains(&id) && env.role_of(actor, tenant) == Some(Role::Administrator);
    if reliable && shown.is_ok() != readable {
        return Err(Failure::new(
            "cli-tenant",
            format!(
                "{actor:?}'s CLI read {id} through {identity}: {:?}; the active configuration lets it read: {readable}",
                shown.err().map(|error| error.to_string())
            ),
        ));
    }
    env.cover("cli-tenant-credential");
    Ok(())
}

/// `mttx auth logout`: every server session ends on every replica at once.
/// With `account`, the Mattrax account signs out of Cloud Services instead.
pub(crate) async fn cli_sign_out(
    env: &mut Env,
    services: &mut ServicesWorld,
    actor: Actor,
    replica: usize,
    account: bool,
) -> Result<(), Failure> {
    if account {
        if !cli_account(env, actor) {
            return Ok(());
        }
        let context = cli_context(env, services, actor, replica);
        let down = services.fake_handle().is_down();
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
            || (!down && services.fake_handle().account_user(&token).is_some())
        {
            return Err(Failure::new(
                "account-sign-out",
                format!(
                    "signing the Mattrax account out (Cloud Services down: {down}) ended with {:?}",
                    signed_out.logout_error.map(|error| error.to_string())
                ),
            ));
        }
        cli(env, actor).account = false;
        env.cover("cli-account-sign-out");
        return Ok(());
    }
    if !cli_session_usable(env, actor) {
        return Ok(());
    }
    let context = cli_context(env, services, actor, replica);
    let stored: Vec<_> = mttx_client::Credentials::load(&context)
        .map_err(|error| Failure::new("cli", error))?
        .sessions(PUBLIC_URL)
        .map(|(identity, credential)| (identity.clone(), credential.clone()))
        .collect();
    let signed_out = mttx_client::sign_out(&context, PUBLIC_URL, None)
        .await
        .map_err(|error| Failure::new("cli", error.to_string()))?;
    cli_errors(env)?;
    let people = env.people_identity();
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
    cli(env, actor).session = None;
    for (identity, credential) in stored {
        for other in 0..env.replica_count() {
            let client = mttx_client::Client::with_credential(
                PUBLIC_URL,
                cli_context(env, services, actor, other),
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
    cli_errors(env)?;
    env.cover("cli-sign-out");
    Ok(())
}

pub(crate) async fn act_step(
    env: &mut Env,
    services: &mut ServicesWorld,
    saml: &mut SamlWorld,
    apple: &mut AppleWorld,
    ci: &mut CiWorld,
    audit: &mut AuditLedger,
    action: &Action,
) -> Result<(), Failure> {
    match action {
        Action::SignIn { actor } => sign_in(env, *actor).await?,
        Action::CliSignIn {
            actor,
            replica,
            wrong_code,
            account,
        } => cli_sign_in(env, services, *actor, *replica, *wrong_code, *account).await?,
        Action::CliListTenants { actor, replica } => {
            cli_list_tenants(env, services, *actor, *replica).await?
        }
        Action::CliShowTenant {
            actor,
            replica,
            tenant,
        } => cli_show_tenant(env, services, *actor, *replica, *tenant).await?,
        Action::CliSignOut {
            actor,
            replica,
            account,
        } => cli_sign_out(env, services, *actor, *replica, *account).await?,
        Action::IdpRemove { actor } => {
            env.idp().remove(actor.email().as_str());
        }
        Action::IdpRestore { actor } => {
            env.idp().restore(actor.email().as_str());
        }
        Action::IdpOutage { down } => {
            env.idp().set_down(*down);
        }
        Action::SignOut {
            actor,
            replica,
            index,
        } => sign_out(env, services, *actor, *replica, *index).await?,
        Action::CreateTenant {
            actor,
            replica,
            tenant,
            creator,
        } => {
            create_tenant(
                env, services, saml, audit, *actor, *replica, *tenant, *creator,
            )
            .await?
        }
        Action::Deploy { .. } => env.solo(services, saml, action).await?,
        Action::DeleteTenant { .. } => env.solo(services, saml, action).await?,
        Action::RestoreTenant { .. } => env.solo(services, saml, action).await?,
        Action::EnrollByDomain {
            actor,
            replica,
            tenant,
        } => crate::lifecycle::enroll_by_domain(env, services, *actor, *replica, *tenant).await?,
        Action::QueueDeviceAction { .. } => env.solo(services, saml, action).await?,
        Action::CancelDeviceAction { .. } => env.solo(services, saml, action).await?,
        Action::RunJob { replica, job } => {
            crate::lifecycle::run_job(env, audit, *replica, *job).await?
        }
        Action::RestartWithEnv { replica, services } => {
            crate::lifecycle::restart_with_env(env, *replica, *services).await?
        }
        Action::Csrf {
            actor,
            replica,
            tenant,
            target,
        } => crate::lifecycle::csrf(env, services, *actor, *replica, *tenant, *target).await?,
        Action::Services(action) => services.act_services(env, action).await?,
        Action::Apple(action) => apple.act_apple(env, services, saml, action).await?,
        Action::Ci(action) => {
            ci.act_ci(env, &services.fake_handle(), saml, action)
                .await?
        }
        Action::Saml(action) => saml.act_saml(env, &services.fake_handle(), action).await?,
        Action::Draft(action) => crate::drafts::act_draft(env, services, saml, action).await?,
        Action::CheckIn {
            replica,
            tenant,
            device,
            replay,
        } => check_in(env, services, *replica, *tenant, *device, *replay).await?,
        Action::EnrollAndroid {
            actor,
            replica,
            tenant,
            shared,
            twist,
        } => {
            enroll_android(
                env, services, *actor, *replica, *tenant, *shared, *twist, false,
            )
            .await?
        }
        Action::Approve { .. } => env.solo(services, saml, action).await?,
        Action::ConcurrentApprove {
            tenant,
            first,
            second,
            replicas,
        } => {
            concurrent_approve(
                env, services, saml, audit, *tenant, *first, *second, *replicas,
            )
            .await?
        }
        Action::CrossSiteWrite {
            actor,
            replica,
            tenant,
            index,
        } => cross_site_write(env, services, *actor, *replica, *tenant, *index).await?,
        Action::RefreshRace {
            actor,
            index,
            replicas,
            wait,
        } => {
            if *wait > 0 {
                tokio::time::advance(Duration::from_secs((*wait).min(MAX_ADVANCE))).await;
                env.load_refresh_claims().await?;
            }
            refresh_race(env, services, *actor, *index, *replicas).await?
        }
        Action::Restart { replica } => {
            restart_replica(env, *replica).await?;
            env.cover("restart");
        }
        Action::OpenTail => {
            audit.open_tails(env)?;
            env.cover("tail-open");
        }
        Action::CloseTail => {
            audit.close_tails();
            env.cover("tail-closed");
        }
        Action::AgeDays { days } => {
            tokio::time::advance(Duration::from_secs((*days).clamp(1, MAX_AGE_DAYS) * 86_400))
                .await;
            env.load_refresh_claims().await?;
            env.cover("aged-out");
        }
        Action::Advance { seconds } => {
            tokio::time::advance(Duration::from_secs((*seconds).clamp(1, MAX_ADVANCE))).await;
            env.load_refresh_claims().await?;
        }
    };
    env.background().settle().await;
    env.advance_step();
    Ok(())
}

/// Rebuilds a replica with empty caches, on the same depot.
pub(crate) async fn restart_replica(env: &mut Env, replica: usize) -> Result<(), Failure> {
    let index = env.replica_slot(replica);
    let services = env.replica(index).services;
    let (state, authority) = env.state_for(index, services).await?;
    env.replace_replica(index, Replica::new(state, authority, services));
    env.routers()
        .set(index, Arc::clone(&env.replica(index).router));
    Ok(())
}

/// Two requests with one session reach two replicas at once. When the
/// session's claims need a refresh, both race to refresh them with the
/// IdP; each answer must still be what the IdP and the clock say.
pub(crate) async fn refresh_race(
    env: &mut Env,
    services: &mut ServicesWorld,
    actor: Actor,
    index: usize,
    replicas: (usize, usize),
) -> Result<(), Failure> {
    let candidates: Vec<usize> = env
        .sessions_of(actor)
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, session)| env.age(session.view()) <= MAX_SESSION_AGE)
        .map(|(position, _)| position)
        .collect();
    if candidates.is_empty() {
        return Ok(());
    }
    let position = candidates[index % candidates.len()];
    let Some(session) = env
        .sessions_of(actor)
        .and_then(|sessions| sessions.get(position))
        .cloned()
    else {
        return Ok(());
    };
    let view = session.view();
    let age = env.age(view);
    let refresh = env.needs_refresh(view);
    let held = env.refreshing(view);
    let active = env.idp().is_active(actor.email().as_str());
    let expected_on = |replica: usize| match (refresh, held, env.idp_down_for(replica), active) {
        (false, ..) => 200,
        (true, true, ..) => 503,
        (true, false, true, _) => 503,
        (true, false, false, true) => 200,
        (true, false, false, false) => 401,
    };
    let (a, b) = (env.replica_slot(replicas.0), env.replica_slot(replicas.1));
    let expected = [expected_on(a), expected_on(b)];
    let down = env.idp_down_for(a) || env.idp_down_for(b);
    let replies = env
        .run_tasks(vec![
            (
                format!("list tenants on replica-{a}"),
                Box::pin(env.call(
                    &services.fake_handle(),
                    a,
                    Method::GET,
                    "/api/v1/tenants",
                    Auth::Bearer(&session.credential),
                    None,
                )) as crate::faults::Task<'_, Result<Reply, Failure>>,
            ),
            (
                format!("list tenants on replica-{b}"),
                Box::pin(env.call(
                    &services.fake_handle(),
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
            env.cover("session-refreshing");
        }
        let wanted = reply.status == expected && (expected != 503 || held == refreshing(&reply));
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
        env.cover("refresh-race");
    }
    if expected.contains(&401)
        && !held
        && let Some(sessions) = env.sessions_mut(actor)
    {
        let ended = sessions.remove(position);
        env.end_session(actor, ended.credential);
    }
    Ok(())
}

pub(crate) async fn sign_out(
    env: &mut Env,
    services: &mut ServicesWorld,
    actor: Actor,
    replica: usize,
    index: usize,
) -> Result<(), Failure> {
    let usable: Vec<usize> = env
        .sessions_of(actor)
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, session)| env.usable(actor, session.view()))
        .map(|(position, _)| position)
        .collect();
    if usable.len() < 2 {
        return Ok(());
    }
    let position = usable[index % usable.len()];
    let credential = env
        .sessions_mut(actor)
        .map(|sessions| sessions.remove(position).credential)
        .ok_or_else(|| Failure::new("setup", "actor has no sessions"))?;
    let reply = env
        .call(
            &services.fake_handle(),
            replica,
            Method::DELETE,
            "/api/v1/auth/session",
            Auth::Bearer(&credential),
            None,
        )
        .await?;
    expect(&reply, "sign-out", |status| (200..300).contains(&status))?;
    env.sign_out(actor, credential);
    env.cover("sign-out");
    Ok(())
}

pub(crate) async fn create_tenant(
    env: &mut Env,
    services: &mut ServicesWorld,
    saml: &mut SamlWorld,
    audit: &mut AuditLedger,
    actor: Actor,
    replica: usize,
    tenant: usize,
    creator: Creator,
) -> Result<(), Failure> {
    let existing = env.tenant_slot(tenant);
    let id = env.creation_id(tenant);
    let Some((body, created_by)) = services.creation(env, saml, actor, replica, creator, &id)?
    else {
        return Ok(());
    };
    let reply = env
        .browser(
            &services.fake_handle(),
            replica,
            Method::POST,
            "/api/v1/tenants",
            &[],
            Some(body),
        )
        .await?;
    judge_creation(
        env,
        services,
        audit,
        existing,
        &id,
        (actor, creator, replica),
        created_by,
        &reply,
    )
    .await?;
    Ok(())
}

/// Judges a creation's reply: a grant the server doesn't trust creates
/// nothing; a trusted one creates the tenant, returns it again to the
/// same creator, and refuses another creator the ID.
pub(crate) async fn judge_creation(
    env: &mut Env,
    services: &mut ServicesWorld,
    audit: &mut AuditLedger,
    existing: Option<usize>,
    id: &TenantId,
    (actor, creator, replica): (Actor, Creator, usize),
    created_by: Option<CreatedBy>,
    reply: &Reply,
) -> Result<(), Failure> {
    if creator == Creator::Services
        && services.services_on(env, replica)
        && reply.status == 503
        && services.fake_handle().unverifiable()
    {
        if existing.is_none() && services.tenant_exists(env, id).await? {
            return Err(Failure::new(
                "tenant-creators",
                format!("tenant {id} exists though its creation answered 503"),
            ));
        }
        env.cover("services-outage");
        return Ok(());
    }
    let Some(created_by) = created_by else {
        let (status, code) = services.refusal_of(env, creator, replica);
        expect_code(reply, status, code, "tenant-creators")?;
        if existing.is_none() && services.tenant_exists(env, id).await? {
            return Err(Failure::new(
                "tenant-creators",
                format!("an untrusted grant created tenant {id}"),
            ));
        }
        env.cover("grant-refused");
        if code == "creator-not-allowed" {
            env.cover("grant-not-allowed");
        }
        return Ok(());
    };
    match existing {
        None => {
            expect(reply, "tenant-create", |status| status == 201)?;
            env.push_tenant(TenantModel::genesis(
                id.to_owned(),
                genesis_of(reply)?,
                actor,
                created_by,
            ));
            env.cover(match created_by {
                CreatedBy::Secret => "created-with-secret",
                CreatedBy::Account(_) => "created-with-services",
            });
            audit.expect_created(env, id, created_by);
        }
        Some(index) if env.tenant(index).purged => {
            expect(reply, "tenant-create", |status| status == 201)?;
            if let Some(key) = services.fake_handle().server_key() {
                services
                    .fake_handle()
                    .cloud()
                    .forget_purge(&key, id.as_str());
            }
            *env.tenant_mut(index) =
                TenantModel::genesis(id.to_owned(), genesis_of(reply)?, actor, created_by);
            audit.forget(id);
            audit.expect_created(env, id, created_by);
            env.cover("purged-id-reused");
        }
        Some(index) if env.tenant(index).created_by == created_by => {
            expect(reply, "tenant-create", |status| {
                (200..300).contains(&status)
            })?;
            env.cover("tenant-retry");
        }
        Some(_) => {
            expect_code(reply, 409, "tenant-id-taken", "tenant-id-taken")?;
            env.cover("tenant-id-taken");
        }
    }
    Ok(())
}

pub(crate) async fn concurrent_approve(
    env: &mut Env,
    services: &mut ServicesWorld,
    saml: &mut SamlWorld,
    audit: &mut AuditLedger,
    tenant: usize,
    first: u32,
    second: u32,
    replicas: (usize, usize),
) -> Result<(), Failure> {
    let Some(tenant) = env.tenant_slot(tenant) else {
        return Ok(());
    };
    let model = &env.tenant(tenant);
    if !model.live()
        || first == second
        || model.deployment(first).is_none()
        || model.deployment(second).is_none()
    {
        return Ok(());
    }
    let creator = model.creator;
    let (a, b) = (env.replica_slot(replicas.0), env.replica_slot(replicas.1));
    let (Some(first_request), Some(second_request)) = (
        crate::race::request_for(
            env,
            saml,
            services,
            &Action::Approve {
                actor: creator,
                replica: a,
                tenant,
                version: first,
                force: true,
            },
        )?,
        crate::race::request_for(
            env,
            saml,
            services,
            &Action::Approve {
                actor: creator,
                replica: b,
                tenant,
                version: second,
                force: true,
            },
        )?,
    ) else {
        return Ok(());
    };
    let replies = env
        .run_tasks(vec![
            (
                format!("approve v{first} on replica {a}"),
                Box::pin(env.send(&services.fake_handle(), &first_request))
                    as crate::faults::Task<'_, _>,
            ),
            (
                format!("approve v{second} on replica {b}"),
                Box::pin(env.send(&services.fake_handle(), &second_request)),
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
            audit.expect_approval(env, tenant, version);
        }
    }
    let active_before = env.tenant(tenant).active;
    let held_elsewhere = env
        .tenant_indices_where(|other| other.domain && !other.purged)
        .into_iter()
        .any(|index| index != tenant);
    let mut possible = Vec::new();
    for (reply, version) in [(&one, first), (&two, second)] {
        let code = reply.code();
        let already =
            reply.status == 409 && active_before == Some(version) && code == Some("already-active");
        let claims = env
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
            env.cover("domain-taken");
        } else if refreshing(reply) {
            env.cover("session-refreshing");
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
    env.cover("concurrent-approve");
    let observed = observed_active(env, services, a, tenant).await?;
    if !possible.contains(&observed) {
        return Err(Failure::new(
            "activation-atomic",
            format!(
                "after racing approvals of v{first} and v{second}, the tenant is on {observed:?}"
            ),
        ));
    }
    let claims = observed
        .and_then(|version| env.tenant(tenant).deployment(version))
        .is_some_and(|deployment| deployment.extras.domain);
    if claims && held_elsewhere {
        return Err(Failure::new(
            "domains",
            format!(
                "racing approvals left {} on v{observed:?}, which claims a domain another tenant holds",
                env.tenant(tenant).id
            ),
        ));
    }
    env.tenant_mut(tenant).active = observed;
    env.tenant_mut(tenant).domain = claims;
    Ok(())
}

pub(crate) async fn observed_active(
    env: &Env,
    services: &ServicesWorld,
    replica: usize,
    tenant: usize,
) -> Result<Option<u32>, Failure> {
    let creator = env.tenant(tenant).creator;
    let Some(credential) = env.first_credential(creator) else {
        return Err(Failure::new("setup", "creator has no sessions"));
    };
    let id = &env.tenant(tenant).id;
    let reply = env
        .call(
            &services.fake_handle(),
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
        .and_then(|id| env.tenant(tenant).version_of(id)))
}

pub(crate) async fn cross_site_write(
    env: &mut Env,
    services: &mut ServicesWorld,
    actor: Actor,
    replica: usize,
    tenant: usize,
    index: usize,
) -> Result<(), Failure> {
    let Some(tenant) = env.tenant_slot(tenant) else {
        return Ok(());
    };
    let usable = env.credentials(actor);
    if usable.is_empty() {
        return Ok(());
    }
    let credential = usable[index % usable.len()].clone();
    let id = env.tenant(tenant).id.clone();
    let access = BTreeMap::from([(env.tenant(tenant).creator, Role::Administrator)]);
    let reply = env.call(&services.fake_handle(),
            replica,
            Method::POST,
            &format!("/api/v1/tenants/{id}/deployments"),
            Auth::Cookie(&credential, EVIL_ORIGIN),
            Some(json!({ "config": config_json(env.config().provider, id.as_str(), &access, None, false), "message": "cross-site" })),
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
    env.cover("cross-site-refused");
    Ok(())
}

impl World {
    pub(crate) fn now(&self) -> OffsetDateTime {
        self.env.clock().now().to_offset_date_time()
    }

    pub(crate) async fn catch_up(&mut self) -> Result<(), Failure> {
        self.env.load_refresh_claims().await
    }

    pub(crate) async fn quiet(&self) -> Result<(), Failure> {
        crate::properties::quiet::quiet(&self.env, &self.services, &self.audit).await
    }

    pub(crate) async fn converged(&mut self) -> Result<(), Failure> {
        crate::properties::liveness::converged(
            &mut self.env,
            &mut self.services,
            &mut self.apple,
            &mut self.audit,
        )
        .await
    }

    pub(crate) fn can_race(&self, msg: &Action) -> bool {
        crate::race::can_race(&self.env, msg)
    }

    pub(crate) async fn heal(&mut self) -> Result<(), Failure> {
        self.env.heal(&mut self.services);
        Ok(())
    }

    pub(crate) async fn fire_timer(&mut self, timer: Tick) -> Result<(), Failure> {
        tick(
            &mut self.env,
            &mut self.services,
            &mut self.apple,
            &mut self.audit,
            timer,
        )
        .await
    }

    pub(crate) async fn race_round(
        &mut self,
        racing: &[(Action, Delivery, u32)],
        actions: &[Action],
    ) -> Result<Vec<bool>, Failure> {
        if racing.iter().any(|(_, _, copy)| *copy > 0) {
            self.env.cover("duplicate-delivery");
        }
        self.arm_crash(None);
        let raced = crate::race::race(
            &mut self.env,
            &mut self.services,
            &mut self.saml,
            &mut self.audit,
            &actions,
        )
        .await;
        let report = self.disarm_crash();
        let applied = raced?;
        let mut retry = Vec::with_capacity(applied.len());
        for ((_, delivery, _), applied) in racing.iter().zip(applied) {
            let lost = applied && delivery.drop_response;
            if lost && report.commits > 0 {
                self.env.cover("response-dropped-after-commit");
            }
            retry.push(lost);
        }
        Ok(retry)
    }

    pub(crate) async fn deliver(
        &mut self,
        msg: &Action,
        delivery: &Delivery,
        copy: u32,
    ) -> Result<bool, Failure> {
        let faulty = crashable(msg);
        let delivery = if faulty {
            delivery.clone()
        } else {
            Delivery::default()
        };
        let msg = msg.clone();
        if copy > 0 {
            self.env.cover("duplicate-delivery");
        }
        let timeouts = delivery.calls.contains(&CallFate::TimeOut);
        self.env.begin_delivery(delivery.calls.clone(), timeouts);
        self.arm_crash(delivery.crash_after_commit);
        let acted = self.act(&msg).await;
        let report = self.disarm_crash();
        let timed_out = self.env.end_delivery();
        if report.crashed {
            self.env.cover("crash-after-commit");
            restart_replica(&mut self.env, destination(&msg).unwrap_or(0)).await?;
            self.env.resync(&mut self.audit).await?;
            self.env.load_refresh_claims().await?;
            return Ok(true);
        }
        match acted {
            Ok(_) if delivery.drop_response => {
                if report.commits > 0 {
                    self.env.cover("response-dropped-after-commit");
                }
                Ok(true)
            }
            Ok(_) => Ok(false),
            Err(_) if timed_out => {
                self.env.cover("call-timed-out");
                self.env.resync(&mut self.audit).await?;
                Ok(true)
            }
            Err(failure) => Err(failure),
        }
    }
}
