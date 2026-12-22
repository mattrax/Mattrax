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

use crate::actions::{Action, Actor, Grant, Role};
use crate::seams::{Background, RefuseEgress, MemStorage, VirtualClock, SimEntropy};

/// The public URL the replicas answer for. DPoP proofs name it.
pub const PUBLIC_URL: &str = "http://mattrax.test";
const SSO_ISSUER: &str = "https://sso.example.test";
const CRYPTO_KEY: [u8; 32] = [7; 32];
const TENANT_NAME: &str = "Acme";
const EVIL_ORIGIN: &str = "https://evil.example";
const SESSION_COOKIE: &str = "__Host-mattrax_session";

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
            Some(step) => write!(f, "{} failed at step {step}: {}", self.property, self.detail),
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
}

#[derive(Clone, Debug)]
pub(crate) struct DeploymentModel {
    pub version: u32,
    pub access: BTreeMap<Actor, Role>,
}

impl TenantModel {
    /// The access the active configuration grants, if there is one.
    pub fn active_access(&self) -> Option<&BTreeMap<Actor, Role>> {
        self.deployment(self.active?).map(|deployment| &deployment.access)
    }

    pub fn deployment(&self, version: u32) -> Option<&DeploymentModel> {
        self.deployments.iter().find(|deployment| deployment.version == version)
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
    pub body: Value,
}

struct Replica {
    state: Arc<ApiState>,
    router: ruse::Router,
}

impl Replica {
    fn new(state: Arc<ApiState>) -> Self {
        let router = app_router(&state);
        Self { state, router }
    }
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
}

impl Shared {
    fn state(&self) -> Result<Arc<ApiState>, Failure> {
        let seams = Seams {
            clock: Arc::clone(&self.clock),
            entropy: Arc::clone(&self.entropy),
            egress: Arc::new(RefuseEgress),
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
    /// Each actor's live sessions. Never empty.
    actors: BTreeMap<Actor, Vec<Credential>>,
    /// Sessions that were signed out. None of them may ever work again.
    signed_out: Vec<(Actor, Credential)>,
    /// Every session secret ever issued. No response may contain one.
    secrets: Vec<String>,
    pub(crate) tenants: Vec<TenantModel>,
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
        settings.sso_oidc_issuer = Some(SSO_ISSUER.to_owned());
        settings.sso_oidc_client_id = Some("mattrax".to_owned());
        settings.login_claim = Some("email_domain=example.test".to_owned());
        let shared = Shared {
            settings,
            storage: Arc::new(MemStorage::default()),
            depot,
            clock,
            entropy,
            background: Arc::new(Background::default()),
        };
        let mut built = Vec::new();
        for _ in 0..replicas.max(1) {
            built.push(Replica::new(shared.state()?));
        }
        let mut world = Self {
            shared,
            replicas: built,
            actors: BTreeMap::new(),
            signed_out: Vec::new(),
            secrets: Vec::new(),
            tenants: Vec::new(),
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

    async fn sign_in(&mut self, actor: Actor) -> Result<(), Failure> {
        let key = DpopKey::generate_from(&*self.shared.entropy);
        let email = Email::parse(actor.email())
            .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
        let state = Arc::clone(&self.replicas[0].state);
        let claims = json!({ "sub": email.as_str(), "email": email.as_str(), "email_verified": true });
        let identity = sessions::identity_from_claims(
            &state.server_provider.identity,
            email.as_str(),
            &claims,
            true,
        );
        let secret = sessions::create(&state, &identity, "server", Some(key.thumbprint()), None)
            .await
            .map_err(|error| Failure::new("sign-in", format!("{error:?}")))?;
        self.secrets.push(secret.clone());
        self.actors
            .entry(actor)
            .or_default()
            .push(Credential { secret, key });
        Ok(())
    }

    fn replica(&self, index: usize) -> usize {
        index % self.replicas.len()
    }

    pub(crate) fn credentials(&self, actor: Actor) -> &[Credential] {
        self.actors.get(&actor).map_or(&[], Vec::as_slice)
    }

    fn first_credential(&self, actor: Actor) -> Option<&Credential> {
        self.credentials(actor).first()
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
        self.shared.clock.now().to_offset_date_time().unix_timestamp()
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
        let response = request.send().await;
        let text = response.text();
        let status = response.status.as_u16();
        let label = format!("{method} {path} on replica {replica}");
        if status >= 500 {
            return Err(Failure::new("no-5xx", format!("{label} returned {status}: {text}")));
        }
        for secret in &self.secrets {
            if text.contains(secret.as_str()) {
                return Err(Failure::new("no-secret-echo", format!("{label} echoed a session secret")));
            }
        }
        Ok(Reply {
            status,
            body: serde_json::from_str(&text).unwrap_or(Value::Null),
        })
    }

    /// Applies one action, then drains the server's background work.
    pub async fn act(&mut self, action: &Action) -> Result<Outcome, Failure> {
        let outcome = match action {
            Action::SignIn { actor } => {
                self.sign_in(*actor).await?;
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
            } => self.deploy(*actor, *replica, *tenant, grants).await?,
            Action::Approve {
                actor,
                replica,
                tenant,
                version,
                force,
            } => self.approve(*actor, *replica, *tenant, *version, *force).await?,
            Action::ConcurrentApprove {
                tenant,
                first,
                second,
                replicas,
            } => self.concurrent_approve(*tenant, *first, *second, *replicas).await?,
            Action::CrossSiteWrite {
                actor,
                replica,
                tenant,
                index,
            } => self.cross_site_write(*actor, *replica, *tenant, *index).await?,
            Action::Restart { replica } => {
                let index = self.replica(*replica);
                let state = self.shared.state()?;
                self.replicas[index] = Replica::new(state);
                self.coverage.insert("restart");
                Outcome::Applied
            }
            Action::Advance { seconds } => {
                tokio::time::advance(Duration::from_secs((*seconds).clamp(1, 240))).await;
                Outcome::Applied
            }
        };
        self.shared.background.settle().await;
        self.steps += 1;
        Ok(outcome)
    }

    async fn sign_out(&mut self, actor: Actor, replica: usize, index: usize) -> Result<Outcome, Failure> {
        let count = self.credentials(actor).len();
        if count < 2 {
            return Ok(Outcome::Skipped);
        }
        let credential = self
            .actors
            .get_mut(&actor)
            .map(|credentials| credentials.remove(index % count))
            .ok_or_else(|| Failure::new("setup", "actor has no sessions"))?;
        let reply = self
            .call(replica, Method::DELETE, "/auth/session", Auth::Bearer(&credential), None)
            .await?;
        expect(&reply, "sign-out", |status| (200..300).contains(&status))?;
        self.signed_out.push((actor, credential));
        self.coverage.insert("sign-out");
        Ok(Outcome::Applied)
    }

    async fn create_tenant(&mut self, actor: Actor, replica: usize, tenant: usize) -> Result<Outcome, Failure> {
        let existing = self.tenant(tenant);
        let id = match existing {
            Some(index) => self.tenants[index].id.clone(),
            None => self.replicas[0].state.new_id::<TenantId>().as_str().to_owned(),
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
                expect(&reply, "tenant-create", |status| (200..300).contains(&status))?;
                self.tenants.push(TenantModel {
                    id,
                    creator: actor,
                    deployments: vec![DeploymentModel {
                        version: 1,
                        access: BTreeMap::from([(actor, Role::Administrator)]),
                    }],
                    active: Some(1),
                });
            }
            Some(index) if self.tenants[index].creator == actor => {
                expect(&reply, "tenant-create", |status| (200..300).contains(&status))?;
                self.coverage.insert("tenant-retry");
            }
            Some(_) => {
                expect_error(&reply, StatusCode::CONFLICT, "tenant-id-taken")?;
                self.coverage.insert("tenant-id-taken");
            }
        }
        Ok(Outcome::Applied)
    }

    async fn deploy(&mut self, actor: Actor, replica: usize, tenant: usize, grants: &[Grant]) -> Result<Outcome, Failure> {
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
                Some(json!({ "config": config_json(&id, &access), "message": "simulation" })),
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
            self.tenants[tenant].deployments.push(DeploymentModel { version, access });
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

    async fn approve(&mut self, actor: Actor, replica: usize, tenant: usize, version: u32, force: bool) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let allowed = self.role_of(actor, tenant) == Some(Role::Administrator);
        let reply = self.approve_request(replica, tenant, version, actor, force).await?;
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
                format!("{actor:?} approved v{version} out of its own access and got {} {}", reply.status, reply.body),
            ));
        }
        if (200..300).contains(&reply.status) {
            self.tenants[tenant].active = Some(version);
        } else if reply.status == 409 && self.tenants[tenant].active == Some(version) && code == Some("already-active") {
            self.coverage.insert("already-active");
        } else if reply.status == 409 && !force && code == Some("unacknowledged-warnings") {
            self.coverage.insert("warnings-need-force");
        } else {
            return Err(Failure::new("approve", format!("approve v{version} returned {} {}", reply.status, reply.body)));
        }
        Ok(Outcome::Applied)
    }

    async fn concurrent_approve(&mut self, tenant: usize, first: u32, second: u32, replicas: (usize, usize)) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let model = &self.tenants[tenant];
        if first == second || model.deployment(first).is_none() || model.deployment(second).is_none() {
            return Ok(Outcome::Skipped);
        }
        let creator = model.creator;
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
                return Err(Failure::new("concurrent-approve", format!("approve v{version} raced and returned {} {}", reply.status, reply.body)));
            }
        }
        self.coverage.insert("concurrent-approve");
        let observed = self.observed_active(a, tenant).await?;
        if observed != Some(first) && observed != Some(second) {
            return Err(Failure::new(
                "activation-atomic",
                format!("after racing approvals of v{first} and v{second}, the tenant is on {observed:?}"),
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
            .call(replica, Method::GET, &format!("/api/v1/tenants/{id}"), Auth::Bearer(credential), None)
            .await?;
        expect(&reply, "activation-atomic", |status| status == 200)?;
        Ok(reply
            .body
            .pointer("/tenant/active_deployment")
            .and_then(Value::as_u64)
            .and_then(|version| u32::try_from(version).ok()))
    }

    async fn cross_site_write(&mut self, actor: Actor, replica: usize, tenant: usize, index: usize) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let count = self.credentials(actor).len();
        if count == 0 {
            return Ok(Outcome::Skipped);
        }
        let credential = self.credentials(actor)[index % count].clone();
        let id = self.tenants[tenant].id.clone();
        let access = BTreeMap::from([(self.tenants[tenant].creator, Role::Administrator)]);
        let reply = self
            .call(
                replica,
                Method::POST,
                &format!("/api/v1/tenants/{id}/deployments"),
                Auth::Cookie(&credential, EVIL_ORIGIN),
                Some(json!({ "config": config_json(&id, &access), "message": "cross-site" })),
            )
            .await?;
        if (200..300).contains(&reply.status) {
            return Err(Failure::new(
                "csrf",
                format!("a cross-site write from {EVIL_ORIGIN} returned {}", reply.status),
            ));
        }
        self.coverage.insert("cross-site-refused");
        Ok(Outcome::Applied)
    }

    /// The properties checked after every step. They read the world through the
    /// same request path as any client, so the answers are the server's.
    pub async fn check(&self) -> Result<(), Failure> {
        for replica in 0..self.replicas.len() {
            for actor in Actor::ALL {
                let Some(credential) = self.first_credential(actor) else {
                    continue;
                };
                let reply = self
                    .call(replica, Method::GET, "/api/v1/tenants", Auth::Bearer(credential), None)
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
                        format!("replica {replica} lists {listed:?} to {actor:?}, the active configurations grant {expected:?}"),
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
                                format!("replica {replica} reports tenant {} on {observed:?}, the model expects {:?}", model.id, model.active),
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
                            format!("replica {replica} lists {listed:?} deployments of tenant {}, the model has {}", model.id, model.deployments.len()),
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
                    format!("the stored configuration of {} v{version} grants {stored:?}, the model expects {expected:?}; the server said {}", tenant.id, reply.body),
                ));
            }
            if !stored.values().any(|role| role == Role::Administrator.name()) {
                return Err(Failure::new(
                    "always-administrable",
                    format!("the active configuration of {} has no administrator", tenant.id),
                ));
            }
        }
        for (actor, credential) in &self.signed_out {
            for replica in 0..self.replicas.len() {
                let reply = self
                    .call(replica, Method::GET, "/api/v1/tenants", Auth::Bearer(credential), None)
                    .await?;
                if reply.status != 401 {
                    return Err(Failure::new(
                        "sign-out-immediate",
                        format!("a session of {actor:?} signed out returned {} on replica {replica}", reply.status),
                    ));
                }
            }
        }
        Ok(())
    }
}

fn expect(reply: &Reply, property: &'static str, ok: impl Fn(u16) -> bool) -> Result<(), Failure> {
    if ok(reply.status) {
        Ok(())
    } else {
        Err(Failure::new(property, format!("status {} with body {}", reply.status, reply.body)))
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
        Err(Failure::new("tenant-id-taken", format!("status {} code {actual:?}, expected {status} {code}", reply.status)))
    }
}

/// A configuration whose access grants `access`, on the server's provider.
fn config_json(tenant: &str, access: &BTreeMap<Actor, Role>) -> Value {
    let entries: Vec<Value> = access
        .iter()
        .map(|(actor, role)| {
            json!({ "provider": "server", "email": actor.email(), "role": role.name() })
        })
        .collect();
    json!({ "tenant": { "id": tenant, "name": TENANT_NAME, "access": entries } })
}
