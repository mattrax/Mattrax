//! The Mattrax world: server replicas on one depot, the people who use them, a
//! model of what each action should have done, and the checks run after every
//! step. Everything runs on the calling task, so a trial is a pure function of
//! its seed and its actions.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use http::{Method, StatusCode};
use mttx_api_backend::crypto::SecretCrypto;
use mttx_api_backend::settings::Settings;
use mttx_api_backend::state::{ApiState, Seams};
use mttx_api_backend::{apple_device, install_tls_provider, sessions};
use mttx_depot::{CommandState, Depot};
use mttx_domain::{Clock, DeviceActionKind, DevicePlatform, DeviceState, Email, Entropy, TenantId};
use mttx_storage::Storage;
use mttx_testkit::{Credential, DpopKey, TestRequest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::actions::EnrollTwist;
use crate::actions::Extras;
use crate::actions::{Action, Actor, Grant, Role};
use crate::cli::{MemFiles, ReplicaEgress, Routers};
use crate::creators::{CreatedBy, Creator, OPERATOR_SECRET, WRONG_SECRET};
use crate::faults::{CrashGate, Sched};
use crate::idp::{self, SimIdp};
use crate::net::Net;
use crate::seams::{Background, MemStorage, SimEntropy, VirtualClock};
use android_dm_policy::DeviceFacts;
use android_dm_policy::ManagementMode;
use android_dm_protocol::{
    DeviceDescriptor, EncryptedResponse, EnrollmentCompleteResponse, MDM_PREFIX, SyncRequest,
    envelope,
};
use mttx_api_backend::access::Origin;
use mttx_api_backend::approvals::APPROVAL_COOKIE;
use mttx_api_backend::sso::BINDING_COOKIE;
use mttx_client::Context;
use mttx_domain::EntropyRng;
use mttx_services_sdk::Allowance;
use mttx_testkit::{DeviceKey, EnrollmentStart};

/// The public URL the replicas answer for. DPoP proofs name it.
pub const PUBLIC_URL: &str = "http://mattrax.test";
pub(crate) const PUBLIC_HOST: &str = "mattrax.test";
const CLI_CREDENTIALS: &str = "/home/sim/.config/mattrax/credentials.json";

/// Entropy for keys that are never used to sign.
struct FixedEntropy;

impl Entropy for FixedEntropy {
    fn fill_bytes(&self, dst: &mut [u8]) {
        dst.fill(1);
    }
}
const CRYPTO_KEY: [u8; 32] = [7; 32];
/// The home tenant's administrator, who is none of the actors.
const HOME_ADMIN: &str = "operator@example.test";
pub(crate) const TENANT_NAME: &str = "Acme";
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

/// The longest single clock advance: two days, past every session lifetime.
pub const MAX_ADVANCE: u64 = 2 * 24 * 3600;

/// What a step did. A step whose names point at nothing is skipped, which
/// keeps shrunk traces valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Applied,
    Skipped,
}

/// A property that failed, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub property: &'static str,
    pub step: Option<usize>,
    pub detail: String,
}

impl Failure {
    pub(crate) fn new(property: &'static str, detail: impl Into<String>) -> Self {
        Self {
            property,
            step: None,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.step {
            Some(step) => write!(
                f,
                "{} failed at step {step}: {}",
                self.property, self.detail
            ),
            None => write!(f, "{} failed: {}", self.property, self.detail),
        }
    }
}

/// The world's own record of what each tenant should look like.
#[derive(Clone, Debug)]
pub(crate) struct TenantModel {
    pub id: String,
    /// The actor its genesis made administrator. Every generated
    /// configuration keeps them one.
    pub creator: Actor,
    /// Whose creation grant created it, as the server must record.
    pub created_by: CreatedBy,
    pub deployments: Vec<DeploymentModel>,
    pub active: Option<u32>,
    pub devices: Vec<DeviceModel>,
    /// When the tenant was soft-deleted, in Unix seconds.
    pub deleted_at: Option<i64>,
    /// Whether a purge removed it for good.
    pub purged: bool,
    /// Whether it holds `example.test` as its domain.
    pub domain: bool,
}

impl TenantModel {
    /// A tenant whose genesis grants `creator` administrator, created with a
    /// grant from `created_by`.
    pub fn genesis(id: String, creator: Actor, created_by: CreatedBy) -> Self {
        Self {
            id,
            creator,
            created_by,
            deployments: vec![DeploymentModel {
                version: 1,
                access: BTreeMap::from([(creator, Role::Administrator)]),
                android: false,
                max_devices: None,
                extras: Extras::default(),
            }],
            active: Some(1),
            devices: Vec::new(),
            deleted_at: None,
            purged: false,
            domain: false,
        }
    }

    /// Whether the tenant is live: neither deleted nor purged.
    pub fn live(&self) -> bool {
        self.deleted_at.is_none() && !self.purged
    }

    /// How many of the tenant's devices run on `platform`.
    pub fn platform_count(&self, platform: DevicePlatform) -> usize {
        self.devices
            .iter()
            .filter(|device| device.kind() == platform)
            .count()
    }

    /// The index in `devices` of the `device`th device on `platform`, counting
    /// modulo how many there are, or `None` when there are none.
    pub fn device_index(&self, platform: DevicePlatform, device: usize) -> Option<usize> {
        let indices: Vec<usize> = self
            .devices
            .iter()
            .enumerate()
            .filter(|(_, model)| model.kind() == platform)
            .map(|(index, _)| index)
            .collect();
        (!indices.is_empty()).then(|| indices[device % indices.len()])
    }
}

#[derive(Clone, Debug)]
pub(crate) struct DeploymentModel {
    pub version: u32,
    pub access: BTreeMap<Actor, Role>,
    /// Whether the configuration turns on Android enrollment. Genesis doesn't.
    pub android: bool,
    pub max_devices: Option<u32>,
    pub extras: Extras,
}

/// A device as the server holds it, and as the simulated client lives it.
#[derive(Clone, Debug)]
pub(crate) struct DeviceModel {
    /// The server's row. A device holding only the certificate its maker built
    /// in has none.
    pub server: Option<ServerDevice>,
    /// The client's own facts, which differ by platform.
    pub platform: Platform,
    /// Actions queued for it, by the server's ID, and where each is.
    pub actions: Vec<ActionModel>,
}

/// The server's row for a device.
#[derive(Clone, Debug)]
pub(crate) struct ServerDevice {
    pub id: String,
    pub state: DeviceState,
    /// The approver it's recorded against, or `None` for a shared device.
    pub user: Option<Actor>,
    /// Whether the server holds a last check-in time for it.
    pub checked_in: bool,
}

/// What the simulated client holds, by platform.
#[derive(Clone, Debug)]
pub(crate) enum Platform {
    Android(AndroidDevice),
    Apple(crate::apple::AppleDevice),
}

/// An Android device's client-side state.
#[derive(Clone, Debug)]
pub(crate) struct AndroidDevice {
    pub key: DeviceKey,
    pub enrolled: EnrollmentCompleteResponse,
    /// The last envelope sequence number the device used.
    pub sequence: u64,
    /// Acknowledgements the device sends with its next sync.
    pub acks: Vec<android_dm_protocol::CommandAck>,
    /// How many times the device executed each command, by ID.
    pub executed: BTreeMap<String, u32>,
    /// The agent crashed after its completion committed and abandoned the
    /// enrollment, deleting its key: the server keeps a device nobody drives.
    pub abandoned: bool,
}

/// An action queued on a device.
#[derive(Clone, Debug)]
pub(crate) struct ActionModel {
    pub id: String,
    pub kind: DeviceActionKind,
    pub state: CommandState,
}

impl ActionModel {
    /// Neither completed, failed nor cancelled.
    pub(crate) fn pending(&self) -> bool {
        !self.state.is_terminal()
    }
}

impl DeviceModel {
    /// The platform this device runs on.
    pub(crate) fn kind(&self) -> DevicePlatform {
        match self.platform {
            Platform::Android(_) => DevicePlatform::Android,
            Platform::Apple(_) => DevicePlatform::Apple,
        }
    }

    /// The server's lifecycle state, or `None` without a row.
    pub(crate) fn state(&self) -> Option<DeviceState> {
        self.server.as_ref().map(|server| server.state)
    }

    /// The server's row, if it has one.
    pub(crate) fn server(&self) -> Option<&ServerDevice> {
        self.server.as_ref()
    }

    /// The server's row, if it has one, for changing.
    pub(crate) fn server_mut(&mut self) -> Option<&mut ServerDevice> {
        self.server.as_mut()
    }

    /// Whether the server holds the device as unenrolled: it left management.
    pub(crate) fn unenrolled(&self) -> bool {
        self.state() == Some(DeviceState::Unenrolled)
    }

    /// Whether the device counts toward its tenant's device limit. Android
    /// devices count while enrolled or unenrolling, as the depot counts them.
    pub(crate) fn counted(&self) -> bool {
        match (self.kind(), self.state()) {
            (_, None) => false,
            (DevicePlatform::Android, Some(state)) => {
                matches!(state, DeviceState::Enrolled | DeviceState::Unenrolling)
            }
            (DevicePlatform::Apple, Some(state)) => state.is_active(),
        }
    }

    /// The device's Android client state. Panics on an Apple device.
    pub(crate) fn android(&self) -> &AndroidDevice {
        match &self.platform {
            Platform::Android(android) => android,
            Platform::Apple(_) => panic!("an Apple device was read as Android"),
        }
    }

    /// The device's Android client state, for changing. Panics on an Apple device.
    pub(crate) fn android_mut(&mut self) -> &mut AndroidDevice {
        match &mut self.platform {
            Platform::Android(android) => android,
            Platform::Apple(_) => panic!("an Apple device was changed as Android"),
        }
    }

    /// The device's Apple client state. Panics on an Android device.
    pub(crate) fn apple(&self) -> &crate::apple::AppleDevice {
        match &self.platform {
            Platform::Apple(apple) => apple,
            Platform::Android(_) => panic!("an Android device was read as Apple"),
        }
    }

    /// The device's Apple client state, for changing. Panics on an Android device.
    pub(crate) fn apple_mut(&mut self) -> &mut crate::apple::AppleDevice {
        match &mut self.platform {
            Platform::Apple(apple) => apple,
            Platform::Android(_) => panic!("an Android device was changed as Apple"),
        }
    }

    /// How many times the device carried out each command, by command ID.
    pub(crate) fn executions(&self) -> &BTreeMap<String, u32> {
        match &self.platform {
            Platform::Android(android) => &android.executed,
            Platform::Apple(apple) => &apple.executions,
        }
    }
}

impl TenantModel {
    /// The deployment that's active, if any.
    pub fn active_deployment(&self) -> Option<&DeploymentModel> {
        self.deployment(self.active?)
    }

    /// The access the active configuration grants, if there is one.
    pub fn active_access(&self) -> Option<&BTreeMap<Actor, Role>> {
        self.deployment(self.active?)
            .map(|deployment| &deployment.access)
    }

    pub fn deployment(&self, version: u32) -> Option<&DeploymentModel> {
        self.deployments
            .iter()
            .find(|deployment| deployment.version == version)
    }
}

/// The authentication a request carries.
pub(crate) enum Auth<'a> {
    /// A session bearer token with a DPoP proof.
    Bearer(&'a Credential),
    /// A browser's session cookie, sent with an `Origin` header.
    Cookie(&'a Credential, &'a str),
}

/// A response: its status and its JSON body (or `null` when it isn't JSON).
pub(crate) struct Reply {
    pub status: u16,
    pub headers: http::HeaderMap,
    pub body: Value,
}

impl Reply {
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    /// The value of the cookie `name` this response sets.
    pub(crate) fn cookie(&self, name: &str) -> Option<String> {
        self.headers
            .get_all(http::header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find_map(|value| {
                let (pair, _) = value.split_once(';').unwrap_or((value, ""));
                let (key, value) = pair.split_once('=')?;
                (key == name && !value.is_empty()).then(|| value.to_owned())
            })
    }
}

pub(crate) struct Replica {
    pub state: Arc<ApiState>,
    pub router: Arc<ruse::Router>,
    /// Whether this replica runs with Cloud Services on.
    pub services: bool,
    /// The replica's connection to Cloud Services, as `mattrax serve` runs
    /// it. It returns at once with Cloud Services off.
    pub connection: tokio::task::JoinHandle<()>,
}

impl Replica {
    pub(crate) fn new(state: Arc<ApiState>, services: bool) -> Self {
        let router = Arc::new(app_router(&state));
        #[expect(
            clippy::disallowed_methods,
            reason = "the connection runs for the replica's life on the trial's runtime, as mattrax serve runs it; the world settles it after every step and aborts it with the replica"
        )]
        let connection = tokio::spawn(mttx_api_backend::services::run(Arc::clone(&state)));
        Self {
            state,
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

/// How a world's server uses Cloud Services, chosen from the seed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServicesMode {
    /// `MATTRAX_SERVICES=off`.
    Off,
    /// A self-hosted server connected to Cloud Services.
    SelfHosted,
    /// Mattrax Cloud: Cloud Services lists the server's key as hosted.
    Cloud,
}

/// The provider the people sign in through. There is no server-level
/// provider: a tenant's own OIDC provider, or the built-in `mattrax`, which
/// needs Cloud Services.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    /// Each tenant's own OIDC provider, `sso`, on the world's IdP. Every
    /// tenant names the same identity, so one session serves them all.
    Tenant,
    /// Mattrax SSO, the built-in `mattrax` provider on Cloud Services.
    Mattrax,
}

/// The environment a world starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldConfig {
    pub services: ServicesMode,
    pub provider: Provider,
}

impl Default for WorldConfig {
    fn default() -> Self {
        Self {
            services: ServicesMode::Off,
            provider: Provider::Tenant,
        }
    }
}

impl WorldConfig {
    /// Most seeds keep Cloud Services off, which exercises the most flows; the
    /// rest cover a self-hosted server, Mattrax SSO and Mattrax Cloud.
    pub fn from_seed(seed: u64) -> Self {
        match crate::seams::splitmix(seed ^ 0x5EED_C0DE) % 8 {
            0..=3 => Self::default(),
            4 | 5 => Self {
                services: ServicesMode::SelfHosted,
                provider: Provider::Tenant,
            },
            6 => Self {
                services: ServicesMode::SelfHosted,
                provider: Provider::Mattrax,
            },
            _ => Self {
                services: ServicesMode::Cloud,
                provider: Provider::Mattrax,
            },
        }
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
enum CliSession {
    /// From the server's device sign-in: the IdP grant behind it, and the
    /// tenant whose provider it came through (`None` for `mattrax`).
    SignedIn {
        refresh: String,
        tenant: Option<String>,
    },
}

/// One person's CLI: its credentials file, the session it holds and whether
/// it's signed in to the Mattrax account.
struct CliModel {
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
        .map(|credential| (credential.provider.clone(), credential.token.clone()))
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

/// The routes the server mounts, as `mattrax serve` mounts them.
fn app_router(state: &Arc<ApiState>) -> ruse::Router {
    let mut router = ruse::Router::new()
        .nest("/api/v1", mttx_api_backend::router(Arc::clone(state)))
        .merge(mttx_api_backend::root_auth_router(Arc::clone(state)));
    for endpoint in apple_device::routes(Arc::clone(state)) {
        router = router.with(endpoint);
    }
    router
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
    ) -> Result<Arc<ApiState>, Failure> {
        let seams = Seams {
            clock: Arc::clone(&self.clock),
            entropy: Arc::clone(&self.entropy),
            egress: Arc::new(crate::net::ReplicaNet {
                net: Arc::clone(&self.net),
                replica,
            }) as Arc<dyn mttx_egress::Egress>,
            spawner: Arc::clone(&self.background) as Arc<dyn mttx_api_backend::state::Spawner>,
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
        let mut state = ApiState::new(
            &settings,
            Arc::clone(&self.storage),
            Arc::clone(&self.depot),
            SecretCrypto::new(CRYPTO_KEY, Arc::clone(&self.entropy)),
            seams,
        )
        .await
        .map_err(|error| Failure::new("setup", error))?;
        crate::apple::trust_device_ca(&mut state)?;
        Ok(state)
    }
}

/// One trial's world.
pub struct World {
    pub(crate) shared: Shared,
    pub(crate) replicas: Vec<Replica>,
    /// Each actor's sessions that haven't ended. Some may be unusable for now:
    /// stale while the IdP is down.
    pub(crate) actors: BTreeMap<Actor, Vec<Session>>,
    /// Sessions that were signed out. None of them may ever work again.
    pub(crate) signed_out: Vec<(Actor, Credential)>,
    /// Sessions the server ended on its own: too old, or refused by the IdP.
    pub(crate) ended: Vec<(Actor, Credential)>,
    /// Every secret ever issued. No response may contain one.
    pub(crate) secrets: Vec<String>,
    pub(crate) tenants: Vec<TenantModel>,
    /// In worlds whose people sign in through a tenant provider, the tenant
    /// their sessions come from. No action touches it, and no actor has
    /// access to it, as a tenant another team runs on the same server.
    pub(crate) home: Option<TenantId>,
    /// The replicas' routers, as the CLI's network sees them.
    pub(crate) routers: Arc<Routers>,
    clis: BTreeMap<Actor, CliModel>,
    pub(crate) coverage: BTreeSet<&'static str>,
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
    /// Interleaves concurrent steps and records the picks.
    pub(crate) sched: Sched,
    /// The depot, typed, for reading rows the traits don't expose.
    pub(crate) sqlite: Arc<Depot>,
    /// Every transition a machine built, and whether its table allows it.
    pub(crate) observed: std::rc::Rc<std::cell::RefCell<Vec<mttx_machine::observe::Observed>>>,
    _observer: mttx_machine::observe::Installed,
    /// The DNS resolver the server verifies domains with.
    pub(crate) dns: Arc<crate::lifecycle::Dns>,
    pub(crate) services: crate::services::ServicesWorld,
    pub(crate) apple: crate::apple::AppleWorld,
    pub(crate) ci: crate::ci::CiWorld,
    pub(crate) saml: crate::saml::SamlWorld,
}

/// Cloud Services' base URL in every world.
pub const SERVICES_URL: &str = "https://services.test";
/// Cloud Services' host.
pub const SERVICES_HOST: &str = "services.test";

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
        let sqlite = Arc::new(
            Depot::connect_sqlite_same_thread_gated(
                "sqlite::memory:",
                Arc::clone(&clock),
                Arc::clone(&gate) as Arc<dyn mttx_sql::sqlite::CommitGate>,
            )
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?,
        );
        let depot: Arc<Depot> = Arc::clone(&sqlite);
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
            storage: Arc::new(MemStorage::default()),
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
            let replica = Replica::new(shared.state(index, services_on).await?, services_on);
            routers.set(index, Arc::clone(&replica.router));
            built.push(replica);
        }
        let mut world = Self {
            shared,
            replicas: built,
            actors: BTreeMap::new(),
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
            sqlite,
            observed,
            _observer: observer,
            dns,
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
        let id = self.replicas[0].state.new_id::<TenantId>();
        let mut config = json!({ "tenant": {
            "id": id,
            "name": "Home",
            "access": [{ "provider": idp::PROVIDER_ID, "email": HOME_ADMIN, "role": Role::Administrator.name() }],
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
        self.home = Some(id);
        Ok(())
    }

    /// The identity key of the people's provider, as sessions record it.
    pub(crate) fn people_identity(&self) -> String {
        match self.config().provider {
            Provider::Tenant => mttx_config_schema::oidc_identity(idp::ISSUER, idp::CLIENT_ID),
            Provider::Mattrax => self
                .replicas
                .iter()
                .find_map(|replica| replica.state.mattrax_identity())
                .unwrap_or_default(),
        }
    }

    /// The provider ID access entries for the people name.
    pub(crate) fn people_provider(&self) -> &'static str {
        match self.config().provider {
            Provider::Tenant => idp::PROVIDER_ID,
            Provider::Mattrax => mttx_config_schema::MATTRAX_PROVIDER,
        }
    }

    /// The body of `POST /auth/sso/start` through the people's provider:
    /// `mattrax`, or the `sso` provider of `tenant` (the home tenant when none
    /// is given).
    pub(crate) fn sso_start_body(&self, tenant: Option<&str>, approval: Option<&str>) -> Value {
        let mut body = match (
            self.config().provider,
            tenant.or(self.home.as_ref().map(TenantId::as_str)),
        ) {
            (Provider::Tenant, Some(tenant)) => json!({
                "provider": idp::PROVIDER_ID,
                "tenant": tenant,
                "return_to": "/",
            }),
            _ => json!({ "provider": mttx_config_schema::MATTRAX_PROVIDER, "return_to": "/" }),
        };
        if let Some(approval) = approval {
            body["approval"] = json!(approval);
        }
        body
    }

    /// The environment this world was built with.
    pub fn config(&self) -> WorldConfig {
        self.shared.config
    }

    /// The requirements this world has reached so far, such as `cross-site-refused`.
    pub fn coverage(&self) -> &BTreeSet<&'static str> {
        &self.coverage
    }

    /// Whether any replica has seen every `coverage` label the trial needs.
    pub fn replicas(&self) -> usize {
        self.replicas.len()
    }

    /// Signs `actor` in at the IdP and creates a DPoP-bound session holding the
    /// IdP's refresh token, as the CLI's device flow does.
    pub(crate) async fn sign_in(&mut self, actor: Actor) -> Result<Outcome, Failure> {
        let Some(refresh) = self.shared.idp.sign_in(&actor.email()) else {
            self.coverage.insert("idp-refused-sign-in");
            return Ok(Outcome::Skipped);
        };
        let key = DpopKey::generate_from(&*self.shared.entropy);
        let email = Email::parse(actor.email())
            .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
        let state = Arc::clone(&self.replicas[0].state);
        let claims =
            json!({ "sub": email.as_str(), "email": email.as_str(), "email_verified": true });
        let identity =
            sessions::identity_from_claims(&self.people_identity(), email.as_str(), &claims);
        let origin = match &self.home {
            Some(home) => Origin::Tenant(home.clone(), idp::PROVIDER_ID.to_owned()),
            None => Origin::Mattrax,
        };
        let sealed = state
            .crypto
            .encrypt_string(sessions::SECRET_PURPOSE, &refresh)
            .map_err(|error| Failure::new("sign-in", format!("{error:?}")))?;
        let secret = sessions::create(
            &state,
            &sessions::SignIn {
                identity,
                origin,
                idp_refresh_token: Some(sealed),
            },
            Some(key.thumbprint()),
        )
        .await
        .map_err(|error| Failure::new("sign-in", format!("{error:?}")))?;
        self.secrets.push(secret.clone());
        self.secrets.push(refresh.clone());
        self.actors.entry(actor).or_default().push(Session {
            credential: Credential { secret, key },
            refresh,
        });
        Ok(Outcome::Applied)
    }

    pub(crate) fn now_unix(&self) -> i64 {
        self.shared
            .clock
            .now()
            .to_offset_date_time()
            .unix_timestamp()
    }

    /// Seconds since the IdP last vouched for this session's claims, which is
    /// when the server last checked them.
    pub(crate) fn age(&self, session: &Session) -> i64 {
        self.now_unix()
            - self
                .shared
                .idp
                .confirmed_at(&session.refresh)
                .unwrap_or(i64::MIN / 2)
    }

    /// Whether the server accepts this session now on every replica: young enough,
    /// and either fresh or refreshable at an IdP that still knows the user.
    pub(crate) fn usable(&self, actor: Actor, session: &Session) -> bool {
        let age = self.age(session);
        age <= MAX_SESSION_AGE
            && !self.refreshing(session)
            && (!self.needs_refresh(session)
                || (!self.idp_down_anywhere() && self.shared.idp.is_active(&actor.email())))
    }

    /// Whether `replica` can't reach the people's IdP: it is down, or the people sign
    /// in through Mattrax SSO and the replica hasn't had its client secret from Cloud
    /// Services' `hello` since it started.
    pub(crate) fn idp_down_for(&self, replica: usize) -> bool {
        self.shared.idp.is_down()
            || (self.config().provider == Provider::Mattrax
                && self.replicas[self.replica(replica)]
                    .state
                    .services
                    .client_secret()
                    .is_none())
    }

    /// Whether some replica can't reach the people's IdP.
    pub(crate) fn idp_down_anywhere(&self) -> bool {
        (0..self.replicas.len()).any(|replica| self.idp_down_for(replica))
    }

    /// Whether the server will refresh this session's claims on its next
    /// request: the IdP confirmed them too long ago, or the server never
    /// stored a confirmation the IdP gave, because the request crashed.
    pub(crate) fn needs_refresh(&self, session: &Session) -> bool {
        self.age(session) > REFRESH_AFTER || self.due.contains(&Self::secret_hash(session))
    }

    fn secret_hash(session: &Session) -> String {
        sessions::session_key(&session.credential.secret)
    }

    /// Whether another request holds the claim to refresh this session's
    /// claims, as last read from the depot. While it does and the claims are
    /// due, the server answers `503 session-refreshing`.
    pub(crate) fn refreshing(&self, session: &Session) -> bool {
        self.refresh_claims.contains(&Self::secret_hash(session))
    }

    /// Reads which sessions' claims the server holds as due for a refresh,
    /// and which of those another request has claimed to refresh.
    pub(crate) async fn load_refresh_claims(&mut self) -> Result<(), Failure> {
        let now = self.shared.clock.now();
        let rows: Vec<(String, Vec<u8>)> = mttx_sql::query(
            "SELECT `key`, value FROM ephemeral_values WHERE kind = 'session' AND expires_at > ?",
        )
        .bind(now.to_sql_text())
        .fetch_all(self.sqlite.pool())
        .await
        .map_err(|error| Failure::new("setup", error.to_string()))?;
        let stale_before = now.add_seconds(-REFRESH_AFTER);
        let mut due = BTreeSet::new();
        let mut refreshing = BTreeSet::new();
        for (key, value) in rows {
            let session: sessions::StoredSession = serde_json::from_slice(&value)
                .map_err(|error| Failure::new("setup", error.to_string()))?;
            if session.claims_checked_at < stale_before {
                if session.refreshing_until.is_some_and(|until| until > now) {
                    refreshing.insert(key.clone());
                }
                due.insert(key);
            }
        }
        self.refresh_claims = refreshing;
        self.due = due;
        Ok(())
    }

    pub(crate) fn replica(&self, index: usize) -> usize {
        index % self.replicas.len()
    }

    /// The actor's sessions the server accepts right now.
    pub(crate) fn credentials(&self, actor: Actor) -> Vec<&Credential> {
        self.actors
            .get(&actor)
            .into_iter()
            .flatten()
            .filter(|session| self.usable(actor, session))
            .map(|session| &session.credential)
            .collect()
    }

    pub(crate) fn first_credential(&self, actor: Actor) -> Option<&Credential> {
        self.credentials(actor).into_iter().next()
    }

    pub(crate) fn tenant(&self, index: usize) -> Option<usize> {
        (index < self.tenants.len()).then_some(index)
    }

    pub(crate) fn role_of(&self, actor: Actor, tenant: usize) -> Option<Role> {
        if !self.tenants[tenant].live() {
            return None;
        }
        self.tenants[tenant]
            .active_access()
            .and_then(|access| access.get(&actor))
            .copied()
    }

    /// The tenants that `actor` should see: those whose active configuration names them.
    pub(crate) fn visible(&self, actor: Actor) -> BTreeSet<String> {
        self.tenants
            .iter()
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
        self.shared
            .clock
            .now()
            .to_offset_date_time()
            .unix_timestamp()
    }

    pub(crate) fn jti(&self) -> String {
        mttx_domain::new_ulid(&*self.shared.clock, &*self.shared.entropy).to_string()
    }

    /// Sends one request to `replica`. Fails the trial on a 5xx or on any
    /// response that contains a session secret.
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
            TestRequest::new(&*self.replicas[replica].router, method.clone(), path);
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
        self.finish(&label, request).await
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
            TestRequest::new(&*self.replicas[replica].router, method, path);
        for (name, value) in headers {
            request = request.header(name, value.clone());
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        self.finish(&label, request).await
    }

    /// Sends `request` and judges the response: no 5xx without an injected
    /// outage, and no secret the world issued echoed back.
    pub(crate) async fn finish(
        &self,
        label: &str,
        request: TestRequest<'_>,
    ) -> Result<Reply, Failure> {
        let response = request.send().await;
        let text = response.text();
        let status = response.status.as_u16();
        let code = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|body| body.get("code").and_then(Value::as_str).map(str::to_owned));
        let outage = (status == 502 || status == 503)
            && (self.outage
                || (self.idp_down_anywhere() && code.as_deref() == Some("idp-unavailable")));
        let ungreeted = self.replicas.iter().any(|replica| {
            replica.state.services_enabled() && replica.state.services.client_secret().is_none()
        });
        let outage = outage
            || ((self.services.unverifiable() || ungreeted)
                && status == 503
                && text.contains("\"services-unavailable\""))
            || (status == 503 && code.as_deref() == Some("session-refreshing"));
        if status >= 500 && !outage {
            return Err(Failure::new(
                "no-5xx",
                format!("{label} returned {status}: {text}"),
            ));
        }
        for secret in &self.secrets {
            if text.contains(secret.as_str()) {
                return Err(Failure::new(
                    "no-secret-echo",
                    format!("{label} echoed a session secret"),
                ));
            }
        }
        Ok(Reply {
            status,
            headers: response.headers.clone(),
            body: serde_json::from_str(&text).unwrap_or(Value::Null),
        })
    }

    /// A browser signs in through the people's provider, from `tenant`'s
    /// sign-in page when given, to decide `approval`, and approves it with
    /// `user_code`, after a wrong code first when `wrong_code_first`. Returns
    /// `None` when the IdP refused the sign-in.
    #[expect(
        clippy::too_many_arguments,
        reason = "each argument is a separate choice of the flow being judged"
    )]
    pub(crate) async fn browser_approve(
        &self,
        replica: usize,
        actor: Actor,
        tenant: Option<&str>,
        approval: &str,
        user_code: &str,
        device_user: Option<&str>,
        wrong_code_first: bool,
    ) -> Result<Option<Reply>, Failure> {
        let origin = ("origin", PUBLIC_URL.to_owned());
        let start = self
            .browser(
                replica,
                Method::POST,
                "/auth/sso/start",
                std::slice::from_ref(&origin),
                Some(self.sso_start_body(tenant, Some(approval))),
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
        let Some(code) = self.shared.idp.authorize(&actor.email(), &nonce) else {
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
        let Some(approval_cookie) = callback.cookie(APPROVAL_COOKIE) else {
            if (400..500).contains(&callback.status) {
                return Ok(Some(callback));
            }
            return Err(Failure::new(
                "sign-in",
                format!(
                    "the callback returned {} {} without an approval cookie",
                    callback.status, callback.body
                ),
            ));
        };
        let headers = [
            origin,
            ("cookie", format!("{APPROVAL_COOKIE}={approval_cookie}")),
        ];
        let path = format!("/api/v1/auth/approvals/{approval}");
        let decide = |code: String| {
            let mut body = json!({ "decision": "approve", "user_code": code });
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
            if approved(&wrong) {
                return Err(Failure::new(
                    "single-use",
                    format!("a wrong code approved {approval}: {}", wrong.body),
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
        if wrong_code_first && approved(&decided) {
            return Err(Failure::new(
                "single-use",
                format!("approval {approval} was approved after a wrong code denied it"),
            ));
        }
        if approved(&decided) {
            let again = self
                .browser(
                    replica,
                    Method::POST,
                    &path,
                    &headers,
                    Some(decide(user_code.to_owned())),
                )
                .await?;
            if approved(&again) {
                return Err(Failure::new(
                    "single-use",
                    format!("approval {approval} was approved twice"),
                ));
            }
        }
        Ok(Some(decided))
    }

    pub(crate) fn cli_context(&self, actor: Actor, replica: usize) -> Context {
        let files = self
            .clis
            .get(&actor)
            .map(|cli| Arc::clone(&cli.files))
            .unwrap_or_else(|| Arc::new(MemFiles::new(Arc::clone(&self.shared.clock))));
        let services_on = self.config().services != ServicesMode::Off;
        Context {
            clock: Arc::clone(&self.shared.clock),
            entropy: Arc::clone(&self.shared.entropy),
            egress: Arc::new(ReplicaEgress {
                routers: Arc::clone(&self.routers),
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
        let clock = Arc::clone(&self.shared.clock);
        self.clis.entry(actor).or_insert_with(|| CliModel {
            files: Arc::new(MemFiles::new(clock)),
            session: None,
            account: false,
        })
    }

    /// Whether the actor's CLI holds a session through the people's provider
    /// that the server accepts now.
    pub(crate) fn cli_session_usable(&self, actor: Actor) -> bool {
        match self.clis.get(&actor).and_then(|cli| cli.session.clone()) {
            Some(CliSession::SignedIn { refresh, tenant }) => {
                let session = Session {
                    credential: Credential {
                        secret: String::new(),
                        key: DpopKey::generate_from(&FixedEntropy),
                    },
                    refresh,
                };
                self.usable(actor, &session)
                    && tenant.is_none_or(|tenant| {
                        self.tenants
                            .iter()
                            .any(|model| model.id == tenant && model.live())
                    })
            }
            None => false,
        }
    }

    /// Whether the actor's CLI is signed in to the Mattrax account.
    pub(crate) fn cli_account(&self, actor: Actor) -> bool {
        self.clis.get(&actor).is_some_and(|cli| cli.account)
    }

    /// Whether the actor's CLI holds a device-flow session another request is
    /// refreshing, which answers `503` until it's done.
    fn cli_refreshing(&self, actor: Actor) -> bool {
        match self.clis.get(&actor).and_then(|cli| cli.session.clone()) {
            Some(CliSession::SignedIn { refresh, .. }) => self.refreshing(&Session {
                credential: Credential {
                    secret: String::new(),
                    key: DpopKey::generate_from(&FixedEntropy),
                },
                refresh,
            }),
            _ => false,
        }
    }

    /// Whether anything outside the server would make a CLI step fail: an
    /// outage, or an IdP that no longer knows the actor.
    fn cli_disturbed(&self, actor: Actor) -> bool {
        self.idp_down_anywhere()
            || self.services.is_down()
            || !self.shared.idp.is_active(&actor.email())
            || self.cli_refreshing(actor)
    }

    /// Fails the step if the CLI saw a server error that no outage explains.
    pub(crate) fn cli_errors(&self) -> Result<(), Failure> {
        let errors = self.routers.take_errors();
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
    /// sign in through a tenant provider, approved in a browser.
    async fn cli_sign_in(
        &mut self,
        actor: Actor,
        replica: usize,
        wrong_code: bool,
        account: bool,
    ) -> Result<Outcome, Failure> {
        if account {
            return self.cli_account_sign_in(actor, wrong_code).await;
        }
        if self.cli_session_usable(actor) {
            return Ok(Outcome::Skipped);
        }
        let tenant = match self.config().provider {
            Provider::Tenant => match self.visible(actor).into_iter().next() {
                Some(tenant) => Some(tenant),
                None => return Ok(Outcome::Skipped),
            },
            Provider::Mattrax => None,
        };
        let tenant_id = tenant
            .as_deref()
            .map(TenantId::parse)
            .transpose()
            .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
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
                let Ok((user_code, approve_url)) = receiver.await else {
                    return Ok(None);
                };
                let approval = approve_url
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                self.browser_approve(
                    replica,
                    actor,
                    tenant.as_deref(),
                    &approval,
                    &user_code,
                    None,
                    wrong_code,
                )
                .await
            };
            tokio::pin!(browser);
            let mut finished = None;
            let approved = std::future::poll_fn(|cx| {
                if finished.is_none()
                    && let std::task::Poll::Ready(signed) = cli.as_mut().poll(cx)
                {
                    finished = Some(signed);
                }
                browser.as_mut().poll(cx)
            })
            .await;
            let decided = matches!(&approved, Ok(Some(_)));
            let signed = match finished {
                Some(signed) => Some(signed),
                None if decided => Some(cli.await),
                None => None,
            };
            (approved, signed)
        };
        self.cli_errors()?;
        let Some(reply) = decision? else {
            self.coverage.insert("cli-sign-in-refused");
            return Ok(Outcome::Applied);
        };
        let signed = signed.ok_or_else(|| {
            Failure::new(
                "cli-sign-in",
                "the approval was decided but the CLI never finished",
            )
        })?;
        if wrong_code {
            if signed.is_ok() {
                return Err(Failure::new(
                    "single-use",
                    "the CLI signed in after a wrong code denied its approval",
                ));
            }
            judge_replacement(&before, &stored_sessions(&context)?, None)?;
            self.coverage.insert("wrong-code");
            return Ok(Outcome::Applied);
        }
        if !approved(&reply) {
            return Err(Failure::new(
                "approval",
                format!("approving the CLI returned {} {}", reply.status, reply.body),
            ));
        }
        let credential = signed.map_err(|error| Failure::new("cli-sign-in", error.to_string()))?;
        if credential.email.as_deref() != Some(actor.email().as_str())
            || credential.provider != self.people_identity()
        {
            return Err(Failure::new(
                "cli-identity",
                format!(
                    "{actor:?} signed in to the CLI as {:?} through {}",
                    credential.email, credential.provider
                ),
            ));
        }
        judge_replacement(
            &before,
            &stored_sessions(&context)?,
            Some((&credential.provider, &credential.token)),
        )?;
        let refresh = self
            .shared
            .idp
            .latest_grant(&actor.email())
            .ok_or_else(|| Failure::new("cli-sign-in", "the IdP granted nothing"))?;
        self.secrets.push(credential.token.clone());
        self.secrets.push(refresh.clone());
        self.cli(actor).session = Some(CliSession::SignedIn { refresh, tenant });
        self.coverage.insert("cli-sign-in");
        Ok(Outcome::Applied)
    }

    /// `mttx auth login` with no server: the Mattrax account's device sign-in
    /// on Cloud Services, approved on mattrax.app, or denied there after a
    /// wrong code. No server session changes.
    async fn cli_account_sign_in(
        &mut self,
        actor: Actor,
        wrong_code: bool,
    ) -> Result<Outcome, Failure> {
        if self.config().services == ServicesMode::Off
            || self.cli_account(actor)
            || self.services.is_down()
            || !self.services.fake.account_active(&actor.email())
        {
            return Ok(Outcome::Skipped);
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
                fake.decide_device(&user_code, &actor.email(), !wrong_code);
            }
        };
        let (signed, ()) = tokio::join!(cli, browser);
        let after = stored_sessions(&context)?;
        judge_replacement(&before, &after, None)?;
        if wrong_code {
            if signed.is_ok() {
                return Err(Failure::new(
                    "single-use",
                    "the CLI signed in to the Mattrax account after the approval was denied",
                ));
            }
            self.coverage.insert("cli-account-denied");
            return Ok(Outcome::Applied);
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
        self.secrets.push(stored.token.clone());
        self.cli(actor).account = true;
        self.coverage.insert("cli-account-sign-in");
        Ok(Outcome::Applied)
    }

    /// `mttx tenants list`: the CLI lists exactly the tenants the active
    /// configurations grant the actor through what it holds. With the account,
    /// `mattrax` is listed through a fresh ID token rather than a stored session.
    async fn cli_list_tenants(&mut self, actor: Actor, replica: usize) -> Result<Outcome, Failure> {
        let Some(cli) = self.clis.get(&actor) else {
            return Ok(Outcome::Skipped);
        };
        let (session, account) = (cli.session.clone(), cli.account);
        if (session.is_none() && !account) || self.cli_disturbed(actor) {
            return Ok(Outcome::Skipped);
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
        let expected = if sees {
            self.visible(actor)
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
            self.coverage.insert("cli-account-token");
        }
        self.coverage.insert("cli-list");
        Ok(Outcome::Applied)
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
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        if !self.tenants[tenant].live() || self.cli_disturbed(actor) {
            return Ok(Outcome::Skipped);
        }
        let id = self.tenants[tenant].id.clone();
        let tenant_id =
            TenantId::parse(&id).map_err(|error| Failure::new("setup", format!("{error:?}")))?;
        self.cli(actor);
        let context = self.cli_context(actor, replica);
        let offered = mttx_client::Client::new(PUBLIC_URL, context.clone())
            .auth_providers(Some(&tenant_id))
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
        let chosen = mttx_client::select::tenant_client(&context, PUBLIC_URL, &tenant_id).await;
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
                self.coverage.insert("cli-sign-in-needed");
                return Ok(Outcome::Applied);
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
            .map(|credential| credential.provider.clone())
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
            self.coverage.insert("cli-account-token");
        }
        let mut renewed = false;
        let shown = match client.get_tenant(&tenant_id).await {
            Err(error) if error.is_session_expired() => {
                match mttx_client::select::renew(&context, &client)
                    .await
                    .map_err(|error| Failure::new("cli", format!("renewing: {error}")))?
                {
                    Some(again) => {
                        renewed = true;
                        again.get_tenant(&tenant_id).await
                    }
                    None => Err(error),
                }
            }
            other => other,
        };
        self.cli_errors()?;
        let mattrax = self.config().provider == Provider::Mattrax;
        if renewed {
            if !(mattrax && account) {
                return Err(Failure::new(
                    "cli-renew",
                    format!("the CLI renewed through a Mattrax account it doesn't hold for {id}"),
                ));
            }
            self.coverage.insert("cli-account-renewed");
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
        self.coverage.insert("cli-tenant-credential");
        Ok(Outcome::Applied)
    }

    /// `mttx auth logout`: every server session ends on every replica at once.
    /// With `account`, the Mattrax account signs out of Cloud Services instead.
    async fn cli_sign_out(
        &mut self,
        actor: Actor,
        replica: usize,
        account: bool,
    ) -> Result<Outcome, Failure> {
        if account {
            if !self.cli_account(actor) {
                return Ok(Outcome::Skipped);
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
            self.coverage.insert("cli-account-sign-out");
            return Ok(Outcome::Applied);
        }
        if !self.cli_session_usable(actor) {
            return Ok(Outcome::Skipped);
        }
        let context = self.cli_context(actor, replica);
        let stored: Vec<mttx_client::StoredCredential> = mttx_client::Credentials::load(&context)
            .map_err(|error| Failure::new("cli", error))?
            .sessions(PUBLIC_URL)
            .cloned()
            .collect();
        let signed_out = mttx_client::sign_out(&context, PUBLIC_URL, None)
            .await
            .map_err(|error| Failure::new("cli", error.to_string()))?;
        self.cli_errors()?;
        let people = self.people_identity();
        if let Some(error) = signed_out
            .sessions
            .into_iter()
            .filter(|session| session.credential.provider == people)
            .find_map(|session| session.logout_error)
        {
            return Err(Failure::new(
                "sign-out",
                format!("the CLI couldn't sign out: {error}"),
            ));
        }
        self.cli(actor).session = None;
        for credential in stored {
            for other in 0..self.replicas.len() {
                let client = mttx_client::Client::with_credential(
                    PUBLIC_URL,
                    self.cli_context(actor, other),
                    Some(credential.clone()),
                );
                match client.session_typed().await {
                    Err(mttx_client::CallError::Api(failure))
                        if failure.status == StatusCode::UNAUTHORIZED => {}
                    Err(error) => {
                        return Err(Failure::new(
                            "sign-out-immediate",
                            format!(
                                "a signed-out CLI session failed on replica {other} with {}",
                                error.into_error()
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
        self.coverage.insert("cli-sign-out");
        Ok(Outcome::Applied)
    }
    /// Applies one action, then drains the server's background work.
    pub async fn act(&mut self, action: &Action) -> Result<Outcome, Failure> {
        let outcome = match action {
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
                self.shared.idp.remove(&actor.email());
                Outcome::Applied
            }
            Action::IdpRestore { actor } => {
                self.shared.idp.restore(&actor.email());
                Outcome::Applied
            }
            Action::IdpOutage { down } => {
                self.shared.idp.set_down(*down);
                Outcome::Applied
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
            Action::Deploy {
                actor,
                replica,
                tenant,
                grants,
                max_devices,
                extras,
            } => {
                self.deploy(*actor, *replica, *tenant, grants, *max_devices, extras)
                    .await?
            }
            Action::DeleteTenant {
                actor,
                replica,
                tenant,
            } => self.delete_tenant(*actor, *replica, *tenant).await?,
            Action::RestoreTenant {
                actor,
                replica,
                tenant,
            } => self.restore_tenant(*actor, *replica, *tenant).await?,
            Action::EnrollByDomain {
                actor,
                replica,
                tenant,
            } => self.enroll_by_domain(*actor, *replica, *tenant).await?,
            Action::QueueDeviceAction {
                actor,
                replica,
                tenant,
                device,
                kind,
            } => {
                self.queue_device_action(*actor, *replica, *tenant, *device, *kind)
                    .await?
            }
            Action::CancelDeviceAction {
                actor,
                replica,
                tenant,
                device,
            } => {
                self.cancel_device_action(*actor, *replica, *tenant, *device)
                    .await?
            }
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
            Action::Approve {
                actor,
                replica,
                tenant,
                version,
                force,
            } => {
                self.approve(*actor, *replica, *tenant, *version, *force)
                    .await?
            }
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
                self.coverage.insert("restart");
                Outcome::Applied
            }
            Action::Advance { seconds } => {
                tokio::time::advance(Duration::from_secs((*seconds).clamp(1, MAX_ADVANCE))).await;
                self.load_refresh_claims().await?;
                Outcome::Applied
            }
        };
        self.shared.background.settle().await;
        self.steps += 1;
        Ok(outcome)
    }

    /// Rebuilds a replica with empty caches, on the same depot.
    pub(crate) async fn restart_replica(&mut self, replica: usize) -> Result<(), Failure> {
        let index = self.replica(replica);
        let services = self.replicas[index].services;
        let state = self.shared.state(index, services).await?;
        self.replicas[index] = Replica::new(state, services);
        self.routers
            .set(index, Arc::clone(&self.replicas[index].router));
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
    ) -> Result<Outcome, Failure> {
        let candidates: Vec<usize> = self
            .actors
            .get(&actor)
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(_, session)| self.age(session) <= MAX_SESSION_AGE)
            .map(|(position, _)| position)
            .collect();
        if candidates.is_empty() {
            return Ok(Outcome::Skipped);
        }
        let position = candidates[index % candidates.len()];
        let Some(session) = self
            .actors
            .get(&actor)
            .and_then(|sessions| sessions.get(position))
            .cloned()
        else {
            return Ok(Outcome::Skipped);
        };
        let age = self.age(&session);
        let refresh = self.needs_refresh(&session);
        let held = self.refreshing(&session);
        let active = self.shared.idp.is_active(&actor.email());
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
                self.coverage.insert("session-refreshing");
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
            self.coverage.insert("refresh-race");
        }
        if expected.contains(&401)
            && !held
            && let Some(sessions) = self.actors.get_mut(&actor)
        {
            let ended = sessions.remove(position);
            self.ended.push((actor, ended.credential));
        }
        Ok(Outcome::Applied)
    }

    async fn sign_out(
        &mut self,
        actor: Actor,
        replica: usize,
        index: usize,
    ) -> Result<Outcome, Failure> {
        let usable: Vec<usize> = self
            .actors
            .get(&actor)
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(_, session)| self.usable(actor, session))
            .map(|(position, _)| position)
            .collect();
        if usable.len() < 2 {
            return Ok(Outcome::Skipped);
        }
        let position = usable[index % usable.len()];
        let credential = self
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
        self.signed_out.push((actor, credential));
        self.coverage.insert("sign-out");
        Ok(Outcome::Applied)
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
        id: &str,
    ) -> Result<Option<(Value, Option<CreatedBy>)>, Failure> {
        let mut body = match creator {
            Creator::Secret => {
                json!({ "tenant_id": id, "name": TENANT_NAME, "setup_secret": OPERATOR_SECRET })
            }
            Creator::WrongSecret => {
                json!({ "tenant_id": id, "name": TENANT_NAME, "setup_secret": WRONG_SECRET })
            }
            Creator::Services => match self.services_grant(actor, replica, id)? {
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
    pub(crate) fn creation_id(&self, tenant: usize) -> String {
        match self.tenant(tenant) {
            Some(index) => self.tenants[index].id.clone(),
            None => self.replicas[0]
                .state
                .new_id::<TenantId>()
                .as_str()
                .to_owned(),
        }
    }

    async fn create_tenant(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        creator: Creator,
    ) -> Result<Outcome, Failure> {
        let existing = self.tenant(tenant);
        let id = self.creation_id(tenant);
        let Some((body, created_by)) = self.creation(actor, replica, creator, &id)? else {
            return Ok(Outcome::Applied);
        };
        let reply = self
            .browser(replica, Method::POST, "/api/v1/tenants", &[], Some(body))
            .await?;
        self.judge_creation(existing, &id, (actor, creator, replica), created_by, &reply)
            .await?;
        Ok(Outcome::Applied)
    }

    /// Judges a creation's reply: a grant the server doesn't trust creates
    /// nothing; a trusted one creates the tenant, returns it again to the
    /// same creator, and refuses another creator the ID.
    pub(crate) async fn judge_creation(
        &mut self,
        existing: Option<usize>,
        id: &str,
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
            self.coverage.insert("services-outage");
            return Ok(());
        }
        let Some(created_by) = created_by else {
            let (status, code) = self.refusal_of(creator, replica);
            if reply.status != status
                || reply.body.get("code").and_then(Value::as_str) != Some(code)
            {
                return Err(Failure::new(
                    "tenant-creators",
                    format!(
                        "a creation grant the server doesn't trust returned {} {}, expected {status} {code}",
                        reply.status, reply.body
                    ),
                ));
            }
            if existing.is_none() && self.tenant_exists(id).await? {
                return Err(Failure::new(
                    "tenant-creators",
                    format!("an untrusted grant created tenant {id}"),
                ));
            }
            self.coverage.insert("grant-refused");
            if code == "creator-not-allowed" {
                self.coverage.insert("grant-not-allowed");
            }
            return Ok(());
        };
        match existing {
            None => {
                expect(reply, "tenant-create", |status| status == 201)?;
                self.tenants
                    .push(TenantModel::genesis(id.to_owned(), actor, created_by));
                self.coverage.insert(match created_by {
                    CreatedBy::Secret => "created-with-secret",
                    CreatedBy::Account(_) => "created-with-services",
                });
            }
            Some(index) if self.tenants[index].purged => {
                expect(reply, "tenant-create", |status| status == 201)?;
                if let Some(key) = self.services.server_key() {
                    self.services
                        .fake
                        .cloud()
                        .purges
                        .remove(&(key, id.to_owned()));
                }
                self.tenants[index] = TenantModel::genesis(id.to_owned(), actor, created_by);
                self.coverage.insert("purged-id-reused");
            }
            Some(index) if self.tenants[index].created_by == created_by => {
                expect(reply, "tenant-create", |status| {
                    (200..300).contains(&status)
                })?;
                self.coverage.insert("tenant-retry");
            }
            Some(_) => {
                expect_error(reply, StatusCode::CONFLICT, "tenant-id-taken")?;
                self.coverage.insert("tenant-id-taken");
            }
        }
        Ok(())
    }

    async fn deploy(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        grants: &[Grant],
        max_devices: Option<u32>,
        extras: &Extras,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let creator = self.tenants[tenant].creator;
        let access = deploy_access(creator, grants);
        let allowed = self.role_of(actor, tenant) == Some(Role::Administrator);
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(Outcome::Skipped);
        };
        let id = self.tenants[tenant].id.clone();
        if extras.domain {
            self.dns.publish(&id);
        }
        let reply = self
            .call(
                replica,
                Method::POST,
                &format!("/api/v1/tenants/{id}/deployments"),
                Auth::Bearer(&credential),
                Some(json!({ "config": self.config_with(&id, &access, max_devices, true, extras), "message": "simulation" })),
            )
            .await?;
        if allowed {
            expect(&reply, "deploy", |status| (200..300).contains(&status))?;
            let version = reply
                .body
                .get("version")
                .and_then(Value::as_u64)
                .and_then(|version| u32::try_from(version).ok())
                .ok_or_else(|| Failure::new("deploy", format!("no version in {}", reply.body)))?;
            self.tenants[tenant].deployments.push(DeploymentModel {
                version,
                access,
                android: true,
                max_devices,
                extras: extras.clone(),
            });
        } else {
            expect_denied(&reply, "effective-access")?;
            self.coverage.insert("denied-write");
        }
        Ok(Outcome::Applied)
    }

    pub(crate) async fn approve_request(
        &self,
        replica: usize,
        tenant: usize,
        version: u32,
        actor: Actor,
        force: bool,
    ) -> Result<Reply, Failure> {
        let Some(credential) = self.first_credential(actor) else {
            return Err(Failure::new("setup", "actor has no sessions"));
        };
        let id = &self.tenants[tenant].id;
        self.call(
            replica,
            Method::POST,
            &format!("/api/v1/tenants/{id}/deployments/{version}/approve"),
            Auth::Bearer(credential),
            Some(json!({ "force": force })),
        )
        .await
    }

    async fn approve(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        version: u32,
        force: bool,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        if self.first_credential(actor).is_none() {
            return Ok(Outcome::Skipped);
        }
        let allowed = self.role_of(actor, tenant) == Some(Role::Administrator);
        let reply = self
            .approve_request(replica, tenant, version, actor, force)
            .await?;
        if !allowed {
            expect_denied(&reply, "effective-access")?;
            self.coverage.insert("denied-approve");
            return Ok(Outcome::Applied);
        }
        if self.tenants[tenant].deployment(version).is_none() {
            expect(&reply, "approve", |status| status == 404)?;
            return Ok(Outcome::Applied);
        }
        let code = reply.body.get("code").and_then(Value::as_str);
        let keeps_access = self.tenants[tenant]
            .deployment(version)
            .and_then(|deployment| deployment.access.get(&actor))
            == Some(&Role::Administrator);
        if !keeps_access {
            // The approver would lose `deployments:approve`, and `force` can't override that.
            if reply.status == 409 && code == Some("approver-locked-out") {
                self.coverage.insert("lockout-refused");
                return Ok(Outcome::Applied);
            }
            return Err(Failure::new(
                "approver-locked-out",
                format!(
                    "{actor:?} approved v{version} out of its own access and got {} {}",
                    reply.status, reply.body
                ),
            ));
        }
        let claims_domain = self.tenants[tenant]
            .deployment(version)
            .is_some_and(|deployment| deployment.extras.domain);
        let domain_held_elsewhere = self
            .tenants
            .iter()
            .enumerate()
            .any(|(index, other)| index != tenant && other.domain && !other.purged);
        if (200..300).contains(&reply.status) {
            if claims_domain && domain_held_elsewhere {
                return Err(Failure::new(
                    "domains",
                    format!(
                        "v{version} of {} claimed a domain another tenant holds",
                        self.tenants[tenant].id
                    ),
                ));
            }
            self.tenants[tenant].active = Some(version);
            self.tenants[tenant].domain = claims_domain;
            self.coverage.insert("deployment-activated");
        } else if reply.status == 409 && code == Some("domain-taken") {
            if !(claims_domain && domain_held_elsewhere) {
                return Err(Failure::new(
                    "domains",
                    format!(
                        "approving v{version} was refused as domain-taken, but nobody else holds it"
                    ),
                ));
            }
            self.coverage.insert("domain-taken");
        } else if reply.status == 409
            && self.tenants[tenant].active == Some(version)
            && code == Some("already-active")
        {
            self.coverage.insert("already-active");
        } else if reply.status == 409 && !force && code == Some("unacknowledged-warnings") {
            self.coverage.insert("warnings-need-force");
        } else {
            return Err(Failure::new(
                "approve",
                format!(
                    "approve v{version} returned {} {}",
                    reply.status, reply.body
                ),
            ));
        }
        Ok(Outcome::Applied)
    }

    async fn concurrent_approve(
        &mut self,
        tenant: usize,
        first: u32,
        second: u32,
        replicas: (usize, usize),
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let model = &self.tenants[tenant];
        if !model.live()
            || first == second
            || model.deployment(first).is_none()
            || model.deployment(second).is_none()
        {
            return Ok(Outcome::Skipped);
        }
        let creator = model.creator;
        if self.first_credential(creator).is_none() {
            return Ok(Outcome::Skipped);
        }
        let (a, b) = (self.replica(replicas.0), self.replica(replicas.1));
        let replies = self
            .sched
            .run(vec![
                (
                    format!("approve v{first} on replica {a}"),
                    Box::pin(self.approve_request(a, tenant, first, creator, true))
                        as crate::faults::Task<'_, _>,
                ),
                (
                    format!("approve v{second} on replica {b}"),
                    Box::pin(self.approve_request(b, tenant, second, creator, true)),
                ),
            ])
            .await?;
        let mut replies = replies.into_iter();
        let (Some(one), Some(two)) = (replies.next(), replies.next()) else {
            return Err(Failure::new(
                "scheduler",
                "a racing approval never finished",
            ));
        };
        let (one, two) = (one?, two?);
        let active_before = self.tenants[tenant].active;
        let held_elsewhere = self
            .tenants
            .iter()
            .enumerate()
            .any(|(index, other)| index != tenant && other.domain && !other.purged);
        let mut possible = Vec::new();
        for (reply, version) in [(&one, first), (&two, second)] {
            let code = reply.body.get("code").and_then(Value::as_str);
            let already = reply.status == 409
                && active_before == Some(version)
                && code == Some("already-active");
            let claims = self.tenants[tenant]
                .deployment(version)
                .is_some_and(|deployment| deployment.extras.domain);
            let taken = reply.status == 409 && code == Some("domain-taken");
            if taken && !(claims && held_elsewhere) {
                return Err(Failure::new(
                    "domains",
                    format!(
                        "racing approval of v{version} was refused as domain-taken, but nobody else holds it"
                    ),
                ));
            }
            if (200..300).contains(&reply.status) || already {
                possible.push(Some(version));
            } else if taken {
                self.coverage.insert("domain-taken");
            } else if refreshing(reply) {
                self.coverage.insert("session-refreshing");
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
        self.coverage.insert("concurrent-approve");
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
            .and_then(|version| self.tenants[tenant].deployment(version))
            .is_some_and(|deployment| deployment.extras.domain);
        if claims && held_elsewhere {
            return Err(Failure::new(
                "domains",
                format!(
                    "racing approvals left {} on v{observed:?}, which claims a domain another tenant holds",
                    self.tenants[tenant].id
                ),
            ));
        }
        self.tenants[tenant].active = observed;
        self.tenants[tenant].domain = claims;
        Ok(Outcome::Applied)
    }

    pub(crate) async fn observed_active(
        &self,
        replica: usize,
        tenant: usize,
    ) -> Result<Option<u32>, Failure> {
        let creator = self.tenants[tenant].creator;
        let Some(credential) = self.first_credential(creator) else {
            return Err(Failure::new("setup", "creator has no sessions"));
        };
        let id = &self.tenants[tenant].id;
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
            .and_then(Value::as_u64)
            .and_then(|version| u32::try_from(version).ok()))
    }

    async fn cross_site_write(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        index: usize,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let usable = self.credentials(actor);
        if usable.is_empty() {
            return Ok(Outcome::Skipped);
        }
        let credential = usable[index % usable.len()].clone();
        let id = self.tenants[tenant].id.clone();
        let access = BTreeMap::from([(self.tenants[tenant].creator, Role::Administrator)]);
        let reply = self
            .call(
                replica,
                Method::POST,
                &format!("/api/v1/tenants/{id}/deployments"),
                Auth::Cookie(&credential, EVIL_ORIGIN),
                Some(json!({ "config": config_json(self.config().provider, &id, &access, None, false), "message": "cross-site" })),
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
        self.coverage.insert("cross-site-refused");
        Ok(Outcome::Applied)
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
        let response = mttx_api_backend::management::handle_request(
            &self.replicas[replica].state,
            &method,
            &uri,
            &headers,
            body,
        )
        .await;
        let status = response.status().as_u16();
        let response_headers = response.headers().clone();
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
        if status >= 500 {
            return Err(Failure::new(
                "no-5xx",
                format!("{label} returned {status}: {text}"),
            ));
        }
        for secret in &self.secrets {
            if text.contains(secret.as_str()) {
                return Err(Failure::new(
                    "no-secret-echo",
                    format!("{label} echoed a secret"),
                ));
            }
        }
        Ok(Reply {
            status,
            headers: response_headers,
            body: serde_json::from_str(&text).unwrap_or(Value::Null),
        })
    }

    pub(crate) async fn complete(
        &self,
        replica: usize,
        tenant: &str,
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
    /// approves in a browser, and it completes. Each answer is judged against
    /// the active configuration: whether enrollment is on, whether the approver
    /// may enroll (and enroll shared devices), and `max_devices`.
    pub(crate) async fn enroll_android(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        shared: bool,
        twist: EnrollTwist,
        by_email: bool,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let model = &self.tenants[tenant];
        if model.purged {
            return Ok(Outcome::Skipped);
        }
        let id = model.id.clone();
        let tenant_id =
            TenantId::parse(&id).map_err(|error| Failure::new("setup", format!("{error:?}")))?;
        if self
            .shared
            .depot
            .tenant_record(&tenant_id)
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?
            .map(|record| record.tenant)
            .is_none()
        {
            return Ok(Outcome::Skipped);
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
        let email = Email::parse(actor.email())
            .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
        let start = EnrollmentStart {
            key: DeviceKey::generate_from(&*self.shared.entropy),
            mode: ManagementMode::DeviceOwner,
            tenant: (!by_email).then_some(tenant_id),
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
            self.coverage.insert("enroll-deleted-refused");
            return Ok(Outcome::Applied);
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
            if started.status != 409
                || started.body.get("code").and_then(Value::as_str)
                    != Some("android-enrollment-disabled")
            {
                return Err(Failure::new(
                    "enrollment",
                    format!(
                        "starting an enrollment where it's off returned {} {}",
                        started.status, started.body
                    ),
                ));
            }
            self.coverage.insert("enrollment-disabled");
            return Ok(Outcome::Applied);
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
            if early.status != 409
                || early.body.get("code").and_then(Value::as_str) != Some("approval-pending")
            {
                return Err(Failure::new(
                    "single-use",
                    format!(
                        "completing before approval returned {} {}",
                        early.status, early.body
                    ),
                ));
            }
            self.coverage.insert("complete-before-approval");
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
            .browser_approve(
                replica,
                actor,
                Some(&id),
                &session,
                &user_code,
                Some(device_user),
                false,
            )
            .await?
        else {
            self.coverage.insert("enroll-sign-in-refused");
            return Ok(Outcome::Applied);
        };
        if !allowed {
            if approved(&decided) {
                return Err(Failure::new(
                    "effective-access",
                    format!(
                        "{actor:?} ({role:?}) approved a {device_user} enrollment: {}",
                        decided.body
                    ),
                ));
            }
            let completed = self.complete(replica, &id, &session, &start.key).await?;
            if (200..300).contains(&completed.status) {
                return Err(Failure::new(
                    "single-use",
                    format!(
                        "a device completed an enrollment {actor:?} couldn't approve: {}",
                        completed.body
                    ),
                ));
            }
            self.coverage.insert("enroll-not-granted");
            return Ok(Outcome::Applied);
        }
        if !approved(&decided) {
            return Err(Failure::new(
                "enrollment",
                format!(
                    "{actor:?} ({role:?}) couldn't approve a {device_user} enrollment: {} {}",
                    decided.status, decided.body
                ),
            ));
        }
        let full = active
            .as_ref()
            .and_then(|deployment| deployment.max_devices)
            .is_some_and(|max| enrolled >= max as usize);
        let other = (replica + 1) % self.replicas.len();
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
                self.coverage.insert("concurrent-completion");
                replies.into_iter().collect::<Result<Vec<_>, _>>()?
            }
            EnrollTwist::CompleteTwice => {
                let one = self.complete(replica, &id, &session, &start.key).await?;
                let two = self.complete(other, &id, &session, &start.key).await?;
                self.coverage.insert("completion-retried");
                vec![one, two]
            }
            EnrollTwist::AgentCrashAfterPersist => {
                let lost = self.complete(replica, &id, &session, &start.key).await?;
                self.coverage.insert("agent-crash-after-persist");
                let fresh = DeviceKey::generate_from(&*self.shared.entropy);
                let again = self.complete(other, &id, &session, &fresh).await?;
                if (200..300).contains(&again.status) {
                    return Err(Failure::new(
                        "single-use",
                        format!(
                            "an approval completed again with a new key after the agent abandoned it: {}",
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
                if reply.status != 409
                    || reply.body.get("code").and_then(Value::as_str)
                        != Some("device-limit-reached")
                {
                    return Err(Failure::new(
                        "max-devices",
                        format!(
                            "completing past max_devices ({enrolled} enrolled) returned {} {}",
                            reply.status, reply.body
                        ),
                    ));
                }
            }
            self.coverage.insert("max-devices-reached");
            return Ok(Outcome::Applied);
        }
        if limited {
            for reply in &replies {
                if reply.status != 409
                    || reply.body.get("code").and_then(Value::as_str)
                        != Some("device-limit-reached")
                {
                    return Err(Failure::new(
                        "free-devices",
                        format!(
                            "completing past the Cloud Services allowance ({enrolled} enrolled) returned {} {}",
                            reply.status, reply.body
                        ),
                    ));
                }
            }
            self.coverage.insert("enrollment-limit-reached");
            return Ok(Outcome::Applied);
        }
        let replies: Vec<_> = if mixed {
            for reply in &replies {
                let refused = reply.status == 409
                    && reply.body.get("code").and_then(Value::as_str)
                        == Some("device-limit-reached");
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
            self.coverage.insert("allowance-differs-by-replica");
            replies
                .into_iter()
                .filter(|reply| reply.status == 200)
                .collect()
        } else {
            replies
        };
        if replies.is_empty() {
            return Ok(Outcome::Applied);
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
                format!("one approval yielded devices {ids:?}"),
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
        self.tenants[tenant].devices.push(DeviceModel {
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
        self.coverage.insert(if shared {
            "enrolled-shared"
        } else {
            "enrolled-self"
        });
        Ok(Outcome::Applied)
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
        let id = TenantId::parse(&self.tenants[tenant].id)
            .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
        let stored = mttx_api_backend::services::allowance(&self.replicas[0].state, &id)
            .await
            .map_err(|error| Failure::new("setup", error))?;
        let state = &self.replicas[self.replica(replica)].state;
        let status = state.services.status();
        let reachable = state.services_enabled() && status.connected;
        let now = self.shared.clock.now().unix_timestamp();
        let counted = self.counted(tenant);
        let limit = match stored {
            Some(Allowance::Hosted(hosted)) if hosted.valid_at(now) && hosted.admits(counted) => {
                hosted.allowed_devices
            }
            Some(Allowance::Unlimited) | None if !status.hosted => None,
            _ => match self.services.server_key().filter(|_| reachable) {
                Some(key) => {
                    self.coverage.insert("allowance-refreshed-live");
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
                        self.coverage.insert("allowance-expired-offline");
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
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let Some(index) = self.tenants[tenant].device_index(DevicePlatform::Android, device) else {
            return Ok(Outcome::Skipped);
        };
        let model = self.tenants[tenant].devices[index].clone();
        if model.unenrolled() || model.android().abandoned {
            return Ok(Outcome::Skipped);
        }
        let android = model.android();
        let live = self.tenants[tenant].live();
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
        let mut rng = EntropyRng::new(&*self.shared.entropy);
        let mut prepared = envelope::prepare_device_request(
            &mut rng,
            &android.enrolled.server_public_key_spki_b64,
            &android.enrolled.tenant_id,
            &android.enrolled.device_id,
            &android.enrolled.server_key_id,
            "POST",
            &path,
            self.shared.clock.now(),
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
                        self.tenants[tenant].id
                    ),
                ));
            }
            self.tenants[tenant].devices[index].android_mut().sequence = sequence;
            self.coverage.insert("deleted-device-refused");
            return Ok(Outcome::Applied);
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
            self.coverage.insert("replay-refused");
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
        let stored = &mut self.tenants[tenant].devices[index];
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
                self.coverage.insert("command-redelivered");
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
        self.coverage.insert("check-in");
        if !response.commands.is_empty() {
            self.coverage.insert("command-delivered");
        }
        if unenroll {
            self.device_leaves(replica, tenant, index).await?;
        }
        Ok(Outcome::Applied)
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

/// Whether an approval decision approved.
/// Whether the server said another request is refreshing the session.
pub(crate) fn refreshing(reply: &Reply) -> bool {
    reply.status == 503
        && reply.body.get("code").and_then(Value::as_str) == Some("session-refreshing")
}

pub(crate) fn approved(reply: &Reply) -> bool {
    (200..300).contains(&reply.status) && reply.body == json!("approved")
}

pub(crate) fn expect(
    reply: &Reply,
    property: &'static str,
    ok: impl Fn(u16) -> bool,
) -> Result<(), Failure> {
    if ok(reply.status) {
        Ok(())
    } else {
        Err(Failure::new(
            property,
            format!("status {} with body {}", reply.status, reply.body),
        ))
    }
}

pub(crate) fn expect_denied(reply: &Reply, property: &'static str) -> Result<(), Failure> {
    expect(reply, property, |status| status == 403 || status == 404)
}

fn expect_error(reply: &Reply, status: StatusCode, code: &str) -> Result<(), Failure> {
    let actual = reply.body.get("code").and_then(Value::as_str);
    if reply.status == status.as_u16() && actual == Some(code) {
        Ok(())
    } else {
        Err(Failure::new(
            "tenant-id-taken",
            format!(
                "status {} code {actual:?}, expected {status} {code}",
                reply.status
            ),
        ))
    }
}

impl World {
    /// A configuration whose access grants `access` through the people's
    /// provider, with each module's part from `extras`.
    pub(crate) fn config_with(
        &self,
        tenant: &str,
        access: &BTreeMap<Actor, Role>,
        max_devices: Option<u32>,
        android: bool,
        extras: &Extras,
    ) -> Value {
        let mut config = config_json(self.config().provider, tenant, access, max_devices, android);
        if extras.domain {
            config["tenant"]["domain"] = json!("example.test");
        }
        crate::services::extend_config(self, tenant, extras, &mut config);
        crate::apple::extend_config(self, tenant, extras, &mut config);
        crate::ci::extend_config(self, tenant, extras, &mut config);
        crate::saml::extend_config(self, tenant, extras, &mut config);
        config
    }
}

/// The tenants' own OIDC provider, a public client on the world's IdP.
pub(crate) fn sso_provider() -> Value {
    json!({
        "id": idp::PROVIDER_ID,
        "name": "Acme SSO",
        "oidc": { "issuer": idp::ISSUER, "client_id": idp::CLIENT_ID },
    })
}

/// A configuration whose access grants `access` through the people's provider.
pub(crate) fn config_json(
    provider: Provider,
    tenant: &str,
    access: &BTreeMap<Actor, Role>,
    max_devices: Option<u32>,
    android: bool,
) -> Value {
    let id = match provider {
        Provider::Tenant => idp::PROVIDER_ID,
        Provider::Mattrax => mttx_config_schema::MATTRAX_PROVIDER,
    };
    let entries: Vec<Value> = access
        .iter()
        .map(|(actor, role)| json!({ "provider": id, "email": actor.email(), "role": role.name() }))
        .collect();
    let mut config = json!({ "tenant": { "id": tenant, "name": TENANT_NAME, "access": entries } });
    if provider == Provider::Tenant {
        config["tenant"]["providers"] = json!([sso_provider()]);
    }
    if let Some(max_devices) = max_devices {
        config["tenant"]["max_devices"] = json!(max_devices);
    }
    if android {
        config["tenant"]["android"] =
            json!({ "enrollment": { "mode": ManagementMode::DeviceOwner.as_str() } });
    }
    config
}
