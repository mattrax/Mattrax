use std::collections::{BTreeMap, VecDeque};
use std::future::Future as _;
use std::sync::Arc;
use std::task::Poll;

use base64::Engine as _;
use futures_util::{SinkExt as _, StreamExt as _};
use mttx_domain::TenantId;
use mttx_egress::{Policy, WebSocket, WebSocketRequest};
use mttx_machine::{Cx, run as step_machine};
use mttx_services_sdk::{
    AccessReply, AccessRequest, ApnsSign, ApnsSignReply, CloudRequest, Connection,
    ConnectionEffect, ConnectionEvent, ConnectionState, Handshake, Hello, HelloReply, Outcome,
    Purged, RequestKind, ServerRequest, SignedIn, SigningKey, TenantFlags, Usage,
    decode_server_inbound, encode,
};
use tokio::sync::{Mutex, OnceCell, mpsc, oneshot, watch};

use crate::lease;
use crate::state::ApiState;

/// Where the server key lives in `pki_state`, encrypted with the server's secret key.
pub const SERVER_KEY_STATE: &str = "services/server_key";
const SERVER_KEY_PURPOSE: &str = "mattrax services server key";
const USAGE_LEASE: &str = "services/usage";
const USAGE_EVERY_SECONDS: i64 = 60 * 60;

/// What this replica last learnt from Cloud Services.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// The socket is open and Cloud Services answered `hello`.
    pub connected: bool,
    /// Cloud Services' last `hello` said this server is hosted on Mattrax Cloud.
    pub hosted: bool,
}

type Waiter = oneshot::Sender<Result<serde_json::Value, CallError>>;

enum Command {
    Respond {
        generation: u64,
        id: String,
        outcome: Outcome,
    },
    Call {
        request: ServerRequest,
        reply: Waiter,
    },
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
    commands: mpsc::UnboundedSender<Command>,
    receiver: Mutex<Option<mpsc::UnboundedReceiver<Command>>>,
    key: OnceCell<SigningKey>,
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
        let (commands, receiver) = mpsc::unbounded_channel();
        Self {
            status: watch::Sender::new(Status::default()),
            commands,
            receiver: Mutex::new(Some(receiver)),
            key: OnceCell::new(),
        }
    }
}

impl Services {
    pub fn status(&self) -> Status {
        *self.status.borrow()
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
    let stored = match state
        .depot
        .pki_state_get(SERVER_KEY_STATE)
        .await
        .map_err(|error| error.to_string())?
    {
        Some(record) => record.value,
        None => {
            let key = SigningKey::generate(&*state.entropy);
            let der = key.to_pkcs8_der().map_err(|error| error.to_string())?;
            let sealed = state
                .crypto
                .encrypt_bytes(SERVER_KEY_PURPOSE, &der)
                .map_err(|error| error.to_string())?;
            state
                .depot
                .pki_state_insert_if_absent(SERVER_KEY_STATE, &sealed, state.now())
                .await
                .map_err(|error| error.to_string())?
        }
    };
    let der = state
        .crypto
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
    let body = call(state, request)?
        .await
        .map_err(|_| CallError::NotConnected)??;
    let signed: ApnsSignReply =
        serde_json::from_value(body).map_err(|error| CallError::Internal(error.to_string()))?;
    Ok(signed.plist.into_bytes())
}

fn call(
    state: &ApiState,
    request: ServerRequest,
) -> Result<oneshot::Receiver<Result<serde_json::Value, CallError>>, CallError> {
    if !state.services.status().connected {
        return Err(CallError::NotConnected);
    }
    let (reply, answer) = oneshot::channel();
    state
        .services
        .commands
        .send(Command::Call { request, reply })
        .map_err(|_| CallError::NotConnected)?;
    Ok(answer)
}

fn notify(state: &ApiState, request: ServerRequest) {
    let kind = request.kind();
    let Ok(answer) = call(state, request) else {
        return;
    };
    state.spawn(async move {
        if let Ok(Err(CallError::Refused { code, message })) = answer.await {
            tracing::warn!(?kind, %code, %message, "services: Cloud Services refused a notification");
        }
    });
}

/// Tells Cloud Services this server received a Mattrax SSO ID token, so it can route the
/// account's dashboard here. Dropped when this replica isn't connected.
pub fn signed_in(state: &ApiState, id_token: &str) {
    notify(
        state,
        ServerRequest::SignedIn(SignedIn {
            id_token: id_token.to_owned(),
        }),
    );
}

/// Tells Cloud Services this server purged a tenant. Dropped when this replica isn't connected.
pub fn purged(state: &ApiState, tenant: &TenantId) {
    notify(
        state,
        ServerRequest::Purged(Purged {
            tenant_id: tenant.clone(),
        }),
    );
}

/// The WebSocket URL of Cloud Services' connection endpoint.
pub fn connect_url(services_url: &str) -> Result<url::Url, String> {
    let mut url = url::Url::parse(services_url).map_err(|error| error.to_string())?;
    let scheme = match url.scheme() {
        "https" => "wss",
        "http" => "ws",
        other => return Err(format!("Cloud Services URL has scheme {other}")),
    };
    url.set_scheme(scheme)
        .map_err(|()| "could not build the Cloud Services WebSocket URL".to_owned())?;
    url.set_path(mttx_services_sdk::CONNECT_PATH);
    Ok(url)
}

/// Answers Cloud Services' `access`: every non-deleted tenant whose access grants the
/// account anything, with its permission names.
pub async fn access(state: &ApiState, request: &AccessRequest) -> Result<AccessReply, String> {
    let Some(identity) = state.mattrax_identity() else {
        return Ok(AccessReply {
            tenants: Vec::new(),
        });
    };
    let tenants = state
        .depot
        .tenant_list_active()
        .await
        .map_err(|error| error.to_string())?;
    let mut compiled = Vec::with_capacity(tenants.len());
    for tenant in tenants {
        let Some((config, _)) = state.active_config_and_version(&tenant.id).await? else {
            continue;
        };
        match state.cached_access(&config).await {
            Ok(access) => compiled.push((tenant.id, tenant.name, access)),
            Err(_) => {
                tracing::error!(tenant = %tenant.id, "services: could not compile a tenant's access")
            }
        }
    }
    Ok(AccessReply {
        tenants: crate::access::account_access(
            &identity,
            &request.account,
            compiled
                .iter()
                .map(|(id, name, access)| (id, name.as_str(), &**access)),
        ),
    })
}

/// The flags Cloud Services last answered for `tenant`: none until it answers.
pub async fn flags(state: &ApiState, tenant: &TenantId) -> Result<TenantFlags, String> {
    match state
        .depot
        .tenant_services_flags(tenant)
        .await
        .map_err(|error| error.to_string())?
    {
        Some(flags) => serde_json::from_str(&flags).map_err(|error| error.to_string()),
        None => Ok(TenantFlags::default()),
    }
}

/// Tells Cloud Services how many devices `tenant` has over this replica's connection,
/// and stores the flags it answers.
pub async fn report_usage(state: &ApiState, tenant: &TenantId) -> Result<TenantFlags, CallError> {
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
    let body = call(state, request)?
        .await
        .map_err(|_| CallError::NotConnected)??;
    let flags: TenantFlags =
        serde_json::from_value(body).map_err(|error| internal(error.to_string()))?;
    let stored = serde_json::to_string(&flags).map_err(|error| internal(error.to_string()))?;
    state
        .depot
        .tenant_services_flags_set(tenant, &stored)
        .await
        .map_err(|error| internal(error.to_string()))?;
    Ok(flags)
}

/// The most active devices `tenant` may have: its configuration's `max_devices`, or none
/// beyond those it has while Cloud Services blocks its enrollment. Stored flags that block
/// are checked with Cloud Services first, so a subscription unblocks at once; they stay
/// when Cloud Services can't answer.
pub async fn device_limit(
    state: &ApiState,
    tenant: &TenantId,
    max_devices: Option<u32>,
) -> Result<Option<u32>, String> {
    if !flags(state, tenant).await?.enrollment_blocked {
        return Ok(max_devices);
    }
    let blocked = match report_usage(state, tenant).await {
        Ok(flags) => flags.enrollment_blocked,
        Err(error) => {
            tracing::info!(%tenant, ?error, "services: kept the stored flags");
            true
        }
    };
    Ok(if blocked { Some(0) } else { max_devices })
}

/// A device joined `tenant`: a hosted server reports its devices so Cloud Services can
/// block enrollment once the free devices are used.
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
        &*state.depot,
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
    let tenants = match state.depot.tenant_list_active().await {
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

struct ShellEntropy<'a>(&'a dyn mttx_domain::Entropy);

impl mttx_machine::Entropy for ShellEntropy<'_> {
    fn fill_bytes(&self, dst: &mut [u8]) {
        self.0.fill_bytes(dst);
    }
}

struct Shell {
    state: Arc<ApiState>,
    url: url::Url,
    machine: Option<ConnectionState>,
    socket: Option<WebSocket>,
    next_id: u64,
    generation: u64,
    waiters: BTreeMap<String, Waiter>,
}

impl Shell {
    fn next_id(&mut self) -> String {
        self.next_id += 1;
        self.next_id.to_string()
    }

    fn greeted(&self) -> bool {
        self.machine
            .as_ref()
            .is_some_and(ConnectionState::is_greeted)
    }

    fn update_status(&self, change: impl FnOnce(&mut Status)) {
        self.state.services.status.send_modify(change);
    }

    async fn step(&mut self, event: ConnectionEvent) {
        let mut queue = VecDeque::from([event]);
        while let Some(event) = queue.pop_front() {
            let entropy = ShellEntropy(&*self.state.entropy);
            let cx = Cx {
                now: self.state.now().to_offset_date_time(),
                entropy: &entropy,
            };
            let Ok(transition) = step_machine::<Connection>(self.machine.as_ref(), event, &cx)
            else {
                continue;
            };
            let (_, next) = transition.into_parts();
            self.machine = next.state;
            let connected = self.greeted();
            self.update_status(|status| status.connected = connected);
            for effect in next.effects {
                self.effect(effect, &mut queue).await;
            }
        }
    }

    async fn effect(&mut self, effect: ConnectionEffect, queue: &mut VecDeque<ConnectionEvent>) {
        match effect {
            ConnectionEffect::Connect => {
                self.generation += 1;
                match connect(&self.state, &self.url).await {
                    Ok(socket) => {
                        self.socket = Some(socket);
                        queue.push_back(ConnectionEvent::Connected);
                    }
                    Err(reason) => queue.push_back(ConnectionEvent::Lost { reason }),
                }
            }
            ConnectionEffect::Authenticate { nonce } => {
                let auth = match server_key(&self.state).await {
                    Ok(key) => key
                        .authenticate(&nonce, &*self.state.entropy)
                        .map_err(|error| error.to_string()),
                    Err(error) => Err(error),
                };
                match auth {
                    Ok(auth) => self.write(encode(&Handshake::Auth(auth)), queue).await,
                    Err(reason) => queue.push_back(ConnectionEvent::Lost { reason }),
                }
            }
            ConnectionEffect::SendHello => {
                let id = self.next_id();
                queue.push_back(ConnectionEvent::Send {
                    id,
                    request: ServerRequest::Hello(Hello {
                        origin: self.state.base_url().to_owned(),
                        version: mttx_version::version!().to_owned(),
                    }),
                });
            }
            ConnectionEffect::Write(text) => self.write(text, queue).await,
            ConnectionEffect::Close { reason } => {
                tracing::warn!(%reason, "services: the connection to Cloud Services closed");
                if let Some(mut socket) = self.socket.take() {
                    let _ = socket.sink.close().await;
                }
            }
            ConnectionEffect::Sleep { .. } => {}
            ConnectionEffect::Handle { id, request } => {
                let state = Arc::clone(&self.state);
                let generation = self.generation;
                self.state.spawn(async move {
                    let outcome = handle(&state, request).await;
                    let _ = state.services.commands.send(Command::Respond {
                        generation,
                        id,
                        outcome,
                    });
                });
            }
            ConnectionEffect::Reply { id, kind, outcome } => {
                self.reply(id, kind, outcome, queue);
            }
        }
    }

    async fn write(&mut self, text: String, queue: &mut VecDeque<ConnectionEvent>) {
        let Some(socket) = self.socket.as_mut() else {
            queue.push_back(ConnectionEvent::Lost {
                reason: "no socket".to_owned(),
            });
            return;
        };
        if let Err(error) = socket.sink.send(text).await {
            queue.push_back(ConnectionEvent::Lost {
                reason: error.to_string(),
            });
        }
    }

    fn reply(
        &mut self,
        id: String,
        kind: RequestKind,
        outcome: Outcome,
        queue: &mut VecDeque<ConnectionEvent>,
    ) {
        match kind {
            RequestKind::Hello => match outcome {
                Outcome::Ok(body) => match serde_json::from_value::<HelloReply>(body) {
                    Ok(hello) => self.hello(&hello, queue),
                    Err(error) => queue.push_back(ConnectionEvent::Lost {
                        reason: format!("Cloud Services answered hello with {error}"),
                    }),
                },
                Outcome::Error(error) => queue.push_back(ConnectionEvent::Lost {
                    reason: format!("Cloud Services refused hello: {}", error.message),
                }),
            },
            RequestKind::SignedIn
            | RequestKind::Usage
            | RequestKind::Purged
            | RequestKind::ApnsSign => {
                let Some(waiter) = self.waiters.remove(&id) else {
                    return;
                };
                let result = match outcome {
                    Outcome::Ok(body) => Ok(body),
                    Outcome::Error(error) => Err(CallError::Refused {
                        code: error.code,
                        message: error.message,
                    }),
                };
                let _ = waiter.send(result);
            }
        }
    }

    fn hello(&self, hello: &HelloReply, queue: &mut VecDeque<ConnectionEvent>) {
        self.update_status(|status| status.hosted = hello.hosted);
        queue.push_back(ConnectionEvent::Greeted);
    }

    async fn command(&mut self, command: Command) {
        let mut queue = VecDeque::new();
        match command {
            Command::Respond {
                generation,
                id,
                outcome,
            } => {
                if generation == self.generation {
                    queue.push_back(ConnectionEvent::Respond { id, outcome });
                }
            }
            Command::Call { request, reply } => {
                if !self.greeted() {
                    let _ = reply.send(Err(CallError::NotConnected));
                    return;
                }
                let id = self.next_id();
                self.waiters.insert(id.clone(), reply);
                queue.push_back(ConnectionEvent::Send { id, request });
            }
        }
        for event in queue {
            self.step(event).await;
        }
        let waiting: Vec<String> = self.waiters.keys().cloned().collect();
        let pending = self
            .machine
            .as_ref()
            .and_then(ConnectionState::session)
            .map(|session| session.pending.clone())
            .unwrap_or_default();
        for id in waiting {
            if !pending.contains_key(&id)
                && let Some(waiter) = self.waiters.remove(&id)
            {
                let _ = waiter.send(Err(CallError::NotConnected));
            }
        }
    }
}

async fn connect(state: &ApiState, url: &url::Url) -> Result<WebSocket, String> {
    let key_id = server_key(state).await?.fingerprint();
    let mut request = WebSocketRequest::new(url.clone());
    request.headers.insert(
        mttx_services_sdk::KEY_ID_HEADER,
        http::HeaderValue::from_str(&key_id).map_err(|error| error.to_string())?,
    );
    state
        .egress
        .connect(Policy::Trusted, request)
        .await
        .map_err(|error| error.to_string())
}

async fn next_frame(socket: &mut Option<WebSocket>) -> Option<Result<String, mttx_egress::Error>> {
    match socket {
        Some(socket) => socket.stream.next().await,
        None => std::future::pending().await,
    }
}

async fn until(state: &ApiState, deadline: Option<time::OffsetDateTime>) {
    let Some(deadline) = deadline else {
        return std::future::pending().await;
    };
    let wait = deadline - state.now().to_offset_date_time();
    let wait = std::time::Duration::try_from(wait).unwrap_or_default();
    tokio::time::sleep(wait).await;
}

enum Wake {
    Frame(Option<Result<String, mttx_egress::Error>>),
    Command(Option<Command>),
    Timer,
}

/// Waits for the next thing to do: a frame first, then a command, then a timer.
async fn wake(
    state: &ApiState,
    socket: &mut Option<WebSocket>,
    commands: &mut mpsc::UnboundedReceiver<Command>,
    deadline: Option<time::OffsetDateTime>,
) -> Wake {
    let mut frame = std::pin::pin!(next_frame(socket));
    let mut timer = std::pin::pin!(until(state, deadline));
    std::future::poll_fn(|cx| {
        if let Poll::Ready(frame) = frame.as_mut().poll(cx) {
            return Poll::Ready(Wake::Frame(frame));
        }
        if let Poll::Ready(command) = commands.poll_recv(cx) {
            return Poll::Ready(Wake::Command(command));
        }
        if let Poll::Ready(()) = timer.as_mut().poll(cx) {
            return Poll::Ready(Wake::Timer);
        }
        Poll::Pending
    })
    .await
}

/// This replica's connection to Cloud Services. Returns at once when Cloud Services is off,
/// or when another `run` already owns the connection.
pub async fn run(state: Arc<ApiState>) {
    let Some(services_url) = state.settings.services_url.clone() else {
        return;
    };
    let url = match connect_url(&services_url) {
        Ok(url) => url,
        Err(error) => {
            tracing::error!(%error, "services: invalid Cloud Services URL");
            return;
        }
    };
    let Some(mut commands) = state.services.receiver.lock().await.take() else {
        return;
    };
    let mut shell = Shell {
        state: Arc::clone(&state),
        url,
        machine: None,
        socket: None,
        next_id: 0,
        generation: 0,
        waiters: BTreeMap::new(),
    };
    shell.step(ConnectionEvent::Start).await;
    loop {
        let deadline = shell
            .machine
            .as_ref()
            .and_then(ConnectionState::next_deadline);
        match wake(&state, &mut shell.socket, &mut commands, deadline).await {
            Wake::Frame(Some(Ok(text))) => {
                let event = match decode_server_inbound(&text) {
                    Ok(frame) => ConnectionEvent::Frame(frame),
                    Err(error) => ConnectionEvent::Lost {
                        reason: format!("Cloud Services sent an unreadable frame: {error}"),
                    },
                };
                shell.step(event).await;
            }
            Wake::Frame(Some(Err(error))) => {
                shell
                    .step(ConnectionEvent::Lost {
                        reason: error.to_string(),
                    })
                    .await;
            }
            Wake::Frame(None) => {
                shell.socket = None;
                shell
                    .step(ConnectionEvent::Lost {
                        reason: "Cloud Services closed the connection".to_owned(),
                    })
                    .await;
            }
            Wake::Command(Some(command)) => shell.command(command).await,
            Wake::Command(None) => return,
            Wake::Timer => shell.step(ConnectionEvent::Tick).await,
        }
    }
}
