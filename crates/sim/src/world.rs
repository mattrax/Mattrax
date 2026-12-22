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
use mttx_depot::Depot;
use mttx_depot_sqlite::SqliteDepot;
use mttx_domain::{Clock, Email, Entropy, TenantId};
use mttx_storage::Storage;
use mttx_testkit::{Credential, DpopKey, TestRequest};
use serde_json::{Value, json};

use crate::actions::EnrollTwist;
use crate::actions::{Action, Actor, Grant, Role};
use crate::cli::{MemFiles, ReplicaEgress, Routers};
use crate::idp::{self, SimIdp};
use crate::seams::{Background, MemStorage, SimEntropy, VirtualClock};
use android_dm_policy::DeviceFacts;
use android_dm_policy::ManagementMode;
use android_dm_protocol::{
    DeviceDescriptor, EncryptedResponse, EnrollmentCompleteResponse, MDM_PREFIX, SyncRequest,
    envelope,
};
use mttx_api_backend::approvals::APPROVAL_COOKIE;
use mttx_api_backend::sso::BINDING_COOKIE;
use mttx_client::Context;
use mttx_domain::EntropyRng;
use mttx_testkit::{DeviceKey, EnrollmentStart};

/// The public URL the replicas answer for. DPoP proofs name it.
pub const PUBLIC_URL: &str = "http://mattrax.test";
const PUBLIC_HOST: &str = "mattrax.test";
const CLI_CREDENTIALS: &str = "/home/sim/.config/mattrax/credentials.json";

/// Entropy for keys that are never used to sign.
struct FixedEntropy;

impl Entropy for FixedEntropy {
    fn fill_bytes(&self, dst: &mut [u8]) {
        dst.fill(1);
    }
}
const CRYPTO_KEY: [u8; 32] = [7; 32];
const TENANT_NAME: &str = "Acme";
const EVIL_ORIGIN: &str = "https://evil.example";
const SESSION_COOKIE: &str = "__Host-mattrax_session";
/// The server provider's `max_session_age` (the default, 12 hours).
const MAX_SESSION_AGE: i64 = 12 * 3600;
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
    pub creator: Actor,
    pub deployments: Vec<DeploymentModel>,
    pub active: Option<u32>,
    pub devices: Vec<DeviceModel>,
}

#[derive(Clone, Debug)]
pub(crate) struct DeploymentModel {
    pub version: u32,
    pub access: BTreeMap<Actor, Role>,
    /// Whether the configuration turns on Android enrollment. Genesis doesn't.
    pub android: bool,
    pub max_devices: Option<u32>,
}

/// A device the server should hold as enrolled.
#[derive(Clone, Debug)]
pub(crate) struct DeviceModel {
    pub id: String,
    /// The approver it's recorded against, or `None` for a shared device.
    pub user: Option<Actor>,
    pub key: DeviceKey,
    pub enrolled: EnrollmentCompleteResponse,
    /// The last envelope sequence number the device used.
    pub sequence: u64,
    pub checked_in: bool,
}

impl TenantModel {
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
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    /// The value of the cookie `name` this response sets.
    fn cookie(&self, name: &str) -> Option<String> {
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

struct Replica {
    state: Arc<ApiState>,
    router: Arc<ruse::Router>,
}

impl Replica {
    fn new(state: Arc<ApiState>) -> Self {
        let router = Arc::new(app_router(&state));
        Self { state, router }
    }
}

/// One person's CLI: its credentials file, and the IdP grant behind the
/// session it holds.
struct CliModel {
    files: Arc<MemFiles>,
    refresh: Option<String>,
}

/// The routes the server mounts, as `mattrax serve` mounts them.
fn app_router(state: &Arc<ApiState>) -> ruse::Router {
    let mut router = ruse::Router::new()
        .nest("/api/v1", mttx_api_backend::router(Arc::clone(state)))
        .merge(mttx_api_backend::root_auth_router(Arc::clone(state)));
    for endpoint in apple_device::routes(Arc::clone(state)) {
        router = router.with(endpoint);
    }
    for endpoint in mttx_api_backend::handlers_services::callback_routes(Arc::clone(state)) {
        router = router.with(endpoint);
    }
    router
}

/// Everything the replicas share, kept so a replica can be rebuilt.
struct Shared {
    settings: Settings,
    storage: Arc<dyn Storage>,
    depot: Arc<dyn Depot>,
    clock: Arc<dyn Clock>,
    entropy: Arc<dyn Entropy>,
    background: Arc<Background>,
    idp: Arc<SimIdp>,
}

impl Shared {
    fn state(&self) -> Result<Arc<ApiState>, Failure> {
        let seams = Seams {
            clock: Arc::clone(&self.clock),
            entropy: Arc::clone(&self.entropy),
            egress: Arc::clone(&self.idp) as Arc<dyn mttx_egress::Egress>,
            spawner: Arc::clone(&self.background) as Arc<dyn mttx_api_backend::state::Spawner>,
        };
        ApiState::new(
            &self.settings,
            Arc::clone(&self.storage),
            Arc::clone(&self.depot),
            SecretCrypto::new(CRYPTO_KEY, Arc::clone(&self.entropy)),
            seams,
        )
        .map_err(|error| Failure::new("setup", error))
    }
}

/// One trial's world.
pub struct World {
    shared: Shared,
    replicas: Vec<Replica>,
    /// Each actor's sessions that haven't ended. Some may be unusable for now:
    /// stale while the IdP is down.
    actors: BTreeMap<Actor, Vec<Session>>,
    /// Sessions that were signed out. None of them may ever work again.
    signed_out: Vec<(Actor, Credential)>,
    /// Sessions the server ended on its own: too old, or refused by the IdP.
    ended: Vec<(Actor, Credential)>,
    /// Every session secret ever issued. No response may contain one.
    secrets: Vec<String>,
    pub(crate) tenants: Vec<TenantModel>,
    /// The replicas' routers, as the CLI's network sees them.
    routers: Arc<Routers>,
    clis: BTreeMap<Actor, CliModel>,
    coverage: BTreeSet<&'static str>,
    /// Steps applied so far. Rotates the replica that answers denied probes.
    steps: usize,
}

impl World {
    /// Builds `replicas` servers on one in-memory depot, and signs every actor in.
    pub async fn new(seed: u64, replicas: usize) -> Result<Self, Failure> {
        install_tls_provider();
        let clock: Arc<dyn Clock> = Arc::new(VirtualClock::new());
        let entropy: Arc<dyn Entropy> = Arc::new(SimEntropy::new(seed));
        let depot: Arc<dyn Depot> = Arc::new(
            SqliteDepot::connect_same_thread("sqlite::memory:", Arc::clone(&clock))
                .await
                .map_err(|error| Failure::new("setup", error.to_string()))?,
        );
        let mut settings = Settings::for_tests(PUBLIC_URL);
        settings.services_url = "off".to_owned();
        settings.sso_oidc_issuer = Some(idp::ISSUER.to_owned());
        settings.sso_oidc_client_id = Some(idp::CLIENT_ID.to_owned());
        let idp = Arc::new(SimIdp::new(Arc::clone(&clock), Arc::clone(&entropy)));
        settings.login_claim = Some("email_domain=example.test".to_owned());
        let shared = Shared {
            settings,
            storage: Arc::new(MemStorage::default()),
            depot,
            clock,
            entropy,
            background: Arc::new(Background::default()),
            idp,
        };
        let mut built = Vec::new();
        let routers = Arc::new(Routers::default());
        for index in 0..replicas.max(1) {
            let replica = Replica::new(shared.state()?);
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
            routers,
            clis: BTreeMap::new(),
            coverage: BTreeSet::new(),
            steps: 0,
        };
        for actor in Actor::ALL {
            world.sign_in(actor).await?;
        }
        Ok(world)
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
    async fn sign_in(&mut self, actor: Actor) -> Result<Outcome, Failure> {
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
        let identity = sessions::identity_from_claims(
            &state.server_provider.identity,
            email.as_str(),
            &claims,
            true,
        );
        let secret = sessions::create(
            &state,
            &identity,
            "server",
            Some(key.thumbprint()),
            Some(&refresh),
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

    fn now_unix(&self) -> i64 {
        self.shared
            .clock
            .now()
            .to_offset_date_time()
            .unix_timestamp()
    }

    /// Seconds since the IdP last vouched for this session's claims, which is
    /// when the server last checked them.
    fn age(&self, session: &Session) -> i64 {
        self.now_unix()
            - self
                .shared
                .idp
                .confirmed_at(&session.refresh)
                .unwrap_or(i64::MIN / 2)
    }

    /// Whether the server accepts this session now: young enough, and either
    /// fresh or refreshable at an IdP that still knows the user.
    fn usable(&self, actor: Actor, session: &Session) -> bool {
        let age = self.age(session);
        age <= MAX_SESSION_AGE
            && (age <= REFRESH_AFTER
                || (!self.shared.idp.is_down() && self.shared.idp.is_active(&actor.email())))
    }

    fn replica(&self, index: usize) -> usize {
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

    fn first_credential(&self, actor: Actor) -> Option<&Credential> {
        self.credentials(actor).into_iter().next()
    }

    fn tenant(&self, index: usize) -> Option<usize> {
        (index < self.tenants.len()).then_some(index)
    }

    fn role_of(&self, actor: Actor, tenant: usize) -> Option<Role> {
        self.tenants[tenant]
            .active_access()
            .and_then(|access| access.get(&actor))
            .copied()
    }

    /// The tenants that `actor` should see: those whose active configuration names them.
    pub(crate) fn visible(&self, actor: Actor) -> BTreeSet<String> {
        self.tenants
            .iter()
            .filter(|tenant| {
                tenant
                    .active_access()
                    .is_some_and(|access| access.contains_key(&actor))
            })
            .map(|tenant| tenant.id.clone())
            .collect()
    }

    fn iat(&self) -> i64 {
        self.shared
            .clock
            .now()
            .to_offset_date_time()
            .unix_timestamp()
    }

    fn jti(&self) -> String {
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
            TestRequest::new(&self.replicas[replica].router, method.clone(), path);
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
    async fn browser(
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
            TestRequest::new(&self.replicas[replica].router, method, path);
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
    async fn finish(&self, label: &str, request: TestRequest<'_>) -> Result<Reply, Failure> {
        let response = request.send().await;
        let text = response.text();
        let status = response.status.as_u16();
        let outage = self.shared.idp.is_down()
            && (status == 502 || status == 503)
            && serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|body| body.get("code").and_then(Value::as_str).map(str::to_owned))
                .as_deref()
                == Some("idp-unavailable");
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

    /// A browser signs in through the server's provider to decide `approval`,
    /// and approves it with `user_code`, after a wrong code first when
    /// `wrong_code_first`. Returns `None` when the IdP refused the sign-in.
    async fn browser_approve(
        &self,
        replica: usize,
        actor: Actor,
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
                Some(json!({ "provider": "server", "return_to": "/", "approval": approval })),
            )
            .await?;
        if start.status != 303 {
            if self.shared.idp.is_down() {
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
        let path = format!("/auth/approvals/{approval}");
        let decide = |code: String| {
            let mut body = json!({ "decision": "approve", "user_code": code });
            if let Some(device_user) = device_user {
                body["device_user"] = json!(device_user);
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

    fn cli_context(&self, actor: Actor, replica: usize) -> Context {
        let files = self
            .clis
            .get(&actor)
            .map(|cli| Arc::clone(&cli.files))
            .unwrap_or_else(|| Arc::new(MemFiles::new(Arc::clone(&self.shared.clock))));
        Context {
            clock: Arc::clone(&self.shared.clock),
            entropy: Arc::clone(&self.shared.entropy),
            egress: Arc::new(ReplicaEgress {
                routers: Arc::clone(&self.routers),
                replica: self.replica(replica),
                host: PUBLIC_HOST,
            }),
            files: files as Arc<dyn mttx_client::Files>,
            credentials_path: CLI_CREDENTIALS.into(),
            oidc_token: None,
            github_oidc: None,
        }
    }

    /// Whether the actor's CLI holds a session the server accepts now.
    pub(crate) fn cli_usable(&self, actor: Actor) -> bool {
        self.clis
            .get(&actor)
            .and_then(|cli| cli.refresh.clone())
            .is_some_and(|refresh| {
                let session = Session {
                    credential: Credential {
                        secret: String::new(),
                        key: DpopKey::generate_from(&FixedEntropy),
                    },
                    refresh,
                };
                self.usable(actor, &session)
            })
    }

    /// Fails the step if the CLI saw a server error that no outage explains.
    fn cli_errors(&self) -> Result<(), Failure> {
        let errors = self.routers.take_errors();
        let unexplained: Vec<&String> = errors
            .iter()
            .filter(|error| !(self.shared.idp.is_down() && error.contains("idp-unavailable")))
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

    /// `mttx auth login`: the CLI's device sign-in, approved in a browser.
    async fn cli_sign_in(
        &mut self,
        actor: Actor,
        replica: usize,
        wrong_code: bool,
    ) -> Result<Outcome, Failure> {
        if self.cli_usable(actor) {
            return Ok(Outcome::Skipped);
        }
        let files = Arc::new(MemFiles::new(Arc::clone(&self.shared.clock)));
        self.clis.insert(
            actor,
            CliModel {
                files,
                refresh: None,
            },
        );
        let context = self.cli_context(actor, replica);
        let (decision, signed) = {
            let (sender, receiver) = tokio::sync::oneshot::channel::<(String, String)>();
            let cli =
                mttx_client::signin::sign_in(&context, PUBLIC_URL, None, move |authorization| {
                    let _ = sender.send((
                        authorization.user_code.clone(),
                        authorization.verification_uri_complete.clone(),
                    ));
                });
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
                self.browser_approve(replica, actor, &approval, &user_code, None, wrong_code)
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
        if credential.email.as_deref() != Some(actor.email().as_str()) {
            return Err(Failure::new(
                "cli-identity",
                format!("{actor:?} signed in to the CLI as {:?}", credential.email),
            ));
        }
        let refresh = self
            .shared
            .idp
            .latest_grant(&actor.email())
            .ok_or_else(|| Failure::new("cli-sign-in", "the IdP granted nothing"))?;
        self.secrets.push(credential.token.clone());
        self.secrets.push(refresh.clone());
        if let Some(cli) = self.clis.get_mut(&actor) {
            cli.refresh = Some(refresh);
        }
        self.coverage.insert("cli-sign-in");
        Ok(Outcome::Applied)
    }

    /// `mttx tenants list`: the CLI lists exactly the tenants the active
    /// configurations grant the actor.
    async fn cli_list_tenants(&mut self, actor: Actor, replica: usize) -> Result<Outcome, Failure> {
        if !self.cli_usable(actor) {
            return Ok(Outcome::Skipped);
        }
        let context = self.cli_context(actor, replica);
        let listed = mttx_client::Client::new(PUBLIC_URL, context)
            .map_err(|error| Failure::new("cli", error.to_string()))?
            .list_tenants(false)
            .await;
        self.cli_errors()?;
        let listed: BTreeSet<String> = listed
            .map_err(|error| Failure::new("cli", format!("listing tenants: {error}")))?
            .items
            .into_iter()
            .map(|entry| entry.tenant.id.as_str().to_owned())
            .collect();
        let expected = self.visible(actor);
        if listed != expected {
            return Err(Failure::new(
                "tenant-list",
                format!(
                    "the CLI lists {listed:?} to {actor:?}, the active configurations grant {expected:?}"
                ),
            ));
        }
        self.coverage.insert("cli-list");
        Ok(Outcome::Applied)
    }

    /// `mttx auth logout`: the session ends on every replica at once.
    async fn cli_sign_out(&mut self, actor: Actor, replica: usize) -> Result<Outcome, Failure> {
        if !self.cli_usable(actor) {
            return Ok(Outcome::Skipped);
        }
        let context = self.cli_context(actor, replica);
        let stored = mttx_client::Credentials::load(&context)
            .map_err(|error| Failure::new("cli", error))?
            .get(PUBLIC_URL)
            .cloned()
            .ok_or_else(|| Failure::new("cli", "the CLI holds no credential"))?;
        let signed_out = mttx_client::sign_out(&context, PUBLIC_URL)
            .await
            .map_err(|error| Failure::new("cli", error.to_string()))?;
        self.cli_errors()?;
        if let Some(error) = signed_out.logout_error {
            return Err(Failure::new(
                "sign-out",
                format!("the CLI couldn't sign out: {error}"),
            ));
        }
        if let Some(cli) = self.clis.get_mut(&actor) {
            cli.refresh = None;
        }
        for other in 0..self.replicas.len() {
            let client = mttx_client::Client::with_credential(
                PUBLIC_URL,
                self.cli_context(actor, other),
                Some(stored.clone()),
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
            } => self.cli_sign_in(*actor, *replica, *wrong_code).await?,
            Action::CliListTenants { actor, replica } => {
                self.cli_list_tenants(*actor, *replica).await?
            }
            Action::CliSignOut { actor, replica } => self.cli_sign_out(*actor, *replica).await?,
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
            } => self.create_tenant(*actor, *replica, *tenant).await?,
            Action::Deploy {
                actor,
                replica,
                tenant,
                grants,
                max_devices,
            } => {
                self.deploy(*actor, *replica, *tenant, grants, *max_devices)
                    .await?
            }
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
                self.enroll_android(*actor, *replica, *tenant, *shared, *twist)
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
            Action::Restart { replica } => {
                let index = self.replica(*replica);
                let state = self.shared.state()?;
                self.replicas[index] = Replica::new(state);
                self.routers
                    .set(index, Arc::clone(&self.replicas[index].router));
                self.coverage.insert("restart");
                Outcome::Applied
            }
            Action::Advance { seconds } => {
                tokio::time::advance(Duration::from_secs((*seconds).clamp(1, MAX_ADVANCE))).await;
                Outcome::Applied
            }
        };
        self.shared.background.settle().await;
        self.steps += 1;
        Ok(outcome)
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
                "/auth/session",
                Auth::Bearer(&credential),
                None,
            )
            .await?;
        expect(&reply, "sign-out", |status| (200..300).contains(&status))?;
        self.signed_out.push((actor, credential));
        self.coverage.insert("sign-out");
        Ok(Outcome::Applied)
    }

    async fn create_tenant(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
    ) -> Result<Outcome, Failure> {
        let existing = self.tenant(tenant);
        let id = match existing {
            Some(index) => self.tenants[index].id.clone(),
            None => self.replicas[0]
                .state
                .new_id::<TenantId>()
                .as_str()
                .to_owned(),
        };
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(Outcome::Skipped);
        };
        let reply = self
            .call(
                replica,
                Method::POST,
                "/api/v1/tenants",
                Auth::Bearer(&credential),
                Some(json!({ "tenant_id": id, "name": TENANT_NAME })),
            )
            .await?;
        match existing {
            None => {
                expect(&reply, "tenant-create", |status| {
                    (200..300).contains(&status)
                })?;
                self.tenants.push(TenantModel {
                    id,
                    creator: actor,
                    deployments: vec![DeploymentModel {
                        version: 1,
                        access: BTreeMap::from([(actor, Role::Administrator)]),
                        android: false,
                        max_devices: None,
                    }],
                    active: Some(1),
                    devices: Vec::new(),
                });
            }
            Some(index) if self.tenants[index].creator == actor => {
                expect(&reply, "tenant-create", |status| {
                    (200..300).contains(&status)
                })?;
                self.coverage.insert("tenant-retry");
            }
            Some(_) => {
                expect_error(&reply, StatusCode::CONFLICT, "tenant-id-taken")?;
                self.coverage.insert("tenant-id-taken");
            }
        }
        Ok(Outcome::Applied)
    }

    async fn deploy(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        grants: &[Grant],
        max_devices: Option<u32>,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let creator = self.tenants[tenant].creator;
        let mut access = BTreeMap::from([(creator, Role::Administrator)]);
        for grant in grants {
            if grant.actor != creator {
                access.insert(grant.actor, grant.role);
            }
        }
        let allowed = self.role_of(actor, tenant) == Some(Role::Administrator);
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(Outcome::Skipped);
        };
        let id = self.tenants[tenant].id.clone();
        let reply = self
            .call(
                replica,
                Method::POST,
                &format!("/api/v1/tenants/{id}/deployments"),
                Auth::Bearer(&credential),
                Some(json!({ "config": config_json(&id, &access, max_devices, true), "message": "simulation" })),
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
            });
        } else {
            expect_denied(&reply, "effective-access")?;
            self.coverage.insert("denied-write");
        }
        Ok(Outcome::Applied)
    }

    async fn approve_request(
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
                self.coverage.insert("approver-locked-out");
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
        if (200..300).contains(&reply.status) {
            self.tenants[tenant].active = Some(version);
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
        if first == second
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
        let (one, two) = tokio::join!(
            self.approve_request(a, tenant, first, creator, true),
            self.approve_request(b, tenant, second, creator, true),
        );
        let (one, two) = (one?, two?);
        let active_before = self.tenants[tenant].active;
        for (reply, version) in [(&one, first), (&two, second)] {
            let already = reply.status == 409
                && active_before == Some(version)
                && reply.body.get("code").and_then(Value::as_str) == Some("already-active");
            if !(200..300).contains(&reply.status) && !already {
                return Err(Failure::new(
                    "concurrent-approve",
                    format!(
                        "approve v{version} raced and returned {} {}",
                        reply.status, reply.body
                    ),
                ));
            }
        }
        self.coverage.insert("concurrent-approve");
        let observed = self.observed_active(a, tenant).await?;
        if observed != Some(first) && observed != Some(second) {
            return Err(Failure::new(
                "activation-atomic",
                format!(
                    "after racing approvals of v{first} and v{second}, the tenant is on {observed:?}"
                ),
            ));
        }
        self.tenants[tenant].active = observed;
        Ok(Outcome::Applied)
    }

    async fn observed_active(&self, replica: usize, tenant: usize) -> Result<Option<u32>, Failure> {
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
            .pointer("/tenant/active_deployment")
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
                Some(json!({ "config": config_json(&id, &access, None, false), "message": "cross-site" })),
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

    /// The properties checked after every step. They read the world through the
    /// same request path as any client, so the answers are the server's.
    pub async fn check(&mut self) -> Result<(), Failure> {
        self.check_sessions().await?;
        self.check_devices(self.steps % self.replicas.len()).await?;
        for replica in 0..self.replicas.len() {
            for actor in Actor::ALL {
                let Some(credential) = self.first_credential(actor) else {
                    continue;
                };
                let reply = self
                    .call(
                        replica,
                        Method::GET,
                        "/api/v1/tenants",
                        Auth::Bearer(credential),
                        None,
                    )
                    .await?;
                expect(&reply, "tenant-list", |status| status == 200)?;
                let listed: BTreeSet<String> = reply
                    .body
                    .get("items")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|item| item.pointer("/tenant/id").and_then(Value::as_str))
                    .map(str::to_owned)
                    .collect();
                let expected = self.visible(actor);
                if listed != expected {
                    return Err(Failure::new(
                        "tenant-list",
                        format!(
                            "replica {replica} lists {listed:?} to {actor:?}, the active configurations grant {expected:?}"
                        ),
                    ));
                }
            }
        }
        let denied_replica = self.steps % self.replicas.len();
        for tenant in 0..self.tenants.len() {
            let model = &self.tenants[tenant];
            for replica in 0..self.replicas.len() {
                for actor in Actor::ALL {
                    let is_admin = self.role_of(actor, tenant) == Some(Role::Administrator);
                    if !is_admin && replica != denied_replica {
                        continue;
                    }
                    let Some(credential) = self.first_credential(actor) else {
                        continue;
                    };
                    let reply = self
                        .call(
                            replica,
                            Method::GET,
                            &format!("/api/v1/tenants/{}", model.id),
                            Auth::Bearer(credential),
                            None,
                        )
                        .await?;
                    if is_admin {
                        expect(&reply, "activation-atomic", |status| status == 200)?;
                        let observed = reply
                            .body
                            .pointer("/tenant/active_deployment")
                            .and_then(Value::as_u64)
                            .and_then(|version| u32::try_from(version).ok());
                        if observed != model.active {
                            return Err(Failure::new(
                                "activation-atomic",
                                format!(
                                    "replica {replica} reports tenant {} on {observed:?}, the model expects {:?}",
                                    model.id, model.active
                                ),
                            ));
                        }
                    } else {
                        expect_denied(&reply, "effective-access")?;
                    }
                }
                let creator = model.creator;
                if let Some(credential) = self.first_credential(creator) {
                    let reply = self
                        .call(
                            replica,
                            Method::GET,
                            &format!("/api/v1/tenants/{}/deployments", model.id),
                            Auth::Bearer(credential),
                            None,
                        )
                        .await?;
                    expect(&reply, "deployments-agree", |status| status == 200)?;
                    let listed = reply
                        .body
                        .get("items")
                        .and_then(Value::as_array)
                        .map(Vec::len);
                    if listed != Some(model.deployments.len()) {
                        return Err(Failure::new(
                            "deployments-agree",
                            format!(
                                "replica {replica} lists {listed:?} deployments of tenant {}, the model has {}",
                                model.id,
                                model.deployments.len()
                            ),
                        ));
                    }
                }
            }
        }
        for tenant in &self.tenants {
            let (Some(version), Some(credential), Some(access)) = (
                tenant.active,
                self.first_credential(tenant.creator),
                tenant.active_access(),
            ) else {
                continue;
            };
            let reply = self
                .call(
                    denied_replica,
                    Method::GET,
                    &format!("/api/v1/tenants/{}/deployments/{version}/config", tenant.id),
                    Auth::Bearer(credential),
                    None,
                )
                .await?;
            expect(&reply, "config-agrees", |status| status == 200)?;
            let stored: BTreeMap<String, String> = reply
                .body
                .pointer("/tenant/access")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|entry| entry.get("provider").and_then(Value::as_str) == Some("server"))
                .filter_map(|entry| {
                    // The server stores a server-provider email as either `email` or `subject`.
                    let email = ["email", "subject"]
                        .iter()
                        .find_map(|field| entry.get(*field).and_then(Value::as_str))?
                        .to_owned();
                    let role = entry.get("role")?.as_str()?.to_owned();
                    Some((email, role))
                })
                .collect();
            let expected: BTreeMap<String, String> = access
                .iter()
                .map(|(actor, role)| (actor.email(), role.name().to_owned()))
                .collect();
            if stored != expected {
                return Err(Failure::new(
                    "config-agrees",
                    format!(
                        "the stored configuration of {} v{version} grants {stored:?}, the model expects {expected:?}; the server said {}",
                        tenant.id, reply.body
                    ),
                ));
            }
            if !stored
                .values()
                .any(|role| role == Role::Administrator.name())
            {
                return Err(Failure::new(
                    "always-administrable",
                    format!(
                        "the active configuration of {} has no administrator",
                        tenant.id
                    ),
                ));
            }
        }
        for (actor, credential) in &self.signed_out {
            for replica in 0..self.replicas.len() {
                let reply = self
                    .call(
                        replica,
                        Method::GET,
                        "/api/v1/tenants",
                        Auth::Bearer(credential),
                        None,
                    )
                    .await?;
                if reply.status != 401 {
                    return Err(Failure::new(
                        "sign-out-immediate",
                        format!(
                            "a session of {actor:?} signed out returned {} on replica {replica}",
                            reply.status
                        ),
                    ));
                }
            }
        }
        Ok(())
    }
}

impl World {
    /// Sessions the server shouldn't accept as they stand: each is probed once,
    /// and the answer must match what the IdP and the clock say. A session too
    /// old, or one the IdP refused, has ended for good; one that needs a refresh
    /// while the IdP is down is a `503` and survives the outage.
    async fn check_sessions(&mut self) -> Result<(), Failure> {
        let replica = self.steps % self.replicas.len();
        let mut probes = Vec::new();
        for (actor, sessions) in &self.actors {
            for (position, session) in sessions.iter().enumerate() {
                if !self.usable(*actor, session) {
                    probes.push((*actor, position, self.age(session)));
                }
            }
        }
        let mut ending = Vec::new();
        for (actor, position, age) in probes {
            let Some(session) = self
                .actors
                .get(&actor)
                .and_then(|sessions| sessions.get(position))
            else {
                continue;
            };
            let reply = self
                .call(
                    replica,
                    Method::GET,
                    "/api/v1/tenants",
                    Auth::Bearer(&session.credential),
                    None,
                )
                .await?;
            let code = reply.body.get("code").and_then(Value::as_str);
            if age > MAX_SESSION_AGE {
                if reply.status != 401 {
                    return Err(Failure::new(
                        "session-too-old",
                        format!(
                            "a session of {actor:?} {age}s old returned {} on replica {replica}",
                            reply.status
                        ),
                    ));
                }
                self.coverage.insert("session-too-old");
                ending.push((actor, position));
            } else if self.shared.idp.is_down() {
                if reply.status != 503 || code != Some("idp-unavailable") {
                    return Err(Failure::new(
                        "idp-outage",
                        format!(
                            "a session of {actor:?} needing a refresh ({age}s) returned {} {} while the IdP is down",
                            reply.status, reply.body
                        ),
                    ));
                }
                self.coverage.insert("idp-unavailable");
            } else {
                if reply.status != 401 {
                    return Err(Failure::new(
                        "sessions-follow-idp",
                        format!(
                            "a session of {actor:?}, whom the IdP removed, returned {} after {age}s on replica {replica}",
                            reply.status
                        ),
                    ));
                }
                self.coverage.insert("idp-refused");
                ending.push((actor, position));
            }
        }
        let (refreshes, refusals) = self.shared.idp.counts();
        if refreshes > 0 {
            self.coverage.insert("session-refreshed");
        }
        if refusals > 0 {
            self.coverage.insert("refresh-refused");
        }
        for (actor, position) in ending.into_iter().rev() {
            if let Some(sessions) = self.actors.get_mut(&actor) {
                let session = sessions.remove(position);
                self.ended.push((actor, session.credential));
            }
        }
        for (actor, credential) in &self.ended {
            let reply = self
                .call(
                    replica,
                    Method::GET,
                    "/api/v1/tenants",
                    Auth::Bearer(credential),
                    None,
                )
                .await?;
            if reply.status != 401 {
                return Err(Failure::new(
                    "session-ended",
                    format!(
                        "an ended session of {actor:?} returned {} on replica {replica}",
                        reply.status
                    ),
                ));
            }
        }
        Ok(())
    }
}

impl World {
    /// Sends an unauthenticated request to a replica's Android management routes.
    async fn mdm(&self, replica: usize, path: &str, body: &Value) -> Result<Reply, Failure> {
        self.mdm_bytes(replica, path, bytes::Bytes::from(body.to_string()), None)
            .await
    }

    /// Sends `body` to a replica's management routes. With `opener`, a sealed
    /// response is opened with the request's response key first.
    async fn mdm_bytes(
        &self,
        replica: usize,
        path: &str,
        body: bytes::Bytes,
        opener: Option<(&[u8; 32], &[u8; 32])>,
    ) -> Result<Reply, Failure> {
        let replica = self.replica(replica);
        let label = format!("POST {path} on replica {replica} (management)");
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
            &Method::POST,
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

    async fn complete(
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
    async fn enroll_android(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        shared: bool,
        twist: EnrollTwist,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let model = &self.tenants[tenant];
        let id = model.id.clone();
        let tenant_id =
            TenantId::parse(&id).map_err(|error| Failure::new("setup", format!("{error:?}")))?;
        let Some(token) = self
            .shared
            .depot
            .tenant_enrollment_token(&tenant_id)
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?
        else {
            return Ok(Outcome::Skipped);
        };
        let active = model
            .active
            .and_then(|version| model.deployment(version))
            .cloned();
        let enrolled = model.devices.len();
        let start = EnrollmentStart {
            key: DeviceKey::generate_from(&*self.shared.entropy),
            mode: ManagementMode::DeviceOwner,
            token: Some(token),
            email: None,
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
        let replies = match twist {
            EnrollTwist::ConcurrentComplete => {
                let (one, two) = tokio::join!(
                    self.complete(replica, &id, &session, &start.key),
                    self.complete(other, &id, &session, &start.key),
                );
                self.coverage.insert("concurrent-completion");
                vec![one?, two?]
            }
            EnrollTwist::CompleteTwice => {
                let one = self.complete(replica, &id, &session, &start.key).await?;
                let two = self.complete(other, &id, &session, &start.key).await?;
                self.coverage.insert("completion-retried");
                vec![one, two]
            }
            EnrollTwist::None | EnrollTwist::CompleteEarly => {
                vec![self.complete(replica, &id, &session, &start.key).await?]
            }
        };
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
            id: device,
            user: (!shared).then_some(actor),
            key: start.key,
            enrolled,
            sequence: 0,
            checked_in: false,
        });
        self.coverage.insert(if shared {
            "enrolled-shared"
        } else {
            "enrolled-self"
        });
        Ok(Outcome::Applied)
    }

    /// An enrolled Android device syncs with an authenticated envelope. With
    /// `replay`, the same envelope is sent again to another replica, which
    /// must refuse it.
    async fn check_in(
        &mut self,
        replica: usize,
        tenant: usize,
        device: usize,
        replay: bool,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let count = self.tenants[tenant].devices.len();
        if count == 0 {
            return Ok(Outcome::Skipped);
        }
        let index = device % count;
        let model = self.tenants[tenant].devices[index].clone();
        let sequence = model.sequence + 1;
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
            command_acks: Vec::new(),
        };
        let plaintext = serde_json::to_vec(&request)
            .map_err(|error| Failure::new("setup", error.to_string()))?;
        let mut rng = EntropyRng::new(&*self.shared.entropy);
        let mut prepared = envelope::prepare_device_request(
            &mut rng,
            &model.enrolled.server_public_key_spki_b64,
            &model.enrolled.tenant_id,
            &model.enrolled.device_id,
            &model.enrolled.server_key_id,
            "POST",
            &path,
            self.shared.clock.now(),
            sequence,
            &plaintext,
        )
        .map_err(|error| Failure::new("envelope", format!("{error:?}")))?;
        let signature = model.key.sign(&prepared.signature_message);
        envelope::finish_device_request(&mut prepared, &signature);
        let body = bytes::Bytes::from(
            serde_json::to_vec(&prepared.request)
                .map_err(|error| Failure::new("setup", error.to_string()))?,
        );
        let opener = Some((&prepared.response_key, &prepared.context_hash));
        let reply = self.mdm_bytes(replica, &path, body.clone(), opener).await?;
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
        let stored = &mut self.tenants[tenant].devices[index];
        stored.sequence = sequence;
        stored.checked_in = true;
        self.coverage.insert("check-in");
        Ok(Outcome::Applied)
    }

    /// The devices each tenant lists match the model: the same IDs, recorded
    /// against the approver or nobody.
    async fn check_devices(&self, replica: usize) -> Result<(), Failure> {
        for model in &self.tenants {
            let Some(admin) = model.active_access().and_then(|access| {
                access
                    .iter()
                    .find(|(_, role)| **role == Role::Administrator)
                    .map(|(actor, _)| *actor)
            }) else {
                continue;
            };
            let Some(credential) = self.first_credential(admin) else {
                continue;
            };
            let reply = self
                .call(
                    replica,
                    Method::GET,
                    &format!("/api/v1/tenants/{}/devices", model.id),
                    Auth::Bearer(credential),
                    None,
                )
                .await?;
            expect(&reply, "devices-agree", |status| status == 200)?;
            let listed: BTreeSet<String> = reply
                .body
                .get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|item| item.get("state").and_then(Value::as_str) == Some("enrolled"))
                .filter_map(|item| item.get("id").and_then(Value::as_str).map(str::to_owned))
                .collect();
            let expected: BTreeSet<String> = model
                .devices
                .iter()
                .map(|device| device.id.clone())
                .collect();
            if listed != expected {
                return Err(Failure::new(
                    "devices-agree",
                    format!(
                        "replica {replica} lists devices {listed:?} in {}, the model has {expected:?}",
                        model.id
                    ),
                ));
            }
            for device in &model.devices {
                let detail = self
                    .call(
                        replica,
                        Method::GET,
                        &format!("/api/v1/tenants/{}/devices/{}", model.id, device.id),
                        Auth::Bearer(credential),
                        None,
                    )
                    .await?;
                expect(&detail, "devices-agree", |status| status == 200)?;
                let user = detail.body.get("user").filter(|user| !user.is_null());
                let matches = match (device.user, user) {
                    (None, None) => true,
                    (Some(actor), Some(user)) => user.to_string().contains(&actor.email()),
                    _ => false,
                };
                let checked_in = detail
                    .body
                    .get("last_check_in_at")
                    .is_some_and(|at| !at.is_null());
                if checked_in != device.checked_in {
                    return Err(Failure::new(
                        "check-in",
                        format!(
                            "device {} shows last_check_in_at {:?}, the model says checked in: {}",
                            device.id,
                            detail.body.get("last_check_in_at"),
                            device.checked_in
                        ),
                    ));
                }
                if !matches {
                    return Err(Failure::new(
                        "device-user",
                        format!(
                            "device {} is recorded against {user:?}, the model expects {:?}",
                            device.id, device.user
                        ),
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Whether an approval decision approved.
fn approved(reply: &Reply) -> bool {
    (200..300).contains(&reply.status) && reply.body == json!("approved")
}

fn expect(reply: &Reply, property: &'static str, ok: impl Fn(u16) -> bool) -> Result<(), Failure> {
    if ok(reply.status) {
        Ok(())
    } else {
        Err(Failure::new(
            property,
            format!("status {} with body {}", reply.status, reply.body),
        ))
    }
}

fn expect_denied(reply: &Reply, property: &'static str) -> Result<(), Failure> {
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

/// A configuration whose access grants `access`, on the server's provider.
fn config_json(
    tenant: &str,
    access: &BTreeMap<Actor, Role>,
    max_devices: Option<u32>,
    android: bool,
) -> Value {
    let entries: Vec<Value> = access
        .iter()
        .map(|(actor, role)| {
            json!({ "provider": "server", "email": actor.email(), "role": role.name() })
        })
        .collect();
    let mut config = json!({ "tenant": { "id": tenant, "name": TENANT_NAME, "access": entries } });
    if let Some(max_devices) = max_devices {
        config["tenant"]["max_devices"] = json!(max_devices);
    }
    if android {
        config["tenant"]["android"] =
            json!({ "enrollment": { "mode": ManagementMode::DeviceOwner.as_str() } });
    }
    config
}
