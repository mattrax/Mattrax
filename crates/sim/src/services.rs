//! Cloud Services, in process: Mattrax SSO through its IdP, what `mttx` calls
//! with a Mattrax account (the device sign-in, the session and sign-out, ID
//! tokens and creation grants), and the server's connection (`cloud.rs`).
//! People act on it directly, as a browser on mattrax.app would: approving a
//! device sign-in, opening the dashboard and a tenant's billing. Cloud Services
//! holds no access: every answer about an account comes from the server, asked
//! live over its connection.
#![expect(
    clippy::disallowed_types,
    reason = "the lock guards plain data and is never held across an await"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use futures_util::{SinkExt as _, StreamExt as _};
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use mttx_domain::{Clock, Entropy};
use mttx_egress::{
    ConnectFuture, Egress, Policy, Request, Response, SendFuture, WebSocket, WebSocketRequest,
};
use mttx_services_sdk::{
    AccessReply, AccessRequest, CloudRequest, Handshake, Hello, KEY_ID_HEADER,
    Outcome as CloudOutcome, RequestFrame, ResponseFrame, ServerInbound, ServerRequest, SignedIn,
    SigningKey, TenantAccess, Usage, UsageReply, decode_server_inbound, encode,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::actions::{Action, Actor, Extras, Role};
use crate::cloud::BILLING_PERMISSION;
use crate::idp::SimIdp;
use crate::trial::Prng;
use crate::world::Auth;
use crate::world::{
    Ctx, EVIL_ORIGIN, Failure, Outcome, PUBLIC_URL, Provider, SERVICES_HOST, SERVICES_URL,
    ServicesMode, World,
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
/// The permission that lets an account create tenants on a server.
const TENANTS_WRITE: &str = "tenants:write";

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
    /// No server has the key (`404`).
    Unknown,
}

/// A Mattrax account as Cloud Services and the server see it: its subject is
/// its email, which Mattrax SSO verified.
pub(crate) fn account(user: &str) -> mttx_services_sdk::Account {
    mttx_services_sdk::Account {
        sub: user.to_owned(),
        email: user.to_owned(),
        email_verified: true,
        name: None,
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
                let (Some(key), Some(tenant)) = (field("server_key"), field("tenant_id")) else {
                    return invalid("The server key and tenant ID are required.");
                };
                match self.grant_for(&user, &key, &tenant) {
                    Ok(grant) => (
                        StatusCode::OK,
                        json!({ "grant": grant, "expires_at": now + MINTED_TTL_SECONDS }),
                    ),
                    Err(_) => error(
                        StatusCode::NOT_FOUND,
                        "not_found",
                        "No server has this key.",
                    ),
                }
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

    /// Landing's `issueTenantGrant`: a creation grant for `tenant` on the
    /// server whose key is `key`, with that key's reported origin as audience. Cloud
    /// Services grants any verified account; the server decides whether to accept it.
    fn grant_for(&self, user: &str, key: &str, tenant: &str) -> Result<String, GrantRefused> {
        let origin = self
            .cloud()
            .servers
            .get(key)
            .and_then(|server| server.origin.clone())
            .ok_or(GrantRefused::Unknown)?;
        Ok(self.mattrax.creation_grant(user, &origin, key, tenant))
    }

    /// A creation grant for `tenant` on the server key `key`, as the browser
    /// flow hands it to the person signed in as `user`.
    pub(crate) fn creation_grant(
        &self,
        user: &str,
        key: &str,
        tenant: &str,
    ) -> Result<String, GrantRefused> {
        if self.is_down() {
            return Err(GrantRefused::Down);
        }
        self.grant_for(user, key, tenant)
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
}

impl ServicesWorld {
    pub(crate) fn new(ctx: &Ctx<'_>) -> Self {
        let fake = ServicesFake::new(ctx);
        if ctx.config.services != ServicesMode::Off {
            ctx.net
                .register(SERVICES_HOST, Arc::clone(&fake) as Arc<dyn Egress>);
        }
        Self { fake }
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

/// How a forwarded ID token that Cloud Services didn't issue for the key's origin is forged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignInForgery {
    /// A token the IdP never signed, naming the account.
    Unissued,
    /// A genuine token Cloud issued for another origin.
    OtherOrigin,
    /// A genuine, fresh token for the origin the key announced: the replay
    /// Cloud accepts, since whoever holds it can only show the victim's
    /// tenants under that origin.
    Replayed,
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
    /// The actor opens mattrax.app's dashboard: every server it is routed to,
    /// with the answers the connected ones give live.
    Dashboard { actor: Actor },
    /// The actor opens the tenant's billing on mattrax.app. Cloud Services asks
    /// the server live first; Checkout or the portal follows when allowed.
    Billing { actor: Actor, tenant: usize },
    /// Stripe ends the tenant's subscription.
    Lapse { tenant: usize },
    /// The daily cron asks a hosted server for its usage.
    Usage,
    /// A server key that isn't the world's forwards a `signed_in` token. Cloud
    /// Services must route nothing for a token it didn't issue for that origin.
    ForgedSignIn {
        actor: Actor,
        forgery: SignInForgery,
    },
    /// The actor has the server ask Cloud Services to sign an APNs request.
    SignApns {
        actor: Actor,
        replica: usize,
        tenant: usize,
    },
    /// The operator adds the world's key to `HOSTED_SERVER_KEYS`, or removes it,
    /// and deploys Cloud Services.
    Rehost { hosted: bool },
}

/// Labels a bounded run must reach.
pub(crate) const REQUIRED: &[&str] = &[
    "services-outage",
    "services-connected",
    "replica-disconnected",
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
        32..=41 => ServicesAction::Dashboard { actor },
        42..=57 => ServicesAction::Billing { actor, tenant },
        58..=63 => ServicesAction::Lapse { tenant },
        64..=70 => ServicesAction::Usage,
        71..=78 => ServicesAction::ForgedSignIn {
            actor,
            forgery: prng.pick(&[
                SignInForgery::Unissued,
                SignInForgery::OtherOrigin,
                SignInForgery::Replayed,
            ]),
        },
        79..=94 => ServicesAction::SignApns {
            actor,
            replica,
            tenant,
        },
        _ => ServicesAction::Rehost {
            hosted: !world.services.fake.cloud().hosted_world,
        },
    }))
}

/// One server a dashboard lists for an account.
#[derive(Clone, Debug)]
pub(crate) struct DashboardEntry {
    pub key: String,
    pub origin: String,
    pub connected: bool,
    pub tenants: Vec<TenantAccess>,
}

/// Whether a Cloud Services request failed only because the server or the
/// network didn't answer in time.
fn unanswered(code: &str) -> bool {
    matches!(code, "timeout" | "disconnected")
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
            ServicesAction::Dashboard { actor } => self.dashboard_action(*actor).await,
            ServicesAction::Billing { actor, tenant } => self.billing(*actor, *tenant).await,
            ServicesAction::Lapse { tenant } => self.lapse(*tenant).await,
            ServicesAction::Usage => self.usage().await,
            ServicesAction::ForgedSignIn { actor, forgery } => {
                self.forged_sign_in(*actor, *forgery).await
            }
            ServicesAction::SignApns {
                actor,
                replica,
                tenant,
            } => self.sign_apns(*actor, *replica, *tenant).await,
            ServicesAction::Rehost { hosted } => {
                if !self.services.fake.cloud().rehost(*hosted) {
                    return Ok(Outcome::Skipped);
                }
                self.coverage.insert("hosted-changed");
                Ok(Outcome::Applied)
            }
        }
    }

    /// Asks the server for `request` over the connection of `key`, and waits up to
    /// 10 seconds. Returns the replica it went to and the answer, or `None` when no
    /// socket for the key was open. Nothing the server answers may change its access.
    pub(crate) async fn cloud_request_for(
        &mut self,
        key: &str,
        request: CloudRequest,
    ) -> Result<Option<(Option<usize>, CloudOutcome)>, Failure> {
        let before = self.access_fingerprint().await?;
        let (waiter, answer) = tokio::sync::oneshot::channel();
        let sent = self
            .services
            .fake
            .cloud()
            .request(key, request.clone(), Some(waiter));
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

    /// The world's server's connection, as `cloud_request_for` asks it.
    pub(crate) async fn cloud_request(
        &mut self,
        request: CloudRequest,
    ) -> Result<Option<(Option<usize>, CloudOutcome)>, Failure> {
        let Some(key) = self.services.server_key() else {
            return Ok(None);
        };
        self.cloud_request_for(&key, request).await
    }

    /// What the server's access depends on, read twice around a Cloud Services
    /// request: the tenants' rows and the sessions.
    async fn access_fingerprint(&self) -> Result<Value, Failure> {
        let fail = |error: String| Failure::new("setup", error);
        let rows: Vec<(String, Option<i64>, Option<String>)> =
            mttx_sql::query_as("SELECT id, active_version, deleted_at FROM tenants ORDER BY id")
                .fetch_all(self.sqlite.pool())
                .await
                .map_err(|error| fail(error.to_string()))?;
        let sessions: Vec<(String,)> = mttx_sql::query_as("SELECT id FROM sessions ORDER BY id")
            .fetch_all(self.sqlite.pool())
            .await
            .map_err(|error| fail(error.to_string()))?;
        Ok(json!({ "tenants": rows, "sessions": sessions }))
    }

    /// Landing's `pushLimits`: the server-wide limits, sent after a
    /// subscription changed.
    async fn push_limits(&mut self, key: &str) -> Result<(), Failure> {
        let limits = self.services.fake.cloud().limits(key);
        let answered = self
            .cloud_request_for(key, CloudRequest::Limits(limits))
            .await?;
        if answered.is_none() {
            self.coverage.insert("limit-push-not-connected");
        }
        Ok(())
    }

    /// What the server must answer for `actor` at this moment: each live tenant whose
    /// active configuration gives the actor a role, with the role. Only the
    /// Mattrax provider gives an account a role.
    pub(crate) fn expected_access(&self, actor: Actor) -> BTreeMap<String, Role> {
        if self.config().provider != Provider::Mattrax {
            return BTreeMap::new();
        }
        self.tenants
            .iter()
            .filter(|tenant| tenant.live())
            .filter_map(|tenant| {
                tenant
                    .active_access()
                    .and_then(|access| access.get(&actor))
                    .map(|role| (tenant.id.clone(), *role))
            })
            .collect()
    }

    /// Whether `actor` holds `tenants:write` on some live tenant of the world's server.
    fn holds_tenants_write(&self, actor: Actor) -> bool {
        self.expected_access(actor)
            .values()
            .any(|role| *role == Role::Administrator)
    }

    /// Whether the rule the server applies lets `actor` create tenants with a
    /// Cloud Services grant on `replica`: a `services` or `mattrax:` entry that
    /// names the account, or `tenants:write` on a tenant of the server. Services off
    /// on the replica accepts no such grant at all.
    pub(crate) fn services_allows(&self, actor: Actor, replica: usize) -> bool {
        if !self.services_on(replica) {
            return false;
        }
        match self.config().services {
            ServicesMode::Off => false,
            ServicesMode::Cloud => true,
            ServicesMode::SelfHosted => actor == Actor::Alice || self.holds_tenants_write(actor),
        }
    }

    /// A services grant for `tenant` requested for `actor`, and whether the
    /// server on `replica` will accept it. Cloud Services grants any verified account
    /// for the server key the health reports; `None` when it grants nothing.
    pub(crate) fn services_grant(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: &str,
    ) -> Result<Option<(String, bool)>, Failure> {
        let requested = match self.services.server_key() {
            Some(key) => self
                .services
                .fake
                .creation_grant(&actor.email(), &key, tenant),
            None => Err(GrantRefused::Unknown),
        };
        match requested {
            Err(GrantRefused::Down) => {
                self.coverage.insert("services-outage");
                Ok(None)
            }
            Err(GrantRefused::Unknown) => Ok(None),
            Ok(grant) => Ok(Some((grant, self.services_allows(actor, replica)))),
        }
    }

    /// Checks an account's answer to `access`: exactly the live tenants where its
    /// active configuration gives it a role, and the permissions that role gives. Only
    /// administrators have billing and `tenants:write`.
    pub(crate) fn judge_access(
        &self,
        actor: Actor,
        tenants: &[TenantAccess],
    ) -> Result<(), Failure> {
        let expected = self.expected_access(actor);
        let answered: BTreeSet<&str> = tenants
            .iter()
            .map(|tenant| tenant.tenant_id.as_str())
            .collect();
        let wanted: BTreeSet<&str> = expected.keys().map(String::as_str).collect();
        if answered != wanted {
            return Err(Failure::new(
                "access",
                format!(
                    "the server answers {actor:?}'s access with {answered:?}, but its active configurations give {wanted:?}"
                ),
            ));
        }
        for tenant in tenants {
            let Some(role) = expected.get(tenant.tenant_id.as_str()) else {
                continue;
            };
            let administers = *role == Role::Administrator;
            let has = |permission: &str| tenant.permissions.iter().any(|name| name == permission);
            if tenant.permissions.is_empty()
                || has(BILLING_PERMISSION) != administers
                || has(TENANTS_WRITE) != administers
            {
                return Err(Failure::new(
                    "access",
                    format!(
                        "the server gives {actor:?} {:?} on tenant {}, whose role is {role:?}",
                        tenant.permissions, tenant.tenant_id
                    ),
                ));
            }
        }
        Ok(())
    }

    /// The dashboard mattrax.app shows `actor`: every server the account is routed to. A
    /// connected server answers `access` live, and one that answers with no tenants
    /// loses its route. An offline server is listed by origin with no tenants.
    pub(crate) async fn dashboard(&mut self, actor: Actor) -> Result<Vec<DashboardEntry>, Failure> {
        let subject = actor.email();
        let routes = self.services.fake.cloud().routes_of(&subject);
        let mut entries = Vec::new();
        for (key, origin) in routes {
            let connected = self.services.fake.cloud().connected(&key);
            let answered = if connected {
                let request = CloudRequest::Access(AccessRequest {
                    account: account(&subject),
                });
                self.cloud_request_for(&key, request).await?
            } else {
                None
            };
            let tenants = match answered {
                None => Vec::new(),
                Some((_, CloudOutcome::Ok(body))) => {
                    let reply: AccessReply =
                        serde_json::from_value(body.clone()).map_err(|error| {
                            Failure::new(
                                "access",
                                format!("the server answered access with {body}: {error}"),
                            )
                        })?;
                    if reply.tenants.is_empty() {
                        self.services.fake.cloud().unroute(&subject, &key);
                    }
                    reply.tenants
                }
                Some((_, CloudOutcome::Error(error))) if unanswered(&error.code) => Vec::new(),
                Some((_, CloudOutcome::Error(error))) => {
                    return Err(Failure::new(
                        "access",
                        format!(
                            "the server couldn't answer access: {} {}",
                            error.code, error.message
                        ),
                    ));
                }
            };
            entries.push(DashboardEntry {
                key,
                origin,
                connected,
                tenants,
            });
        }
        Ok(entries)
    }

    /// The actor opens the dashboard on mattrax.app.
    async fn dashboard_action(&mut self, actor: Actor) -> Result<Outcome, Failure> {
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
        for entry in self.dashboard(actor).await? {
            if !entry.connected {
                if !entry.tenants.is_empty() {
                    return Err(Failure::new(
                        "access",
                        format!("the offline server at {} lists tenants", entry.origin),
                    ));
                }
                self.coverage.insert("dashboard-offline");
                continue;
            }
            if entry.key == key {
                self.judge_access(actor, &entry.tenants)?;
                self.coverage.insert("dashboard-answered");
            }
        }
        Ok(Outcome::Applied)
    }

    /// The actor opens the tenant's billing: landing's `startBilling`, then
    /// a completed checkout or the portal. Billing needs the server's live
    /// answer that the account holds `billing:manage` on the tenant.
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
        if !self.services.fake.cloud().hosted(&key) {
            self.coverage.insert("billing-not-hosted");
            return Ok(Outcome::Applied);
        }
        let subscribed = self
            .services
            .fake
            .cloud()
            .billing_row(&key, &id)
            .is_some_and(crate::cloud::TenantRow::subscribed);
        let request = CloudRequest::Access(AccessRequest {
            account: account(&actor.email()),
        });
        let allowed = match self.cloud_request(request).await? {
            None => {
                self.coverage.insert("billing-not-connected");
                return Ok(Outcome::Applied);
            }
            Some((replica, CloudOutcome::Ok(body))) => {
                let reply: AccessReply = serde_json::from_value(body.clone()).map_err(|error| {
                    Failure::new(
                        "access",
                        format!("replica {replica:?} answered access with {body}: {error}"),
                    )
                })?;
                let allowed = reply.tenants.iter().any(|tenant| {
                    tenant.tenant_id.as_str() == id
                        && tenant
                            .permissions
                            .iter()
                            .any(|name| name == BILLING_PERMISSION)
                });
                let administers = self
                    .expected_access(actor)
                    .get(&id)
                    .is_some_and(|role| *role == Role::Administrator);
                if allowed != administers {
                    return Err(Failure::new(
                        "billing-authorized",
                        format!(
                            "the server answered {actor:?}'s billing on tenant {id} with {allowed}, but its access gives {administers}"
                        ),
                    ));
                }
                self.coverage.insert("access-answered");
                allowed
            }
            Some((_, CloudOutcome::Error(error))) => {
                let explained = self.shared.idp.is_down()
                    || self.services.fake.mattrax.is_down()
                    || unanswered(&error.code);
                if !explained {
                    return Err(Failure::new(
                        "access",
                        format!(
                            "the server couldn't answer access for billing: {} {}",
                            error.code, error.message
                        ),
                    ));
                }
                self.coverage.insert("billing-unreachable");
                return Ok(Outcome::Applied);
            }
        };
        if !allowed {
            self.coverage.insert("billing-refused");
            return Ok(Outcome::Applied);
        }
        if subscribed {
            self.coverage.insert("billing-portal");
        } else {
            self.services.fake.cloud().subscribe(&key, &id, "active");
            self.coverage.insert("subscribed");
            self.push_limits(&key).await?;
        }
        Ok(Outcome::Applied)
    }

    /// A server key other than the world's forwards `signed_in`. The key connects
    /// as any server does, announces the origin the world's server uses, and forwards a
    /// token of the given forgery. Cloud Services must route only the replayed one.
    async fn forged_sign_in(
        &mut self,
        actor: Actor,
        forgery: SignInForgery,
    ) -> Result<Outcome, Failure> {
        if !self.services.fake.account_active(&actor.email()) {
            return Ok(Outcome::Skipped);
        }
        let email = actor.email();
        let rogue = SigningKey::generate(&*self.shared.entropy);
        let key = rogue.fingerprint();
        let url = mttx_api_backend::services::connect_url(SERVICES_URL)
            .map_err(|error| Failure::new("setup", error))?;
        let mut request = WebSocketRequest::new(url);
        request.headers.insert(
            KEY_ID_HEADER,
            HeaderValue::from_str(&key)
                .map_err(|error| Failure::new("setup", error.to_string()))?,
        );
        let mut socket = self
            .services
            .fake
            .upgrade(&request)
            .await
            .map_err(|error| Failure::new("sign-in", error.to_string()))?;
        let nonce = match read_frame(&mut socket).await? {
            ServerInbound::Challenge(challenge) => challenge.nonce,
            other => {
                return Err(Failure::new(
                    "sign-in",
                    format!("expected a challenge, got {other:?}"),
                ));
            }
        };
        let auth = rogue
            .authenticate(&nonce, &*self.shared.entropy)
            .map_err(|error| Failure::new("setup", error.to_string()))?;
        socket
            .sink
            .send(encode(&Handshake::Auth(auth)))
            .await
            .map_err(|error| Failure::new("sign-in", error.to_string()))?;
        let hello = ServerRequest::Hello(Hello {
            origin: PUBLIC_URL.to_owned(),
            version: "forged".to_owned(),
        });
        send_request(&mut socket, "1", hello).await?;
        let now = self.now_unix();
        let id_token = match forgery {
            SignInForgery::Unissued => mttx_testkit::sign_test_token(&json!({
                "iss": SERVICES_URL,
                "aud": PUBLIC_URL,
                "sub": email,
                "email": email,
                "email_verified": true,
                "iat": now,
                "exp": now + MINTED_TTL_SECONDS,
            })),
            SignInForgery::OtherOrigin => self.services.fake.id_token(&email, EVIL_ORIGIN),
            SignInForgery::Replayed => self.services.fake.id_token(&email, PUBLIC_URL),
        };
        let outcome = send_request(
            &mut socket,
            "2",
            ServerRequest::SignedIn(SignedIn { id_token }),
        )
        .await?;
        drop(socket);
        let routed = self
            .services
            .fake
            .cloud()
            .routes_of(&email)
            .iter()
            .any(|(route, _)| *route == key);
        match (forgery, outcome) {
            (SignInForgery::Replayed, CloudOutcome::Ok(_)) if routed => {
                self.coverage.insert("replayed-sign-in-routed");
            }
            (SignInForgery::Unissued | SignInForgery::OtherOrigin, CloudOutcome::Error(error))
                if error.code == "invalid_token" && !routed =>
            {
                self.coverage.insert("forged-sign-in-refused");
            }
            (forgery, outcome) => {
                return Err(Failure::new(
                    "sign-in-routing",
                    format!(
                        "a {forgery:?} token forwarded by another key was answered {outcome:?}, routed {routed}"
                    ),
                ));
            }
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
            let subscribed = cloud
                .billing_row(&key, &id)
                .is_some_and(crate::cloud::TenantRow::subscribed);
            if !subscribed {
                return Ok(Outcome::Skipped);
            }
            cloud.subscribe(&key, &id, "canceled");
        }
        self.coverage.insert("subscription-lapsed");
        self.push_limits(&key).await?;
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

/// The next frame a Cloud Services socket sends, decoded as a frame for a server.
async fn read_frame(socket: &mut WebSocket) -> Result<ServerInbound, Failure> {
    let Some(Ok(text)) = socket.stream.next().await else {
        return Err(Failure::new(
            "sign-in",
            "the socket closed before its next frame",
        ));
    };
    decode_server_inbound(&text).map_err(|error| Failure::new("sign-in", error.to_string()))
}

/// Sends one request over a socket and returns the answer to it.
async fn send_request(
    socket: &mut WebSocket,
    id: &str,
    request: ServerRequest,
) -> Result<CloudOutcome, Failure> {
    socket
        .sink
        .send(encode(&RequestFrame {
            id: id.to_owned(),
            request,
        }))
        .await
        .map_err(|error| Failure::new("sign-in", error.to_string()))?;
    match read_frame(socket).await? {
        ServerInbound::Response(ResponseFrame {
            id: answered,
            outcome,
        }) if answered == id => Ok(outcome),
        other => Err(Failure::new(
            "sign-in",
            format!("expected the answer to {id}, got {other:?}"),
        )),
    }
}

/// Adds this module's part of a generated configuration.
pub(crate) fn extend_config(_world: &World, _tenant: &str, _extras: &Extras, _config: &mut Value) {}
