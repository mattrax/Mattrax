//! Cloud Services, in process: Mattrax SSO through its IdP, what `mttx` calls
//! with a Mattrax account (the device sign-in, the session and sign-out, ID
//! tokens and creation grants), and the server's connection (`cloud.rs`).
//! People act on it directly, as a browser on mattrax.app would: approving a
//! device sign-in, claiming the server, opening a tenant's billing.
#![expect(
    clippy::disallowed_types,
    reason = "the lock guards plain data and is never held across an await"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use mttx_domain::{Clock, Entropy};
use mttx_egress::{ConnectFuture, Egress, Policy, Request, Response, SendFuture, WebSocketRequest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::actions::{Action, Actor, Extras, Role};
use crate::idp::SimIdp;
use crate::trial::Prng;
use crate::world::Auth;
use crate::world::{
    Ctx, Failure, Outcome, PUBLIC_URL, Provider, SERVICES_HOST, SERVICES_URL, ServicesMode, World,
};
use mttx_services_sdk::{
    Authorize, AuthorizeReply, CloudRequest, Outcome as CloudOutcome, SetLimit, Usage, UsageReply,
};

const AUTH_PREFIX: &str = "/services/auth";
/// Where `mttx` asks for an ID token for a server.
const ID_TOKEN_PATH: &str = "/services/api/id-token";
/// Where `mttx` asks for a creation grant.
const TENANT_GRANTS_PATH: &str = "/services/api/tenant-grants";
/// How long a device sign-in code lasts.
const DEVICE_CODE_TTL_SECONDS: i64 = 30 * 60;
/// How long ID tokens and grants Cloud Services mints are reported to last.
const MINTED_TTL_SECONDS: i64 = 300;

/// A row of Better Auth's device codes.
#[derive(Clone, Debug)]
struct DeviceCode {
    device_code: String,
    user_code: String,
    /// Who approved it on mattrax.app.
    user: Option<String>,
    denied: bool,
    expires_at: i64,
}

#[derive(Debug, Default)]
pub(crate) struct State {
    pub(crate) down: bool,
    devices: Vec<DeviceCode>,
    /// Account session tokens, and whose they are.
    accounts: BTreeMap<String, String>,
}

type Answer = (StatusCode, Value);

fn error(status: StatusCode, code: &str, message: &str) -> Answer {
    (status, json!({ "code": code, "message": message }))
}

fn invalid(message: &str) -> Answer {
    error(StatusCode::BAD_REQUEST, "invalid_request", message)
}

/// A bare `http` or `https` origin. The Worker allows `http` only on loopback,
/// but the world's server answers on `http://mattrax.test`.
fn server_origin(value: &str) -> Option<String> {
    let url = url::Url::parse(value).ok()?;
    let bare = url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && (url.path() == "/" || url.path().is_empty())
        && matches!(url.scheme(), "http" | "https");
    let origin = url.origin().ascii_serialization();
    (bare && origin == value.trim_end_matches('/')).then_some(origin)
}

fn header<'a>(request: &'a Request, name: &str) -> Option<&'a str> {
    request
        .headers
        .get(name)
        .and_then(|value| value.to_str().ok())
}

/// Why Cloud Services gave no creation grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GrantRefused {
    /// Its API is down.
    Down,
    /// The account may not create tenants on the server (`403 not_allowed`).
    NotAllowed,
}

/// A Mattrax account, as Cloud Services matches it against published access.
pub(crate) fn account(user: &str) -> mttx_services_sdk::Account {
    mttx_services_sdk::Account {
        id: user.to_owned(),
        email: user.to_owned(),
        email_verified: true,
    }
}

/// Cloud Services and mattrax.app, in process.
pub(crate) struct ServicesFake {
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) entropy: Arc<dyn Entropy>,
    /// Mattrax SSO: the people's IdP when they sign in through `mattrax`.
    pub(crate) mattrax: Arc<SimIdp>,
    state: Mutex<State>,
    /// The server connection's Durable Object and Cloud Services' rows.
    pub(crate) cloud: Mutex<crate::cloud::Cloud>,
    pub(crate) me: Weak<ServicesFake>,
}

impl ServicesFake {
    fn new(ctx: &Ctx<'_>) -> Arc<Self> {
        let mattrax = match ctx.config.provider {
            Provider::Mattrax => Arc::clone(ctx.idp),
            Provider::Tenant => Arc::new(SimIdp::with_issuer(
                SERVICES_URL,
                PUBLIC_URL,
                Arc::clone(ctx.clock),
                Arc::clone(ctx.entropy),
            )),
        };
        let mut cloud = crate::cloud::Cloud::default();
        cloud.hosted_world = ctx.config.services == ServicesMode::Cloud;
        Arc::new_cyclic(|me| Self {
            clock: Arc::clone(ctx.clock),
            entropy: Arc::clone(ctx.entropy),
            mattrax,
            state: Mutex::new(State::default()),
            cloud: Mutex::new(cloud),
            me: me.clone(),
        })
    }

    pub(crate) fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) -> i64 {
        self.clock.now().to_offset_date_time().unix_timestamp()
    }

    fn random_id(&self, prefix: &str) -> String {
        let mut bytes = [0_u8; 16];
        self.entropy.fill_bytes(&mut bytes);
        format!("{prefix}_{}", URL_SAFE_NO_PAD.encode(bytes))
    }

    fn new_code(&self) -> String {
        const BASE32: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        let mut bytes = [0_u8; 12];
        self.entropy.fill_bytes(&mut bytes);
        let letters: Vec<char> = bytes
            .iter()
            .map(|byte| char::from(BASE32[usize::from(*byte) % BASE32.len()]))
            .collect();
        letters
            .chunks(4)
            .map(|chunk| chunk.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join("-")
    }

    fn answer(&self, request: &Request) -> Result<Answer, mttx_egress::Error> {
        let path = request.url.path();
        if path.starts_with(&format!("{AUTH_PREFIX}/"))
            || path == ID_TOKEN_PATH
            || path == TENANT_GRANTS_PATH
        {
            return Ok(self.account_api(request));
        }
        self.mattrax.answer(request)
    }

    /// What `mttx` calls with a Mattrax account: Better Auth's device
    /// sign-in, session and sign-out, and the ID tokens and creation grants
    /// an account's bearer token gets.
    fn account_api(&self, request: &Request) -> Answer {
        let mut state = self.state();
        if state.down {
            return error(
                StatusCode::SERVICE_UNAVAILABLE,
                "services_unavailable",
                "Mattrax Cloud Services is having an issue, try again.",
            );
        }
        let now = self.now();
        let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
        let field = |name: &str| body.get(name).and_then(Value::as_str).map(str::to_owned);
        let token = header(request, "authorization")
            .and_then(|value| value.strip_prefix("Bearer "))
            .map(str::to_owned);
        let user = token
            .as_ref()
            .and_then(|token| state.accounts.get(token).cloned())
            .filter(|user| self.mattrax.is_active(user));
        let oauth = |code: &str| (StatusCode::BAD_REQUEST, json!({ "error": code }));
        let unauthorized = || {
            error(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "Sign in to continue.",
            )
        };
        match (&request.method, request.url.path()) {
            (&Method::POST, "/services/auth/device/code") => {
                if field("client_id").as_deref() != Some(mttx_client::services::CLIENT_ID) {
                    return oauth("invalid_client");
                }
                let device = DeviceCode {
                    device_code: self.random_id("dc"),
                    user_code: self.new_code(),
                    user: None,
                    denied: false,
                    expires_at: now + DEVICE_CODE_TTL_SECONDS,
                };
                let answer = json!({
                    "device_code": device.device_code,
                    "user_code": device.user_code,
                    "verification_uri": "/services/device",
                    "verification_uri_complete": format!("/services/device?user_code={}", device.user_code),
                    "expires_in": DEVICE_CODE_TTL_SECONDS,
                    "interval": 5,
                });
                state.devices.push(device);
                (StatusCode::OK, answer)
            }
            (&Method::POST, "/services/auth/device/token") => {
                let Some(index) = field("device_code").and_then(|code| {
                    state
                        .devices
                        .iter()
                        .position(|device| device.device_code == code)
                }) else {
                    return oauth("invalid_grant");
                };
                let device = state.devices[index].clone();
                if device.expires_at <= now {
                    return oauth("expired_token");
                }
                if device.denied {
                    state.devices.remove(index);
                    return oauth("access_denied");
                }
                let Some(user) = device.user else {
                    return oauth("authorization_pending");
                };
                state.devices.remove(index);
                let token = self.random_id("bat");
                state.accounts.insert(token.clone(), user);
                (
                    StatusCode::OK,
                    json!({ "access_token": token, "token_type": "Bearer", "expires_in": 604_800, "scope": "" }),
                )
            }
            (&Method::GET, "/services/auth/get-session") => match user {
                Some(user) => (
                    StatusCode::OK,
                    json!({
                        "session": { "userId": user },
                        "user": { "id": user, "email": user, "emailVerified": true },
                    }),
                ),
                None => (StatusCode::OK, Value::Null),
            },
            (&Method::POST, "/services/auth/sign-out") => {
                match token.and_then(|token| state.accounts.remove(&token)) {
                    Some(_) => (StatusCode::OK, json!({ "success": true })),
                    None => error(
                        StatusCode::BAD_REQUEST,
                        "FAILED_TO_GET_SESSION",
                        "Failed to get session",
                    ),
                }
            }
            (&Method::POST, ID_TOKEN_PATH) => {
                let Some(user) = user else {
                    return unauthorized();
                };
                let Some(audience) = field("audience").and_then(|value| server_origin(&value))
                else {
                    return invalid("The audience must be a Mattrax server origin.");
                };
                (
                    StatusCode::OK,
                    json!({
                        "id_token": self.mattrax.exchange_token(&user, &audience),
                        "expires_at": now + MINTED_TTL_SECONDS,
                    }),
                )
            }
            (&Method::POST, TENANT_GRANTS_PATH) => {
                let Some(user) = user else {
                    return unauthorized();
                };
                let (Some(server), Some(tenant)) = (
                    field("server").and_then(|value| server_origin(&value)),
                    field("tenant_id"),
                ) else {
                    return invalid("The server and tenant ID are required.");
                };
                let Some(key) = self.cloud().grant_key(&account(&user), &server) else {
                    return error(
                        StatusCode::FORBIDDEN,
                        "not_allowed",
                        "Only the account that claimed this server, or an account with tenants:write on one of its tenants, can create tenants on it.",
                    );
                };
                (
                    StatusCode::OK,
                    json!({
                        "grant": self.mattrax.creation_grant(&user, &server, &key, &tenant),
                        "expires_at": now + MINTED_TTL_SECONDS,
                    }),
                )
            }
            _ => error(StatusCode::NOT_FOUND, "not_found", "Not found."),
        }
    }

    /// The person signed in as `user` on mattrax.app approves or denies the
    /// device sign-in showing `user_code`.
    pub(crate) fn decide_device(&self, user_code: &str, user: &str, approve: bool) {
        let mut state = self.state();
        if let Some(device) = state
            .devices
            .iter_mut()
            .find(|device| device.user_code == user_code)
        {
            if approve {
                device.user = Some(user.to_owned());
            } else {
                device.denied = true;
            }
        }
    }

    /// Whether `user` can sign in to mattrax.app: Mattrax SSO still knows them.
    pub(crate) fn account_active(&self, user: &str) -> bool {
        self.mattrax.is_active(user)
    }

    /// Whose account session `token` is, if it's live.
    pub(crate) fn account_user(&self, token: &str) -> Option<String> {
        self.state().accounts.get(token).cloned()
    }

    /// A creation grant for `tenant` on the world's server, as the browser
    /// flow hands it to the person signed in as `user`, if Cloud Services'
    /// rule lets them create tenants there.
    pub(crate) fn creation_grant(
        &self,
        user: &str,
        tenant: &str,
    ) -> Result<(String, String), GrantRefused> {
        if self.is_down() {
            return Err(GrantRefused::Down);
        }
        let key = self
            .cloud()
            .grant_key(&account(user), PUBLIC_URL)
            .ok_or(GrantRefused::NotAllowed)?;
        let grant = self.mattrax.creation_grant(user, PUBLIC_URL, &key, tenant);
        Ok((grant, key))
    }

    /// A token for `user`'s Mattrax account with `audience`, as Cloud
    /// Services mints it for `authorize`.
    pub(crate) fn authorize_token(&self, user: &str, audience: &str) -> String {
        self.mattrax.authorize_token(user, audience)
    }

    /// An ID token for `user`'s Mattrax account with `audience`, as Cloud
    /// Services mints it for `mttx` to exchange.
    pub(crate) fn id_token(&self, user: &str, audience: &str) -> String {
        self.mattrax.exchange_token(user, audience)
    }

    pub(crate) fn set_down(&self, down: bool) {
        self.state().down = down;
    }

    pub(crate) fn is_down(&self) -> bool {
        self.state().down
    }
}

impl Egress for ServicesFake {
    fn connect(&self, _policy: Policy, request: WebSocketRequest) -> ConnectFuture<'_> {
        self.upgrade(&request)
    }

    fn send(&self, _policy: Policy, request: Request) -> SendFuture<'_> {
        let answer = self.answer(&request);
        Box::pin(async move {
            let (status, body) = answer?;
            let mut headers = HeaderMap::new();
            headers.insert(
                http::header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            let body = if status == StatusCode::NO_CONTENT {
                Bytes::new()
            } else {
                Bytes::from(body.to_string())
            };
            Ok(Response {
                status,
                headers,
                body,
            })
        })
    }
}

/// This module's part of a world.
pub(crate) struct ServicesWorld {
    pub(crate) fake: Arc<ServicesFake>,
    /// The actor whose claim of the server Cloud Services accepted.
    pub(crate) claimer: Option<Actor>,
    /// Whether an impostor server key reports this server's origin.
    pub(crate) impostor: bool,
}

impl ServicesWorld {
    pub(crate) fn new(ctx: &Ctx<'_>) -> Self {
        let fake = ServicesFake::new(ctx);
        if ctx.config.services != ServicesMode::Off {
            ctx.net
                .register(SERVICES_HOST, Arc::clone(&fake) as Arc<dyn Egress>);
        }
        Self {
            fake,
            claimer: None,
            impostor: false,
        }
    }

    /// Whether Cloud Services' API is down, so a `503 services-unavailable`
    /// from the server has a cause.
    pub(crate) fn is_down(&self) -> bool {
        self.fake.is_down()
    }

    /// Whether Cloud Services can't vouch for anything it signed: its API or
    /// Mattrax SSO, which serves the keys, is down.
    pub(crate) fn unverifiable(&self) -> bool {
        self.fake.is_down() || self.fake.mattrax.is_down()
    }

    /// The key the world's replicas proved to Cloud Services.
    pub(crate) fn server_key(&self) -> Option<String> {
        self.fake.cloud().server_key.clone()
    }
}

/// This module's actions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ServicesAction {
    /// Cloud Services' API goes down or comes back.
    Outage { down: bool },
    /// Cloud Services closes the replica's socket. With `block`, it also
    /// refuses the replica's upgrades until `reconnect`: a partition.
    Disconnect {
        replica: usize,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        block: bool,
    },
    /// Cloud Services accepts the replica's upgrades again.
    Reconnect { replica: usize },
    /// The actor opens the claim URL the server logged, or a wrong code.
    Claim {
        actor: Actor,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        wrong_code: bool,
    },
    /// Another server key reports this server's origin, claimed by Mallory.
    Impostor,
    /// The actor opens the tenant's billing on mattrax.app. Checkout, when
    /// allowed, completes and the subscription starts.
    Billing { actor: Actor, tenant: usize },
    /// Stripe ends the tenant's subscription.
    Lapse { tenant: usize },
    /// The daily cron asks a hosted server for its usage.
    Usage,
    /// Cloud Services asks the server to authorize the actor with a token
    /// minted for another origin or, with `id_token`, with an ID token minted
    /// for `mttx` to exchange. The server must refuse both.
    ForgedAuthorize {
        actor: Actor,
        tenant: usize,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        id_token: bool,
    },
    /// Cloud Services fetches the origin's health endpoint and confirms the
    /// key that reported it.
    ConfirmOrigin,
    /// A misbehaving Cloud Services sends a self-hosted server a limit, which
    /// the server must ignore.
    StrayLimit { tenant: usize, limit: u32 },
    /// The actor has the server ask Cloud Services to sign an APNs request.
    SignApns {
        actor: Actor,
        replica: usize,
        tenant: usize,
    },
}

/// Labels a bounded run must reach.
pub(crate) const REQUIRED: &[&str] = &[
    "services-outage",
    "services-connected",
    "replica-disconnected",
    "server-claimed",
    "grant-not-allowed",
    "subscribed",
    "enrollment-limit-reached",
    "apns-signed",
    "usage-reported",
];

/// Picks one of this module's actions, or `None` when none applies now.
pub(crate) fn generate(prng: &mut Prng, world: &World) -> Option<Action> {
    if world.config().services == ServicesMode::Off {
        return None;
    }
    let actor = prng.pick(&Actor::ALL);
    let replica = prng.below(world.replicas());
    let tenant = prng.below(world.tenants.len().max(1));
    Some(Action::Services(match prng.below(100) {
        0..=9 => ServicesAction::Outage {
            down: prng.chance(30),
        },
        10..=21 => ServicesAction::Disconnect {
            replica,
            block: prng.chance(40),
        },
        22..=31 => ServicesAction::Reconnect { replica },
        32..=43 => ServicesAction::Claim {
            actor,
            wrong_code: prng.chance(20),
        },
        44..=45 => ServicesAction::Impostor,
        46..=61 => ServicesAction::Billing { actor, tenant },
        62..=69 => ServicesAction::Lapse { tenant },
        70..=76 => ServicesAction::Usage,
        77..=79 => ServicesAction::ForgedAuthorize {
            actor,
            tenant,
            id_token: prng.chance(50),
        },
        80..=82 if world.config().services == ServicesMode::SelfHosted => {
            ServicesAction::StrayLimit {
                tenant,
                limit: if prng.chance(50) { 1 } else { 2 },
            }
        }
        80..=82 => ServicesAction::ConfirmOrigin,
        83..=85 => ServicesAction::ConfirmOrigin,
        _ => ServicesAction::SignApns {
            actor,
            replica,
            tenant,
        },
    }))
}

/// Why a billing action was allowed, as the billing property judges it.
#[derive(Clone, Debug)]
pub(crate) enum BillingBasis {
    /// The server answered `authorize`.
    Authorized { allowed: bool },
    /// The server isn't connected: the last published access decided.
    Fallback { connected: bool },
}

impl World {
    pub(crate) async fn act_services(
        &mut self,
        action: &ServicesAction,
    ) -> Result<Outcome, Failure> {
        if self.config().services == ServicesMode::Off {
            return Ok(Outcome::Skipped);
        }
        match action {
            ServicesAction::Outage { down } => {
                self.services.fake.set_down(*down);
                if *down {
                    self.coverage.insert("services-outage");
                }
                Ok(Outcome::Applied)
            }
            ServicesAction::Disconnect { replica, block } => {
                let replica = self.replica(*replica);
                let mut cloud = self.services.fake.cloud();
                let dropped = cloud.drop_replica(replica);
                let blocked = *block && cloud.blocked.insert(replica);
                drop(cloud);
                if !dropped && !blocked {
                    return Ok(Outcome::Skipped);
                }
                self.coverage.insert("replica-disconnected");
                Ok(Outcome::Applied)
            }
            ServicesAction::Reconnect { replica } => {
                let replica = self.replica(*replica);
                if !self.services.fake.cloud().blocked.remove(&replica) {
                    return Ok(Outcome::Skipped);
                }
                self.coverage.insert("replica-unblocked");
                Ok(Outcome::Applied)
            }
            ServicesAction::Claim { actor, wrong_code } => self.claim(*actor, *wrong_code),
            ServicesAction::Impostor => {
                if self.services.impostor {
                    return Ok(Outcome::Skipped);
                }
                self.services
                    .fake
                    .cloud()
                    .add_impostor(PUBLIC_URL, &Actor::Mallory.email());
                self.services.impostor = true;
                self.coverage.insert("impostor-origin");
                Ok(Outcome::Applied)
            }
            ServicesAction::Billing { actor, tenant } => self.billing(*actor, *tenant).await,
            ServicesAction::Lapse { tenant } => self.lapse(*tenant).await,
            ServicesAction::Usage => self.usage().await,
            ServicesAction::ForgedAuthorize {
                actor,
                tenant,
                id_token,
            } => self.forged_authorize(*actor, *tenant, *id_token).await,
            ServicesAction::ConfirmOrigin => self.confirm_origin().await,
            ServicesAction::StrayLimit { tenant, limit } => self.stray_limit(*tenant, *limit).await,
            ServicesAction::SignApns {
                actor,
                replica,
                tenant,
            } => self.sign_apns(*actor, *replica, *tenant).await,
        }
    }

    /// The actor opens the claim URL, as landing's `claimServer` takes it.
    fn claim(&mut self, actor: Actor, wrong_code: bool) -> Result<Outcome, Failure> {
        if self.services.is_down() {
            self.coverage.insert("services-outage");
            return Ok(Outcome::Applied);
        }
        let now = self.now_unix();
        let mut cloud = self.services.fake.cloud();
        let Some(key) = cloud.server_key.clone() else {
            return Ok(Outcome::Skipped);
        };
        let code = if wrong_code {
            "0000-0000".to_owned()
        } else {
            match cloud.claim_code() {
                Some(code) => code,
                None => return Ok(Outcome::Skipped),
            }
        };
        let unexpired = cloud
            .servers
            .get(&key)
            .is_some_and(|server| server.claim_expires_at > now);
        let expected = !wrong_code
            && self.services.claimer.is_none()
            && self.config().services == ServicesMode::SelfHosted
            && unexpired;
        let claimed = cloud.claim(&code, &actor.email(), now);
        drop(cloud);
        if claimed != expected {
            return Err(Failure::new(
                "cloud-claim",
                format!(
                    "{actor:?}'s claim with {code} (claimed by {:?}, unexpired {unexpired}) returned {claimed}",
                    self.services.claimer
                ),
            ));
        }
        if claimed {
            self.services.claimer = Some(actor);
            self.coverage.insert("server-claimed");
        } else {
            self.coverage.insert("claim-refused");
        }
        Ok(Outcome::Applied)
    }

    /// The server keys reporting this server's origin on which Cloud Services'
    /// grant rule lets `actor` create tenants, from the world's own record:
    /// who claimed the server, whether an impostor reports its origin, and the
    /// access the server last published.
    pub(crate) fn grant_keys(&self, actor: Actor) -> BTreeSet<String> {
        let cloud = self.services.fake.cloud();
        let mut keys = BTreeSet::new();
        if self.services.impostor && actor == Actor::Mallory {
            keys.insert(crate::cloud::IMPOSTOR_KEY.to_owned());
        }
        let Some(key) = cloud.server_key.clone() else {
            return keys;
        };
        let known = cloud
            .servers
            .get(&key)
            .is_some_and(|server| server.origin.as_deref() == Some(PUBLIC_URL));
        if !known {
            return keys;
        }
        let account = account(&actor.email());
        let writable = cloud.published.get(&key).is_some_and(|tenants| {
            tenants.iter().any(|tenant| {
                !tenant.deleted
                    && cloud
                        .permissions_on(&account, &key, tenant.id.as_str())
                        .contains(crate::cloud::TENANTS_WRITE)
            })
        });
        if self.config().services == ServicesMode::Cloud
            || self.services.claimer == Some(actor)
            || writable
        {
            keys.insert(key);
        }
        keys
    }

    /// A services grant for `actor`, judged against Cloud Services' rule, and
    /// whether it is bound to the world's server key.
    pub(crate) fn services_grant(
        &mut self,
        actor: Actor,
        tenant: &str,
    ) -> Result<Option<(String, bool)>, Failure> {
        let keys = self.grant_keys(actor);
        match self.services.fake.creation_grant(&actor.email(), tenant) {
            Err(GrantRefused::Down) => {
                self.coverage.insert("services-outage");
                Ok(None)
            }
            Err(GrantRefused::NotAllowed) if !keys.is_empty() => Err(Failure::new(
                "cloud-grant-policy",
                format!("Cloud Services refused {actor:?} a grant its rule allows on {keys:?}"),
            )),
            Err(GrantRefused::NotAllowed) => {
                self.coverage.insert("grant-not-allowed");
                Ok(None)
            }
            Ok((_, key)) if !keys.contains(&key) => Err(Failure::new(
                "cloud-grant-policy",
                format!(
                    "Cloud Services bound {actor:?}'s grant to {key}, a server key they neither claimed nor hold tenants:write on"
                ),
            )),
            Ok((grant, key)) => {
                let bound = self.services.server_key().as_deref() == Some(key.as_str());
                if !bound {
                    self.coverage.insert("grant-bound-to-impostor");
                } else if self.config().services == ServicesMode::SelfHosted {
                    self.coverage.insert("self-hosted-grant");
                }
                Ok(Some((grant, bound)))
            }
        }
    }

    /// What the server should publish and evaluate, read twice around a
    /// Cloud Services request: the published access and the tenants' rows.
    async fn access_fingerprint(&self) -> Result<Value, Failure> {
        let fail = |error: String| Failure::new("setup", error);
        let state = &self.replicas[0].state;
        let published = mttx_api_backend::services::snapshot(state)
            .await
            .map_err(fail)?;
        let rows: Vec<(String, Option<i64>, Option<String>)> =
            mttx_sql::query_as("SELECT id, active_version, deleted_at FROM tenants ORDER BY id")
                .fetch_all(self.sqlite.pool())
                .await
                .map_err(|error| fail(error.to_string()))?;
        Ok(json!({ "published": published, "rows": rows }))
    }

    /// Cloud Services sends the server a request on its most recently active
    /// socket and waits up to 10 seconds. Returns the replica it went to and
    /// the answer, or `None` when no socket was open. Nothing the server
    /// answers may change its access.
    pub(crate) async fn cloud_request(
        &mut self,
        request: CloudRequest,
    ) -> Result<Option<(Option<usize>, CloudOutcome)>, Failure> {
        let Some(key) = self.services.server_key() else {
            return Ok(None);
        };
        let before = self.access_fingerprint().await?;
        let (waiter, answer) = tokio::sync::oneshot::channel();
        let sent = self
            .services
            .fake
            .cloud()
            .request(&key, request.clone(), Some(waiter));
        let Some(replica) = sent else {
            return Ok(None);
        };
        self.settle_connections().await;
        let outcome = match tokio::time::timeout(crate::cloud::REQUEST_TIMEOUT, answer).await {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(_)) => CloudOutcome::error("disconnected", "the socket closed"),
            Err(_) => {
                self.services.fake.cloud().forget_abandoned();
                CloudOutcome::error("timeout", "The server did not answer in time.")
            }
        };
        self.settle_connections().await;
        let after = self.access_fingerprint().await?;
        if before != after {
            return Err(Failure::new(
                "cloud-never-changes-access",
                format!(
                    "answering {request:?} changed the server's access from {before} to {after}"
                ),
            ));
        }
        Ok(Some((replica, outcome)))
    }

    /// Landing's `pushLimit`: a hosted tenant's limit, sent after its
    /// subscription changed.
    async fn push_limit(&mut self, key: &str, tenant: &str) -> Result<(), Failure> {
        let (hosted, (limit, version)) = {
            let cloud = self.services.fake.cloud();
            (cloud.hosted(key), cloud.versioned_limit(key, tenant))
        };
        if !hosted {
            return Ok(());
        }
        let tenant_id = mttx_domain::TenantId::parse(tenant)
            .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
        let answered = self
            .cloud_request(CloudRequest::SetLimit(SetLimit {
                tenant_id,
                limit,
                version,
            }))
            .await?;
        if answered.is_none() {
            self.coverage.insert("limit-push-not-connected");
        }
        Ok(())
    }

    /// Whether the server must answer `authorize` for `billing:manage` with
    /// `allowed`: the actor administers the tenant's active configuration,
    /// deleted or not, while purge hasn't removed it.
    fn authorize_expected(&self, actor: Actor, tenant: usize) -> bool {
        let model = &self.tenants[tenant];
        !model.purged
            && model
                .active_access()
                .and_then(|access| access.get(&actor))
                .is_some_and(|role| *role == Role::Administrator)
    }

    /// The actor opens the tenant's billing: landing's `startBilling` and
    /// `authorizeBilling`, then a completed checkout.
    async fn billing(&mut self, actor: Actor, tenant: usize) -> Result<Outcome, Failure> {
        let Some(index) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let Some(key) = self.services.server_key() else {
            return Ok(Outcome::Skipped);
        };
        if self.services.is_down() {
            self.coverage.insert("services-outage");
            return Ok(Outcome::Applied);
        }
        if !self.services.fake.account_active(&actor.email()) {
            return Ok(Outcome::Skipped);
        }
        let id = self.tenants[index].id.clone();
        let account = account(&actor.email());
        let (row, hosted, origin, fallback, connected) = {
            let cloud = self.services.fake.cloud();
            (
                cloud.tenants.get(&(key.clone(), id.clone())).cloned(),
                cloud.hosted(&key),
                cloud
                    .servers
                    .get(&key)
                    .and_then(|server| server.origin.clone()),
                cloud
                    .permissions_on(&account, &key, &id)
                    .contains(crate::cloud::BILLING_PERMISSION),
                cloud.connected(&key),
            )
        };
        let Some(row) = row else {
            self.coverage.insert("billing-unknown-tenant");
            return Ok(Outcome::Applied);
        };
        if !hosted {
            self.coverage.insert("billing-not-hosted");
            return Ok(Outcome::Applied);
        }
        let checkout = !row.subscribed();
        let answered = match origin {
            None => None,
            Some(origin) => {
                let tenant_id = mttx_domain::TenantId::parse(&id)
                    .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
                let request = CloudRequest::Authorize(Authorize {
                    id_token: self.services.fake.authorize_token(&actor.email(), &origin),
                    tenant_id,
                    permission: crate::cloud::BILLING_PERMISSION.to_owned(),
                    action: if checkout {
                        "billing.checkout"
                    } else {
                        "billing.portal"
                    }
                    .to_owned(),
                });
                self.cloud_request(request).await?
            }
        };
        let (allowed, basis) = match answered {
            None => (fallback, BillingBasis::Fallback { connected }),
            Some((replica, CloudOutcome::Ok(body))) => {
                let reply: AuthorizeReply =
                    serde_json::from_value(body.clone()).map_err(|error| {
                        Failure::new(
                            "authorize",
                            format!("the server answered authorize with {body}: {error}"),
                        )
                    })?;
                let expected = self.authorize_expected(actor, index);
                if reply.allowed != expected {
                    return Err(Failure::new(
                        "authorize",
                        format!(
                            "replica {replica:?} answered authorize for {actor:?} on tenant {id} with {}, but its access gives {expected}",
                            reply.allowed
                        ),
                    ));
                }
                self.coverage.insert("authorize-answered");
                (
                    reply.allowed,
                    BillingBasis::Authorized {
                        allowed: reply.allowed,
                    },
                )
            }
            Some((_, CloudOutcome::Error(error))) => {
                let explained = self.shared.idp.is_down()
                    || self.services.fake.mattrax.is_down()
                    || matches!(error.code.as_str(), "timeout" | "disconnected");
                if !explained {
                    return Err(Failure::new(
                        "authorize",
                        format!(
                            "the server couldn't answer authorize: {} {}",
                            error.code, error.message
                        ),
                    ));
                }
                self.coverage.insert("billing-unreachable");
                return Ok(Outcome::Applied);
            }
        };
        self.judge_billing(actor, &key, &id, allowed, &basis)?;
        if !allowed {
            self.coverage.insert("billing-refused");
            return Ok(Outcome::Applied);
        }
        if matches!(basis, BillingBasis::Fallback { .. }) {
            self.coverage.insert("billing-fallback");
        }
        if checkout {
            if let Some(row) = self
                .services
                .fake
                .cloud()
                .tenants
                .get_mut(&(key.clone(), id.clone()))
            {
                row.subscribe("active");
            }
            self.coverage.insert("subscribed");
            self.push_limit(&key, &id).await?;
        } else {
            self.coverage.insert("billing-portal");
        }
        Ok(Outcome::Applied)
    }

    /// An `authorize` whose token names another audience, or is an ID token
    /// for `mttx` to exchange: the server must refuse it whatever access the
    /// account has.
    async fn forged_authorize(
        &mut self,
        actor: Actor,
        tenant: usize,
        id_token: bool,
    ) -> Result<Outcome, Failure> {
        let Some(index) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let tenant_id = mttx_domain::TenantId::parse(&self.tenants[index].id)
            .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
        let fake = &self.services.fake;
        let request = CloudRequest::Authorize(Authorize {
            id_token: if id_token {
                fake.id_token(&actor.email(), PUBLIC_URL)
            } else {
                fake.authorize_token(&actor.email(), crate::world::EVIL_ORIGIN)
            },
            tenant_id,
            permission: crate::cloud::BILLING_PERMISSION.to_owned(),
            action: "billing.portal".to_owned(),
        });
        let Some((replica, outcome)) = self.cloud_request(request).await? else {
            return Ok(Outcome::Skipped);
        };
        match outcome {
            CloudOutcome::Ok(body) if body == json!({ "allowed": false }) => {
                self.coverage.insert("forged-authorize-refused");
            }
            CloudOutcome::Error(error)
                if matches!(error.code.as_str(), "timeout" | "disconnected") => {}
            CloudOutcome::Error(_)
                if self.shared.idp.is_down() || self.services.fake.mattrax.is_down() => {}
            other => {
                return Err(Failure::new(
                    "authorize",
                    format!(
                        "replica {replica:?} answered an authorize whose ID token names another audience with {other:?}"
                    ),
                ));
            }
        }
        Ok(Outcome::Applied)
    }

    /// Landing's origin check: Cloud Services fetches `<origin>/api/v1/health`
    /// from the world's server and confirms the key it reports. An impostor
    /// reporting the same origin is never confirmed.
    async fn confirm_origin(&mut self) -> Result<Outcome, Failure> {
        if self.services.server_key().is_none() {
            return Ok(Outcome::Skipped);
        }
        let Some(replica) = (0..self.replicas.len())
            .find(|replica| self.replicas[*replica].state.services_enabled())
        else {
            return Ok(Outcome::Skipped);
        };
        let reply = self
            .browser(replica, Method::GET, "/api/v1/health", &[], None)
            .await?;
        let Some(key_id) = reply.body["services"]["key_id"].as_str() else {
            return Ok(Outcome::Skipped);
        };
        let confirmed = self.services.fake.cloud().confirm(PUBLIC_URL, key_id);
        if key_id == crate::cloud::IMPOSTOR_KEY {
            return Err(Failure::new(
                "origin-confirmed",
                "the server's health reported the impostor's key".to_owned(),
            ));
        }
        if confirmed {
            self.coverage.insert("origin-confirmed");
        }
        Ok(Outcome::Applied)
    }

    /// A misbehaving Cloud Services sends a self-hosted server a limit. The
    /// server stores limits only while its last `hello` said hosted.
    async fn stray_limit(&mut self, tenant: usize, limit: u32) -> Result<Outcome, Failure> {
        let Some(index) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        if self.services.fake.cloud().hosted_world {
            return Ok(Outcome::Skipped);
        }
        let tenant_id = mttx_domain::TenantId::parse(&self.tenants[index].id)
            .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
        self.services.fake.cloud().misbehaving = true;
        let answered = self
            .cloud_request(CloudRequest::SetLimit(SetLimit {
                tenant_id,
                limit: Some(limit),
                version: u64::MAX,
            }))
            .await;
        self.services.fake.cloud().misbehaving = false;
        if answered?.is_some() {
            self.coverage.insert("stray-limit-ignored");
        }
        Ok(Outcome::Applied)
    }

    /// Stripe ends a subscription: landing's webhook stores it and pushes
    /// the limit.
    async fn lapse(&mut self, tenant: usize) -> Result<Outcome, Failure> {
        let Some(index) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let Some(key) = self.services.server_key() else {
            return Ok(Outcome::Skipped);
        };
        let id = self.tenants[index].id.clone();
        {
            let mut cloud = self.services.fake.cloud();
            let Some(row) = cloud.tenants.get_mut(&(key.clone(), id.clone())) else {
                return Ok(Outcome::Skipped);
            };
            if !row.subscribed() {
                return Ok(Outcome::Skipped);
            }
            row.subscribe("canceled");
        }
        self.coverage.insert("subscription-lapsed");
        self.push_limit(&key, &id).await?;
        Ok(Outcome::Applied)
    }

    /// The daily cron's `usage`: each live tenant's active devices, as the
    /// world counts them.
    async fn usage(&mut self) -> Result<Outcome, Failure> {
        let Some(key) = self.services.server_key() else {
            return Ok(Outcome::Skipped);
        };
        if !self.services.fake.cloud().hosted(&key) {
            return Ok(Outcome::Skipped);
        }
        let Some((replica, outcome)) = self.cloud_request(CloudRequest::Usage(Usage {})).await?
        else {
            self.coverage.insert("usage-not-connected");
            return Ok(Outcome::Applied);
        };
        let body = match outcome {
            CloudOutcome::Ok(body) => body,
            CloudOutcome::Error(error) => {
                return Err(Failure::new(
                    "usage",
                    format!(
                        "replica {replica:?} couldn't answer usage: {} {}",
                        error.code, error.message
                    ),
                ));
            }
        };
        let reply: UsageReply = serde_json::from_value(body.clone())
            .map_err(|error| Failure::new("usage", format!("usage reply {body}: {error}")))?;
        let reported: BTreeMap<String, u32> = reply
            .tenants
            .iter()
            .map(|tenant| (tenant.tenant_id.as_str().to_owned(), tenant.active_devices))
            .filter(|(id, _)| self.home.as_deref() != Some(id.as_str()))
            .collect();
        let expected: BTreeMap<String, u32> = (0..self.tenants.len())
            .filter(|tenant| self.tenants[*tenant].live())
            .map(|tenant| {
                let model = &self.tenants[tenant];
                let count = model
                    .devices
                    .iter()
                    .filter(|device| !device.unenrolled)
                    .count()
                    + self.apple_counted(tenant);
                (model.id.clone(), u32::try_from(count).unwrap_or(u32::MAX))
            })
            .collect();
        if reported != expected {
            return Err(Failure::new(
                "usage",
                format!(
                    "replica {replica:?} reported {reported:?}, but the tenants have {expected:?}"
                ),
            ));
        }
        self.coverage.insert("usage-reported");
        Ok(Outcome::Applied)
    }

    /// An administrator starts an APNs signing request: the replica has
    /// Cloud Services sign it over its own connection.
    async fn sign_apns(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
    ) -> Result<Outcome, Failure> {
        let Some(index) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        if self.tenants[index].purged {
            return Ok(Outcome::Skipped);
        }
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(Outcome::Skipped);
        };
        let replica = self.replica(replica);
        let id = self.tenants[index].id.clone();
        let allowed = self.role_of(actor, index) == Some(Role::Administrator);
        let state = Arc::clone(&self.replicas[replica].state);
        let services_on = state.services_enabled();
        let connected = state.services.status().connected;
        let left = self
            .services
            .server_key()
            .map_or(0, |key| self.services.fake.apns_left(&key));
        let outage = self.outage;
        self.outage = outage || !services_on || !connected || left == 0;
        let reply = self
            .call(
                replica,
                Method::POST,
                &format!("/api/v1/tenants/{id}/apple/apns/requests"),
                Auth::Bearer(&credential),
                Some(json!({ "apple_id": "it@example.test" })),
            )
            .await;
        self.outage = outage;
        let reply = reply?;
        let code = reply
            .body
            .get("code")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let refused = |expected: &str| -> Result<(), Failure> {
            if reply.status == 503 && code.as_deref() == Some(expected) {
                Ok(())
            } else {
                Err(Failure::new(
                    "apns-signing",
                    format!(
                        "signing on replica {replica} (services {services_on}, connected {connected}, {left} left) returned {} {}, expected 503 {expected}",
                        reply.status, reply.body
                    ),
                ))
            }
        };
        if !allowed {
            crate::world::expect_denied(&reply, "effective-access")?;
            self.coverage.insert("denied-write");
        } else if !services_on {
            refused("services-signing-unavailable")?;
        } else if !connected {
            refused("services-unavailable")?;
            self.coverage.insert("apns-not-connected");
        } else if left == 0 {
            refused("services-unavailable")?;
            self.coverage.insert("apns-rate-limited");
        } else {
            crate::world::expect(&reply, "apns-signing", |status| {
                (200..300).contains(&status)
            })?;
            if reply.body.get("plist").and_then(Value::as_str).is_none() {
                return Err(Failure::new(
                    "apns-signing",
                    format!("the signing request returned no plist: {}", reply.body),
                ));
            }
            self.coverage.insert("apns-signed");
        }
        Ok(Outcome::Applied)
    }

    /// Whether the tenant exists, deleted or not.
    pub(crate) async fn tenant_exists(&self, tenant: &str) -> Result<bool, Failure> {
        let id = mttx_domain::TenantId::parse(tenant)
            .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
        Ok(self
            .shared
            .depot
            .tenant_get_any(&id)
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?
            .is_some())
    }

    pub(crate) fn services_on(&self, replica: usize) -> bool {
        self.replicas[self.replica(replica)]
            .state
            .services_enabled()
    }

    /// Healing: Cloud Services is reachable again from every replica.
    pub(crate) fn heal_services(&mut self) {
        self.services.fake.set_down(false);
        self.services.fake.cloud().blocked.clear();
    }
}

/// Adds this module's part of a generated configuration.
pub(crate) fn extend_config(_world: &World, _tenant: &str, _extras: &Extras, _config: &mut Value) {}
