//! Cloud Services in process, as the server reaches it: its Egress, its Mattrax SSO
//! answers and its device sign-in rows.
#![expect(
    clippy::disallowed_types,
    reason = "the locks guard plain data and are never held across an await"
)]

pub(crate) const AUTH_PREFIX: &str = "/services/auth";
/// Where `mttx` asks for an ID token for a server.
pub(crate) const ID_TOKEN_PATH: &str = "/services/api/id-token";
/// Where `mttx` asks for a creation grant.
pub(crate) const TENANT_GRANTS_PATH: &str = "/services/api/tenant-grants";
/// How long a device sign-in code lasts.
pub(crate) const DEVICE_CODE_TTL_SECONDS: i64 = 30 * 60;
/// How long ID tokens and grants Cloud Services mints are reported to last.
pub(crate) const MINTED_TTL_SECONDS: i64 = 300;
/// The permission that lets an account create tenants on a server.
pub(crate) const TENANTS_WRITE: &str = "tenants:write";

use crate::infra::ctx::Ctx;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use mttx_domain::{Clock, Entropy, Timestamp};
use mttx_egress::{ConnectFuture, Egress, Policy, Request, Response, SendFuture, WebSocketRequest};
use serde_json::{Value, json};

use crate::access::creators::ServicesMode;
use crate::infra::idp::SimIdp;
use crate::run::config::{Provider, SERVICES_URL};

/// A row of Better Auth's device codes.
#[derive(Clone, Debug)]
struct DeviceCode {
    device_code: String,
    user_code: String,
    /// Who confirmed it on mattrax.app.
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

/// A server key ID, `sha256:` and 64 lowercase hex digits, as landing's `isKeyId`.
fn is_key_id(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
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
    /// No server with the key is connected (`404`).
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
    clock: Arc<dyn Clock>,
    entropy: Arc<dyn Entropy>,
    /// Mattrax SSO: the people's IdP when they sign in through `mattrax`.
    mattrax: Arc<SimIdp>,
    state: Mutex<State>,
    /// The server connection's Durable Object and Cloud Services' rows.
    cloud: Arc<Mutex<crate::infra::cloud::Cloud>>,
}

impl ServicesFake {
    pub(crate) fn new(ctx: &Ctx<'_>) -> Arc<Self> {
        let mattrax = match ctx.config.provider {
            Provider::Mattrax => Arc::clone(ctx.idp),
            Provider::Tenant => Arc::new(SimIdp::mattrax_sso(
                SERVICES_URL,
                Arc::clone(ctx.clock),
                Arc::clone(ctx.entropy),
            )),
        };
        let cloud = crate::infra::cloud::Cloud::new(
            Arc::clone(ctx.clock),
            Arc::clone(&mattrax),
            ctx.config.services == ServicesMode::Cloud,
        );
        Arc::new(Self {
            clock: Arc::clone(ctx.clock),
            entropy: Arc::clone(ctx.entropy),
            mattrax,
            state: Mutex::new(State::default()),
            cloud: Arc::new(Mutex::new(cloud)),
        })
    }

    pub(crate) fn cloud(&self) -> MutexGuard<'_, crate::infra::cloud::Cloud> {
        self.cloud.lock().unwrap_or_else(PoisonError::into_inner)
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
                let Some(audience) = field("audience").filter(|value| is_key_id(value)) else {
                    return invalid("The audience must be a server key ID like sha256:<hex>.");
                };
                let Some(proof) = header(request, "dpop").and_then(|proof| {
                    mttx_api_backend::identity::dpop::verify(
                        proof,
                        "POST",
                        request.url.as_str(),
                        None,
                        Timestamp::from_unix_timestamp(now).ok()?,
                    )
                    .ok()
                }) else {
                    return invalid("A DPoP proof is required.");
                };
                (
                    StatusCode::OK,
                    json!({
                        "id_token": self.mattrax.account_token(&user, &audience, &proof.jkt),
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

    /// The person signed in as `user` on mattrax.app confirms or denies the
    /// device sign-in showing `user_code`.
    pub(crate) fn decide_device(&self, user_code: &str, user: &str, confirm: bool) {
        let mut state = self.state();
        if let Some(device) = state
            .devices
            .iter_mut()
            .find(|device| device.user_code == user_code)
        {
            if confirm {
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

    /// Landing's `issueTenantGrant`: a creation grant for `tenant` whose audience is
    /// the connected server key `key`. Cloud Services grants any verified account; the
    /// server decides whether to accept it.
    fn grant_for(&self, user: &str, key: &str, tenant: &str) -> Result<String, GrantRefused> {
        self.cloud().origin(key).ok_or(GrantRefused::Unknown)?;
        Ok(self.mattrax.creation_grant(user, key, tenant))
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

    pub(crate) fn set_down(&self, down: bool) {
        self.state().down = down;
    }

    pub(crate) fn unverifiable(&self) -> bool {
        self.is_down() || self.sso_down()
    }

    pub(crate) fn server_key(&self) -> Option<String> {
        self.cloud().server_key()
    }

    pub(crate) fn is_down(&self) -> bool {
        self.state().down
    }

    pub(crate) fn cloud_handle(&self) -> Arc<Mutex<crate::infra::cloud::Cloud>> {
        Arc::clone(&self.cloud)
    }

    pub(crate) fn sso_down(&self) -> bool {
        self.mattrax.is_down()
    }

    pub(crate) fn sso_routes(&self, subject: &str) -> Vec<String> {
        self.mattrax.routes_of(subject)
    }

    pub(crate) fn sso_unroute(&self, subject: &str, key: &str) {
        self.mattrax.unroute(subject, key);
    }

    pub(crate) fn sso_issued(&self, subject: &str, key: &str) -> bool {
        self.mattrax.issued(subject, key)
    }
}

impl Egress for ServicesFake {
    fn connect(&self, _policy: Policy, request: WebSocketRequest) -> ConnectFuture<'_> {
        crate::infra::cloud::Cloud::upgrade(&self.cloud, &request)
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
