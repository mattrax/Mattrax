use std::collections::BTreeMap;
use std::future::Future as _;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use base64::Engine as _;
use futures_util::{SinkExt as _, StreamExt as _};
use mttx_authz::AllowanceRefresh;
use mttx_depot::machines::DomainEntropy;
use mttx_domain::TenantId;
use mttx_egress::{Policy, WebSocket, WebSocketRequest};
use mttx_machine::{Cx, Kind, Machine, Next, transitions};
use mttx_services_sdk::{
    AccessReply, AccessRequest, Allowance, ApnsSign, ApnsSignReply, CloudRequest, Hello,
    HelloReply, Outcome, PING, Purged, RequestFrame, ResponseFrame, ServerInbound, ServerRequest,
    SigningKey, Usage, decode_server_inbound, encode,
};
use tokio::sync::{Mutex, OnceCell, mpsc, oneshot, watch};

use crate::lease;
use crate::state::ApiState;

/// Where the server key lives in `pki_state`, encrypted with the server's secret key.
pub const SERVER_KEY_STATE: &str = "services/server_key";
const SERVER_KEY_PURPOSE: &str = "mattrax services server key";
const USAGE_LEASE: &str = "services/usage";
const USAGE_EVERY_SECONDS: i64 = 60 * 60;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const PING_INTERVAL: Duration = Duration::from_secs(30);
const PONG_TIMEOUT_SECONDS: i64 = 45;
const BACKOFF_MIN: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(300);
const STABLE_FOR: time::Duration = time::Duration::minutes(1);
const HELLO_ID: &str = "hello";

/// What this replica last learnt from Cloud Services.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// The socket is open and Cloud Services answered `hello`.
    pub connected: bool,
    /// Cloud Services' last `hello` said this server is hosted on Mattrax Cloud.
    pub hosted: bool,
}

struct Call {
    request: ServerRequest,
    reply: oneshot::Sender<Outcome>,
}

/// Why Cloud Services didn't answer a request.
#[derive(Debug)]
pub enum CallError {
    /// This replica isn't connected to Cloud Services.
    NotConnected,
    /// Cloud Services refused, or didn't answer in time.
    Refused {
        code: String,
        message: String,
    },
    Internal(String),
}

/// The handle handlers use to reach this replica's connection.
pub struct Services {
    status: watch::Sender<Status>,
    calls: mpsc::UnboundedSender<Call>,
    receiver: Mutex<Option<mpsc::UnboundedReceiver<Call>>>,
    key: OnceCell<SigningKey>,
    client_secret: watch::Sender<Option<String>>,
}

impl std::fmt::Debug for Services {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Services")
            .field("status", &*self.status.borrow())
            .finish_non_exhaustive()
    }
}

impl Default for Services {
    fn default() -> Self {
        let (calls, receiver) = mpsc::unbounded_channel();
        Self {
            status: watch::Sender::new(Status::default()),
            calls,
            receiver: Mutex::new(Some(receiver)),
            key: OnceCell::new(),
            client_secret: watch::Sender::new(None),
        }
    }
}

impl Services {
    pub fn status(&self) -> Status {
        *self.status.borrow()
    }

    /// The secret this server authenticates with as its Mattrax SSO client, from
    /// Cloud Services' last `hello` reply on this replica.
    pub fn client_secret(&self) -> Option<String> {
        self.client_secret.borrow().clone()
    }

    pub(crate) fn set_key(&self, key: SigningKey) {
        let _ = self.key.set(key);
    }

    /// Keeps the Mattrax SSO client secret a `hello` reply carried.
    pub fn set_client_secret(&self, secret: String) {
        self.client_secret.send_replace(Some(secret));
    }

    /// Waits until the connection's status satisfies `ready`.
    pub async fn wait_for(&self, ready: impl Fn(&Status) -> bool) {
        let mut receiver = self.status.subscribe();
        let _ = receiver.wait_for(ready).await;
    }
}

/// The server key, generated and stored the first time any replica needs it.
pub async fn server_key(state: &ApiState) -> Result<SigningKey, String> {
    state
        .services
        .key
        .get_or_try_init(|| load_or_create_key(state))
        .await
        .cloned()
}

async fn load_or_create_key(state: &ApiState) -> Result<SigningKey, String> {
    load_key(&state.depot, &state.crypto, &*state.entropy).await
}

/// The server key, loaded or created before the state is built, so Mattrax SSO
/// knows its client ID.
pub async fn load_key(
    depot: &mttx_depot::Depot,
    crypto: &crate::crypto::SecretCrypto,
    entropy: &dyn mttx_domain::Entropy,
) -> Result<SigningKey, String> {
    let stored = match depot
        .pki_state_get(SERVER_KEY_STATE)
        .await
        .map_err(|error| error.to_string())?
    {
        Some(value) => value,
        None => {
            let key = SigningKey::generate(entropy);
            let der = key.to_pkcs8_der().map_err(|error| error.to_string())?;
            let sealed = crypto
                .encrypt_bytes(SERVER_KEY_PURPOSE, &der)
                .map_err(|error| error.to_string())?;
            depot
                .pki_state_insert_if_absent(SERVER_KEY_STATE, &sealed)
                .await
                .map_err(|error| error.to_string())?
        }
    };
    let der = crypto
        .decrypt_bytes(SERVER_KEY_PURPOSE, &stored)
        .map_err(|error| format!("could not decrypt the server key: {error}"))?;
    SigningKey::from_pkcs8_der(&der).map_err(|error| error.to_string())
}

/// The server key's ID, when Cloud Services is on.
pub async fn key_id(state: &ApiState) -> Result<Option<String>, String> {
    if !state.services_enabled() {
        return Ok(None);
    }
    server_key(state).await.map(|key| Some(key.fingerprint()))
}

/// The API's view of this replica's connection.
pub fn api_state(state: &ApiState) -> mttx_api::ServicesState {
    if !state.services_enabled() {
        mttx_api::ServicesState::Off
    } else if state.services.status().connected {
        mttx_api::ServicesState::Connected
    } else {
        mttx_api::ServicesState::Disconnected
    }
}

/// Has Cloud Services sign an APNs CSR over this replica's connection.
pub async fn sign_apns(
    state: &ApiState,
    tenant: &TenantId,
    csr_der: &[u8],
) -> Result<Vec<u8>, CallError> {
    let request = ServerRequest::ApnsSign(ApnsSign {
        tenant_id: tenant.clone(),
        csr: base64::engine::general_purpose::STANDARD.encode(csr_der),
    });
    let body = call(state, request).await?;
    let signed: ApnsSignReply =
        serde_json::from_value(body).map_err(|error| CallError::Internal(error.to_string()))?;
    Ok(signed.plist.into_bytes())
}

fn send(state: &ApiState, request: ServerRequest) -> Result<oneshot::Receiver<Outcome>, CallError> {
    if !state.services.status().connected {
        return Err(CallError::NotConnected);
    }
    let (reply, answer) = oneshot::channel();
    state
        .services
        .calls
        .send(Call { request, reply })
        .map_err(|_| CallError::NotConnected)?;
    Ok(answer)
}

async fn answer(answer: oneshot::Receiver<Outcome>) -> Result<serde_json::Value, CallError> {
    match tokio::time::timeout(REQUEST_TIMEOUT, answer).await {
        Ok(Ok(Outcome::Ok(body))) => Ok(body),
        Ok(Ok(Outcome::Error(error))) => Err(CallError::Refused {
            code: error.code,
            message: error.message,
        }),
        Ok(Err(_)) => Err(CallError::NotConnected),
        Err(_) => Err(CallError::Refused {
            code: "timeout".to_owned(),
            message: "Cloud Services didn't answer in time".to_owned(),
        }),
    }
}

async fn call(state: &ApiState, request: ServerRequest) -> Result<serde_json::Value, CallError> {
    answer(send(state, request)?).await
}

/// Tells Cloud Services this server purged a tenant. Dropped when this replica isn't connected.
pub fn purged(state: &ApiState, tenant: &TenantId) {
    let Ok(waiting) = send(
        state,
        ServerRequest::Purged(Purged {
            tenant_id: tenant.clone(),
        }),
    ) else {
        return;
    };
    state.spawn(async move {
        if let Err(CallError::Refused { code, message }) = answer(waiting).await {
            tracing::warn!(%code, %message, "services: Cloud Services refused a purge notification");
        }
    });
}

/// The WebSocket URL of Cloud Services' connection endpoint, and the origin the upgrade
/// is signed for.
pub fn connect_url(services_url: &str) -> Result<(url::Url, String), String> {
    let mut url = url::Url::parse(services_url).map_err(|error| error.to_string())?;
    let audience = url.origin().ascii_serialization();
    let scheme = match url.scheme() {
        "https" => "wss",
        "http" => "ws",
        other => return Err(format!("Cloud Services URL has scheme {other}")),
    };
    url.set_scheme(scheme)
        .map_err(|()| "could not build the Cloud Services WebSocket URL".to_owned())?;
    url.set_path(mttx_services_sdk::CONNECT_PATH);
    Ok((url, audience))
}

/// Answers Cloud Services' `access`: every non-deleted tenant whose access grants the
/// account anything, with its permission names.
pub async fn access(state: &ApiState, request: &AccessRequest) -> Result<AccessReply, String> {
    let Some(identity) = state.mattrax_identity() else {
        return Ok(AccessReply {
            tenants: Vec::new(),
        });
    };
    let tenants = crate::env::tenant_access(&state.env(), false).await?;
    Ok(AccessReply {
        tenants: crate::access::account_access(
            &identity,
            &request.account,
            tenants
                .iter()
                .map(|(tenant, access)| (&tenant.id, tenant.name.as_str(), &**access)),
        ),
    })
}

/// The allowance Cloud Services last answered for `tenant`: `None` until it answers.
pub async fn allowance(state: &ApiState, tenant: &TenantId) -> Result<Option<Allowance>, String> {
    state
        .depot
        .tenant_record(tenant)
        .await
        .map_err(|error| error.to_string())?
        .and_then(|record| record.services_allowance)
        .map(|stored| serde_json::from_str(&stored).map_err(|error| error.to_string()))
        .transpose()
}

/// Tells Cloud Services how many devices `tenant` has over this replica's connection,
/// and stores the allowance it answers.
pub async fn report_usage(state: &ApiState, tenant: &TenantId) -> Result<Allowance, CallError> {
    let internal = |error: String| CallError::Internal(error);
    let active_devices = state
        .depot
        .tenant_enrolled_device_count(tenant)
        .await
        .map_err(|error| internal(error.to_string()))?;
    let request = ServerRequest::Usage(Usage {
        tenant_id: tenant.clone(),
        active_devices,
    });
    let body = call(state, request).await?;
    let allowance: Allowance =
        serde_json::from_value(body).map_err(|error| internal(error.to_string()))?;
    let stored = serde_json::to_string(&allowance).map_err(|error| internal(error.to_string()))?;
    let grant = state.authority.system::<AllowanceRefresh>(tenant.clone());
    state
        .depot
        .tenant_services_allowance_set(&grant, &stored)
        .await
        .map_err(|error| internal(error.to_string()))?;
    Ok(allowance)
}

/// The most active devices `tenant` may have: the lower of its configuration's
/// `max_devices` and its Cloud Services allowance. A stored allowance that is still
/// valid and admits one more device is used as it is. Otherwise, and for a tenant
/// without one on a server Cloud Services last called hosted, Cloud Services is asked
/// first. When it can't answer, a valid allowance stays, an expired one falls back
/// to its free devices, and a hosted tenant without one admits no new device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LimitPlan {
    Use(Option<u32>),
    Ask,
}

fn plan_limit(stored: Option<&Allowance>, active: u32, now: i64, hosted: bool) -> LimitPlan {
    match stored {
        Some(Allowance::Hosted(allowance))
            if allowance.valid_at(now) && allowance.admits(active) =>
        {
            LimitPlan::Use(allowance.allowed_devices)
        }
        Some(Allowance::Unlimited) | None if !hosted => LimitPlan::Use(None),
        _ => LimitPlan::Ask,
    }
}

fn fresh_limit(allowance: Allowance) -> Option<u32> {
    match allowance {
        Allowance::Unlimited => None,
        Allowance::Hosted(allowance) => allowance.allowed_devices,
    }
}

fn fallback_limit(stored: Option<&Allowance>, now: i64) -> Option<u32> {
    match stored {
        Some(Allowance::Hosted(allowance)) if allowance.valid_at(now) => allowance.allowed_devices,
        Some(Allowance::Hosted(allowance)) => Some(allowance.free_devices),
        Some(Allowance::Unlimited) | None => Some(0),
    }
}

fn effective_limit(max_devices: Option<u32>, limit: Option<u32>) -> Option<u32> {
    match (max_devices, limit) {
        (Some(max), Some(limit)) => Some(max.min(limit)),
        (max, limit) => max.or(limit),
    }
}

pub async fn device_limit(
    state: &ApiState,
    tenant: &TenantId,
    max_devices: Option<u32>,
) -> Result<Option<u32>, String> {
    let now = state.now().unix_timestamp();
    let stored = allowance(state, tenant).await?;
    let active = state
        .depot
        .tenant_enrolled_device_count(tenant)
        .await
        .map_err(|error| error.to_string())?;
    let limit = match plan_limit(stored.as_ref(), active, now, state.services.status().hosted) {
        LimitPlan::Use(limit) => limit,
        LimitPlan::Ask => match report_usage(state, tenant).await {
            Ok(allowance) => fresh_limit(allowance),
            Err(error) => {
                tracing::info!(%tenant, ?error, "services: enforced the stored allowance");
                fallback_limit(stored.as_ref(), now)
            }
        },
    };
    Ok(effective_limit(max_devices, limit))
}

/// A device joined `tenant`: a hosted server reports its devices so Cloud Services
/// meters them and answers a fresh allowance.
pub async fn enrolled(state: &ApiState, tenant: &TenantId) {
    let status = state.services.status();
    if !(status.connected && status.hosted) {
        return;
    }
    if let Err(error) = report_usage(state, tenant).await {
        tracing::warn!(%tenant, ?error, "services: could not report usage");
    }
}

/// A hosted server reports every active tenant's devices, once an hour across replicas.
pub async fn report_all(state: &ApiState) {
    let status = state.services.status();
    if !(status.connected && status.hosted) {
        return;
    }
    match lease::try_acquire(
        &state.depot,
        &*state.clock,
        &*state.entropy,
        "usage",
        USAGE_LEASE,
        USAGE_EVERY_SECONDS,
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => return,
        Err(error) => {
            tracing::error!(%error, "services: could not take the usage lease");
            return;
        }
    }
    let tenants = match state.depot.tenant_list(false).await {
        Ok(tenants) => tenants,
        Err(error) => {
            tracing::error!(%error, "services: could not list tenants for usage");
            return;
        }
    };
    for tenant in tenants {
        if let Err(error) = report_usage(state, &tenant.id).await {
            tracing::warn!(tenant = %tenant.id, ?error, "services: could not report usage");
        }
    }
}

async fn handle(state: &ApiState, request: CloudRequest) -> Outcome {
    let result = match request {
        CloudRequest::Access(request) => access(state, &request)
            .await
            .and_then(|reply| Outcome::ok(&reply).map_err(|error| error.to_string())),
    };
    result.unwrap_or_else(|error| {
        tracing::error!(%error, "services: could not answer a Cloud Services request");
        Outcome::error("internal", "the server could not answer")
    })
}

/// This replica's connection to Cloud Services.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Kind)]
pub enum Connection {
    /// Opening the signed upgrade, after `attempt` connections in a row closed before
    /// Cloud Services answered `hello`.
    Connecting { attempt: u32 },
    /// Open, waiting for Cloud Services to answer `hello`.
    Greeting { attempt: u32 },
    /// Cloud Services answered `hello` at `since`, after `attempt` connections in a row closed early.
    Serving {
        since: time::OffsetDateTime,
        attempt: u32,
    },
    /// Closed, waiting to reconnect.
    Waiting { attempt: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Kind)]
pub enum ConnectionEvent {
    Start,
    Connected,
    HelloReplied,
    Closed,
    TimerFired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionEffect {
    Connect,
    SendHello,
    Wait(Duration),
}

/// An event the connection's state doesn't expect.
#[derive(Debug)]
pub struct Unexpected;

pub struct Reconnect;

transitions! {
    Reconnect {
        _ : Start => Connecting,
        Connecting : Connected => Greeting,
        Connecting : Closed => Waiting,
        Greeting : HelloReplied => Serving,
        Greeting : Closed => Waiting,
        Serving : Closed => Waiting,
        Waiting : TimerFired => Connecting,
    }
}

impl Machine for Reconnect {
    type State = Connection;
    type Event = ConnectionEvent;
    type Effect = ConnectionEffect;
    type Error = Unexpected;

    fn step(
        state: Option<&Connection>,
        event: ConnectionEvent,
        cx: &Cx<'_>,
    ) -> Result<Next<Self>, Unexpected> {
        let wait = |attempt: u32| {
            (
                Connection::Waiting { attempt },
                ConnectionEffect::Wait(backoff(attempt, cx)),
            )
        };
        let (next, effect) = match (state, event) {
            (None, ConnectionEvent::Start) => (
                Connection::Connecting { attempt: 0 },
                ConnectionEffect::Connect,
            ),
            (Some(&Connection::Connecting { attempt }), ConnectionEvent::Connected) => (
                Connection::Greeting { attempt },
                ConnectionEffect::SendHello,
            ),
            (Some(&Connection::Greeting { attempt }), ConnectionEvent::HelloReplied) => {
                return Ok(Next::new(
                    Some(Connection::Serving {
                        since: cx.now,
                        attempt,
                    }),
                    Vec::new(),
                ));
            }
            (Some(&Connection::Serving { since, attempt }), ConnectionEvent::Closed) => {
                if cx.now - since >= STABLE_FOR {
                    wait(0)
                } else {
                    wait(attempt.saturating_add(1))
                }
            }
            (
                Some(&(Connection::Connecting { attempt } | Connection::Greeting { attempt })),
                ConnectionEvent::Closed,
            ) => wait(attempt.saturating_add(1)),
            (Some(&Connection::Waiting { attempt }), ConnectionEvent::TimerFired) => (
                Connection::Connecting { attempt },
                ConnectionEffect::Connect,
            ),
            _ => return Err(Unexpected),
        };
        Ok(Next::new(Some(next), vec![effect]))
    }
}

/// How long to wait before reconnecting after `attempt` connections in a row closed
/// before Cloud Services answered `hello`: doubling from 1 s to 5 min, with jitter.
fn backoff(attempt: u32, cx: &Cx<'_>) -> Duration {
    let base = BACKOFF_MIN
        .saturating_mul(1 << attempt.min(16))
        .min(BACKOFF_MAX);
    let mut bytes = [0u8; 2];
    cx.entropy.fill_bytes(&mut bytes);
    let jitter = base / 2 * u32::from(u16::from_le_bytes(bytes)) / u32::from(u16::MAX);
    (base / 2 + jitter).clamp(BACKOFF_MIN, BACKOFF_MAX)
}

fn advance(
    state: &ApiState,
    connection: &mut Option<Connection>,
    event: ConnectionEvent,
) -> Option<ConnectionEffect> {
    let entropy = DomainEntropy(&*state.entropy);
    let cx = Cx {
        now: state.now().to_offset_date_time(),
        entropy: &entropy,
    };
    let (_, next) = mttx_machine::run::<Reconnect>(connection.as_ref(), event, &cx)
        .ok()?
        .into_parts();
    *connection = next.state;
    next.effects.into_iter().next()
}

fn closed(state: &ApiState, reason: &str) -> ConnectionEvent {
    state
        .services
        .status
        .send_modify(|status| status.connected = false);
    tracing::warn!(%reason, "services: the connection to Cloud Services closed");
    ConnectionEvent::Closed
}

async fn connect(state: &ApiState, url: &url::Url, audience: &str) -> Result<WebSocket, String> {
    let key = server_key(state).await?;
    let connect = key
        .connect(audience, state.now().unix_timestamp(), &*state.entropy)
        .map_err(|error| error.to_string())?;
    let mut request = WebSocketRequest::new(url.clone());
    for (name, value) in connect.headers() {
        request.headers.insert(
            name,
            http::HeaderValue::from_str(&value).map_err(|error| error.to_string())?,
        );
    }
    state
        .egress
        .connect(Policy::Trusted, request)
        .await
        .map_err(|error| match error.status() {
            Some(http::StatusCode::UNAUTHORIZED) => format!(
                "{error}: Cloud Services refuses an upgrade signed more than 5 minutes from its time, so check this server's clock is right and synchronised with NTP"
            ),
            _ => error.to_string(),
        })
}

/// Says `hello` and serves requests both ways until the connection closes, and why.
async fn serve(
    state: &Arc<ApiState>,
    mut socket: WebSocket,
    calls: &mut mpsc::UnboundedReceiver<Call>,
    connection: &mut Option<Connection>,
) -> String {
    let hello = ServerRequest::Hello(Hello {
        origin: state.base_url().to_owned(),
        version: mttx_version::version!().to_owned(),
    });
    let hello = encode(&RequestFrame {
        id: HELLO_ID.to_owned(),
        request: hello,
    });
    if let Err(error) = socket.sink.send(hello).await {
        return error.to_string();
    }
    let (responses, mut answered) = mpsc::unbounded_channel::<ResponseFrame>();
    let mut waiting: BTreeMap<String, oneshot::Sender<Outcome>> = BTreeMap::new();
    let mut next_id = 0_u64;
    let mut unanswered: Option<i64> = None;
    let mut hello_timeout = std::pin::pin!(tokio::time::sleep(REQUEST_TIMEOUT));
    let mut ping =
        tokio::time::interval_at(tokio::time::Instant::now() + PING_INTERVAL, PING_INTERVAL);
    loop {
        let greeted = matches!(connection, Some(Connection::Serving { .. }));
        let wake = std::future::poll_fn(|cx| {
            if let Poll::Ready(frame) = socket.stream.poll_next_unpin(cx) {
                return Poll::Ready(Wake::Frame(frame));
            }
            if let Poll::Ready(Some(response)) = answered.poll_recv(cx) {
                return Poll::Ready(Wake::Answered(response));
            }
            if greeted && let Poll::Ready(call) = calls.poll_recv(cx) {
                return Poll::Ready(Wake::Call(call));
            }
            if !greeted && hello_timeout.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Wake::HelloTimeout);
            }
            if ping.poll_tick(cx).is_ready() {
                return Poll::Ready(Wake::Ping);
            }
            Poll::Pending
        })
        .await;
        let write = match wake {
            Wake::Frame(None) => return "Cloud Services closed the connection".to_owned(),
            Wake::Frame(Some(Err(error))) => return error.to_string(),
            Wake::Frame(Some(Ok(text))) => {
                unanswered = None;
                match decode_server_inbound(&text) {
                    Err(error) => {
                        return format!("Cloud Services sent an unreadable frame: {error}");
                    }
                    Ok(ServerInbound::Pong) => None,
                    Ok(ServerInbound::Request(RequestFrame { id, request })) => {
                        let task = Arc::clone(state);
                        let responses = responses.clone();
                        state.spawn(async move {
                            let outcome = handle(&task, request).await;
                            let _ = responses.send(ResponseFrame { id, outcome });
                        });
                        None
                    }
                    Ok(ServerInbound::Response(ResponseFrame { id, outcome }))
                        if id == HELLO_ID =>
                    {
                        match hello_reply(outcome) {
                            Ok(reply) => {
                                advance(state, connection, ConnectionEvent::HelloReplied);
                                state.services.set_client_secret(reply.client_secret);
                                state.services.status.send_replace(Status {
                                    connected: true,
                                    hosted: reply.hosted,
                                });
                            }
                            Err(reason) => return reason,
                        }
                        None
                    }
                    Ok(ServerInbound::Response(ResponseFrame { id, outcome })) => {
                        if let Some(waiter) = waiting.remove(&id) {
                            let _ = waiter.send(outcome);
                        }
                        None
                    }
                }
            }
            Wake::Answered(response) => Some(encode(&response)),
            Wake::Call(None) => return "the server is shutting down".to_owned(),
            Wake::Call(Some(Call { request, reply })) => {
                next_id += 1;
                let id = next_id.to_string();
                waiting.insert(id.clone(), reply);
                Some(encode(&RequestFrame { id, request }))
            }
            Wake::HelloTimeout => return "Cloud Services didn't answer hello".to_owned(),
            Wake::Ping => {
                let now = state.now().unix_timestamp();
                if unanswered.is_some_and(|since| now - since >= PONG_TIMEOUT_SECONDS) {
                    return "Cloud Services didn't answer a ping".to_owned();
                }
                unanswered.get_or_insert(now);
                waiting.retain(|_, waiter| !waiter.is_closed());
                Some(PING.to_owned())
            }
        };
        if let Some(text) = write
            && let Err(error) = socket.sink.send(text).await
        {
            return error.to_string();
        }
    }
}

enum Wake {
    Frame(Option<Result<String, mttx_egress::Error>>),
    Answered(ResponseFrame),
    Call(Option<Call>),
    HelloTimeout,
    Ping,
}

fn hello_reply(outcome: Outcome) -> Result<HelloReply, String> {
    match outcome {
        Outcome::Ok(body) => serde_json::from_value(body)
            .map_err(|error| format!("Cloud Services answered hello with {error}")),
        Outcome::Error(error) => Err(format!("Cloud Services refused hello: {}", error.message)),
    }
}

/// This replica's connection to Cloud Services: connects, says `hello`, serves requests
/// both ways and reconnects with backoff when it closes. Returns at once when Cloud
/// Services is off, or when another `run` already owns the connection.
pub async fn run(state: Arc<ApiState>) {
    let Some(services_url) = state.settings.services_url.clone() else {
        return;
    };
    let (url, audience) = match connect_url(&services_url) {
        Ok(url) => url,
        Err(error) => {
            tracing::error!(%error, "services: invalid Cloud Services URL");
            return;
        }
    };
    let Some(mut calls) = state.services.receiver.lock().await.take() else {
        return;
    };
    let mut connection = None;
    let mut socket = None;
    let mut effect = advance(&state, &mut connection, ConnectionEvent::Start);
    while let Some(next) = effect {
        let event = match next {
            ConnectionEffect::Connect => match connect(&state, &url, &audience).await {
                Ok(opened) => {
                    socket = Some(opened);
                    ConnectionEvent::Connected
                }
                Err(reason) => closed(&state, &reason),
            },
            ConnectionEffect::SendHello => {
                let reason = match socket.take() {
                    Some(socket) => serve(&state, socket, &mut calls, &mut connection).await,
                    None => "no socket to say hello on".to_owned(),
                };
                closed(&state, &reason)
            }
            ConnectionEffect::Wait(wait) => {
                let mut wait = std::pin::pin!(tokio::time::sleep(wait));
                let shutting_down = std::future::poll_fn(|cx| {
                    loop {
                        if wait.as_mut().poll(cx).is_ready() {
                            return Poll::Ready(false);
                        }
                        match calls.poll_recv(cx) {
                            Poll::Ready(Some(_)) => {}
                            Poll::Ready(None) => return Poll::Ready(true),
                            Poll::Pending => return Poll::Pending,
                        }
                    }
                })
                .await;
                if shutting_down {
                    return;
                }
                ConnectionEvent::TimerFired
            }
        };
        effect = advance(&state, &mut connection, event);
    }
}

#[cfg(test)]
mod tests {
    use mttx_machine::check::{Limits, Spec, Stepped, explore};

    use super::*;

    struct Fill(u8);

    impl mttx_machine::Entropy for Fill {
        fn fill_bytes(&self, dst: &mut [u8]) {
            dst.fill(self.0);
        }
    }

    fn cx(entropy: &Fill) -> Cx<'_> {
        Cx {
            now: time::OffsetDateTime::UNIX_EPOCH,
            entropy,
        }
    }

    fn hosted(allowed_devices: Option<u32>, free_devices: u32, valid_until: i64) -> Allowance {
        Allowance::Hosted(mttx_services_sdk::HostedAllowance {
            allowed_devices,
            free_devices,
            valid_until,
        })
    }

    #[tear_pbt::test]
    fn a_valid_stored_allowance_is_reused_only_when_it_admits_another_device(
        allowed: Option<u32>,
        active: u32,
        now: i64,
        valid_until: i64,
        hosted_server: bool,
    ) {
        let allowance = hosted(allowed, 3, valid_until);
        let admits = match &allowance {
            Allowance::Hosted(allowance) => allowance.admits(active),
            Allowance::Unlimited => false,
        };
        let plan = plan_limit(Some(&allowance), active, now, hosted_server);
        if now < valid_until && admits {
            assert_eq!(plan, LimitPlan::Use(allowed));
        } else {
            assert_eq!(plan, LimitPlan::Ask);
        }
    }

    #[tear_pbt::test]
    fn a_self_hosted_server_without_a_stored_allowance_never_asks(hosted_server: bool) {
        let plan = plan_limit(None, 100, 0, hosted_server);
        assert_eq!(
            plan,
            if hosted_server {
                LimitPlan::Ask
            } else {
                LimitPlan::Use(None)
            }
        );
    }

    #[tear_pbt::test]
    fn fallback_keeps_a_valid_allowance_uses_free_devices_when_expired_and_asks_if_missing(
        allowed: Option<u32>,
        free_devices: u32,
        now: i64,
        valid_until: i64,
    ) {
        let allowance = hosted(allowed, free_devices, valid_until);
        let expected = if now < valid_until {
            allowed
        } else {
            Some(free_devices)
        };
        assert_eq!(fallback_limit(Some(&allowance), now), expected);
        assert_eq!(fallback_limit(None, now), Some(0));
        assert_eq!(fallback_limit(Some(&Allowance::Unlimited), now), Some(0));
    }

    #[tear_pbt::test]
    fn effective_limit_is_the_lower_configured_or_allowance_limit(
        max_devices: Option<u32>,
        limit: Option<u32>,
    ) {
        let effective = effective_limit(max_devices, limit);
        match (max_devices, limit) {
            (Some(max), Some(limit)) => assert_eq!(effective, Some(max.min(limit))),
            (Some(max), None) => assert_eq!(effective, Some(max)),
            (None, Some(limit)) => assert_eq!(effective, Some(limit)),
            (None, None) => assert_eq!(effective, None),
        }
    }

    #[tear_pbt::test]
    fn backoff_stays_between_one_second_and_five_minutes(attempt: u32, byte: u8) {
        let wait = backoff(attempt, &cx(&Fill(byte)));
        assert!((BACKOFF_MIN..=BACKOFF_MAX).contains(&wait));
    }

    #[tear_pbt::test]
    fn every_close_waits_once_before_one_reconnect(events: Vec<(u8, u8)>) {
        let all = [
            ConnectionEvent::Start,
            ConnectionEvent::Connected,
            ConnectionEvent::HelloReplied,
            ConnectionEvent::Closed,
            ConnectionEvent::TimerFired,
        ];
        let mut coverage = mttx_machine::Coverage::new::<Reconnect>();
        let mut state = None;
        let mut open = false;
        for (event, byte) in events {
            let event = all[usize::from(event) % all.len()];
            let entropy = Fill(byte);
            let Ok(transition) =
                mttx_machine::run::<Reconnect>(state.as_ref(), event, &cx(&entropy))
            else {
                continue;
            };
            coverage.record(&transition).expect("a table row");
            let (_, next) = transition.into_parts();
            match (event, next.effects.as_slice()) {
                (ConnectionEvent::Closed, [ConnectionEffect::Wait(wait)]) => {
                    assert!((BACKOFF_MIN..=BACKOFF_MAX).contains(wait));
                    open = false;
                }
                (ConnectionEvent::Closed, effects) => panic!("closed without a wait: {effects:?}"),
                (_, [ConnectionEffect::Connect]) => {
                    assert!(!open, "connected twice without a close");
                    open = true;
                }
                _ => {}
            }
            state = next.state;
        }
    }

    const ATTEMPT_LIMIT: u32 = 18;

    struct ReconnectSpec;

    impl Spec for ReconnectSpec {
        type Machine = Reconnect;
        type Key = String;

        fn key(&self, state: Option<&Connection>) -> String {
            format!("{state:?}")
        }

        fn fills(&self) -> Vec<u8> {
            vec![0, 255]
        }

        fn clocks(&self, state: Option<&Connection>) -> Vec<time::OffsetDateTime> {
            match state {
                Some(Connection::Serving { since, .. }) => [
                    since.checked_add(STABLE_FOR - time::Duration::seconds(1)),
                    since.checked_add(STABLE_FOR),
                ]
                .into_iter()
                .flatten()
                .collect(),
                _ => vec![time::OffsetDateTime::UNIX_EPOCH],
            }
        }

        fn events(
            &self,
            state: Option<&Connection>,
            _now: time::OffsetDateTime,
        ) -> Vec<ConnectionEvent> {
            let mut events = vec![
                ConnectionEvent::Start,
                ConnectionEvent::Connected,
                ConnectionEvent::HelloReplied,
                ConnectionEvent::TimerFired,
            ];
            let attempt = match state {
                Some(
                    Connection::Connecting { attempt }
                    | Connection::Greeting { attempt }
                    | Connection::Waiting { attempt }
                    | Connection::Serving { attempt, .. },
                ) => Some(*attempt),
                _ => None,
            };
            if !matches!(attempt, Some(attempt) if attempt >= ATTEMPT_LIMIT) {
                events.push(ConnectionEvent::Closed);
            }
            events
        }

        fn label(&self, event: &ConnectionEvent) -> String {
            format!("{event:?}")
        }

        fn step(&self, stepped: &Stepped<'_, Reconnect>) -> Result<(), String> {
            if *stepped.event != ConnectionEvent::Closed {
                return Ok(());
            }
            let Ok(next) = stepped.outcome else {
                return Ok(());
            };
            let [ConnectionEffect::Wait(wait)] = next.effects.as_slice() else {
                return Err(format!(
                    "a close from {:?} emitted {:?}",
                    stepped.from, next.effects
                ));
            };
            if !(BACKOFF_MIN..=BACKOFF_MAX).contains(wait) {
                return Err(format!("a close from {:?} waited {wait:?}", stepped.from));
            }
            let Some(&Connection::Waiting { attempt: got }) = next.state.as_ref() else {
                return Err(format!("a close from {:?} did not wait", stepped.from));
            };
            let (attempt, elapsed) = match stepped.from {
                Some(&Connection::Serving { since, attempt }) => {
                    (attempt, Some(stepped.now - since))
                }
                Some(&(Connection::Connecting { attempt } | Connection::Greeting { attempt })) => {
                    (attempt, None)
                }
                from => return Err(format!("a close was accepted from {from:?}")),
            };
            match elapsed {
                Some(elapsed) if elapsed >= STABLE_FOR => {
                    if got == 0 && *wait == BACKOFF_MIN {
                        Ok(())
                    } else {
                        Err(format!(
                            "a close {}s after greeting did not reset the backoff: attempt {got}",
                            elapsed.whole_seconds()
                        ))
                    }
                }
                Some(elapsed) if got != attempt.saturating_add(1) => Err(format!(
                    "a close {}s after greeting reset the backoff",
                    elapsed.whole_seconds()
                )),
                None if got != attempt.saturating_add(1) => Err(format!(
                    "a close from {:?} went to attempt {got}",
                    stepped.from
                )),
                _ => Ok(()),
            }
        }

        fn answers(&self, effect: &ConnectionEffect) -> Vec<ConnectionEvent> {
            match effect {
                ConnectionEffect::Connect => {
                    vec![ConnectionEvent::Connected, ConnectionEvent::Closed]
                }
                ConnectionEffect::SendHello => {
                    vec![ConnectionEvent::HelloReplied, ConnectionEvent::Closed]
                }
                ConnectionEffect::Wait(_) => vec![ConnectionEvent::TimerFired],
            }
        }

        fn terminal(&self, state: Option<&Connection>) -> bool {
            matches!(state, Some(Connection::Serving { .. }))
        }
    }

    #[test]
    fn reconnect_is_explored_without_violation_and_covers_its_table() {
        let report = explore(&ReconnectSpec, Limits::default())
            .unwrap_or_else(|violation| panic!("{violation}"));
        assert!(report.exhausted);
        assert_eq!(report.missing, Vec::new());
    }
}
