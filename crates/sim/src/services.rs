//! Cloud Services, in process: Mattrax SSO through its IdP, and what `mttx` calls
//! with a Mattrax account: the device sign-in, the session and sign-out (Better
//! Auth's paths), ID tokens and creation grants. People act on it directly, as a
//! browser on mattrax.app would: approving a device sign-in. The server's
//! connection to Cloud Services isn't modelled yet.
#![expect(
    clippy::disallowed_types,
    reason = "the lock guards plain data and is never held across an await"
)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use mttx_domain::{Clock, Entropy};
use mttx_egress::{Egress, Policy, Request, Response, SendFuture};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::actions::{Action, Extras};
use crate::idp::SimIdp;
use crate::trial::Prng;
use crate::world::{
    Ctx, Failure, Outcome, PUBLIC_URL, Provider, SERVICES_HOST, SERVICES_URL, ServicesMode, World,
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

/// Cloud Services and mattrax.app, in process.
pub(crate) struct ServicesFake {
    clock: Arc<dyn Clock>,
    entropy: Arc<dyn Entropy>,
    /// Mattrax SSO: the people's IdP when they sign in through `mattrax`.
    mattrax: Arc<SimIdp>,
    state: Mutex<State>,
}

impl ServicesFake {
    fn new(ctx: &Ctx<'_>) -> Self {
        let mattrax = match ctx.config.provider {
            Provider::Mattrax => Arc::clone(ctx.idp),
            Provider::Tenant => Arc::new(SimIdp::with_issuer(
                SERVICES_URL,
                PUBLIC_URL,
                Arc::clone(ctx.clock),
                Arc::clone(ctx.entropy),
            )),
        };
        Self {
            clock: Arc::clone(ctx.clock),
            entropy: Arc::clone(ctx.entropy),
            mattrax,
            state: Mutex::new(State::default()),
        }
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
                (
                    StatusCode::OK,
                    json!({
                        "grant": self.mattrax.creation_grant(&user, &server, &tenant),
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
    /// flow hands it to the person signed in as `user`. `None` while Cloud
    /// Services is down.
    pub(crate) fn creation_grant(&self, user: &str, tenant: &str) -> Option<String> {
        if self.is_down() {
            return None;
        }
        Some(self.mattrax.creation_grant(user, PUBLIC_URL, tenant))
    }

    pub(crate) fn set_down(&self, down: bool) {
        self.state().down = down;
    }

    pub(crate) fn is_down(&self) -> bool {
        self.state().down
    }
}

impl Egress for ServicesFake {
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
        let fake = Arc::new(ServicesFake::new(ctx));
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
}

/// This module's actions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ServicesAction {
    /// Cloud Services' API goes down or comes back.
    Outage { down: bool },
}

/// Labels a bounded run must reach.
pub(crate) const REQUIRED: &[&str] = &["services-outage"];

/// Picks one of this module's actions, or `None` when none applies now.
pub(crate) fn generate(prng: &mut Prng, world: &World) -> Option<Action> {
    if world.config().services == ServicesMode::Off {
        return None;
    }
    Some(Action::Services(ServicesAction::Outage {
        down: prng.chance(30),
    }))
}

impl World {
    pub(crate) fn act_services(&mut self, action: &ServicesAction) -> Result<Outcome, Failure> {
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
        }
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
}

/// Adds this module's part of a generated configuration.
pub(crate) fn extend_config(_world: &World, _tenant: &str, _extras: &Extras, _config: &mut Value) {}
