//! Cloud Services' side of the server connection, in process: the Durable
//! Object every replica's WebSocket reaches through the `Egress::connect` seam, and
//! the rows Cloud Services keeps for it: the servers it has heard from, the
//! account routes their `signed_in` messages made, the purges they delivered and
//! billing. Its rules mirror `apps/landing`: the handshake, routing requests to the
//! most recently active socket, answering `ping` with `pong`, `hello` with the
//! versioned limits, `signed_in` only for a fresh ID token Cloud issued for the origin
//! the key announced, and `purged` by cancelling that tenant's subscription. It sends the
//! server only what landing sends.

use std::collections::{BTreeMap, BTreeSet};
use std::pin::Pin;
use std::sync::{Arc, MutexGuard, PoisonError, Weak};
use std::task::{Context, Poll};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures_util::{Sink, StreamExt as _};
use mttx_domain::TenantId;
use mttx_egress::{ConnectFuture, WebSocket, WebSocketRequest};
use mttx_services_sdk::signing::verify_auth;
use mttx_services_sdk::{
    ApnsSign, ApnsSignReply, Challenge, CloudInbound, CloudRequest, Empty, Handshake, Hello,
    HelloReply, Limits, Outcome, Purged, RequestFrame, ResponseFrame, ServerRequest, SignedIn,
    decode_cloud_inbound, encode,
};
use serde_json::json;
use tokio::sync::oneshot;

use crate::net::REPLICA_HEADER;
use crate::services::ServicesFake;

/// The devices a hosted tenant without a live subscription may have. Landing
/// allows 5; the simulation allows 1 so a short trial can reach the limit.
pub(crate) const FREE_DEVICES: u32 = 1;
/// APNs signings per server key per day, as landing allows.
pub(crate) const APNS_SIGNS_PER_DAY: u32 = 20;
/// How old an ID token can be and still route its account to a server.
pub(crate) const SIGN_IN_TTL_SECONDS: i64 = 600;
/// How long Cloud Services waits for the server to answer a request.
pub(crate) const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// Subscription statuses that lift the enrollment limit.
const LIVE_STATUSES: [&str; 3] = ["active", "trialing", "past_due"];
/// The permission billing needs.
pub(crate) const BILLING_PERMISSION: &str = "billing:manage";

/// One WebSocket the Durable Object accepted.
#[derive(Debug)]
struct Socket {
    id: u64,
    /// The replica that opened it, from the simulation's own header.
    replica: Option<usize>,
    /// The `X-Mattrax-Key-Id` of the upgrade.
    key_header: String,
    nonce: String,
    /// The key the socket proved, once it authenticated.
    key_id: Option<String>,
    /// When the socket last sent anything, by Cloud Services' activity count.
    active_at: u64,
    /// Cloud Services' end of the socket. `None` once it closed.
    to_server: Option<futures_channel::mpsc::UnboundedSender<String>>,
}

impl Socket {
    fn open(&self) -> bool {
        self.to_server.is_some()
    }
}

/// A `servers` row.
#[derive(Clone, Debug, Default)]
pub(crate) struct ServerRow {
    /// The origin the key announced in `hello`.
    pub origin: Option<String>,
    /// The limits' version, bumped on every subscription change of the server's tenants
    /// and whenever the key joins or leaves `HOSTED_SERVER_KEYS`.
    pub limits_version: u64,
    /// Whether the key was hosted when its limits were last computed.
    pub limits_hosted: bool,
}

/// A tenant's billing row, keyed by its server key and tenant ID.
#[derive(Clone, Debug)]
pub(crate) struct TenantRow {
    pub subscription: Option<&'static str>,
}

impl TenantRow {
    pub(crate) fn subscribed(&self) -> bool {
        self.subscription
            .is_some_and(|status| LIVE_STATUSES.contains(&status))
    }
}

/// What a server forwarded in `signed_in`, and whether Cloud Services took it.
#[derive(Clone, Debug)]
pub(crate) struct SignIn {
    pub key: String,
    /// The account the token names: empty when Cloud Services never issued it.
    pub subject: String,
    /// The origin the key had announced when the token arrived.
    pub origin: String,
    /// Whether Cloud Services issued the token.
    pub genuine: bool,
    /// Whether the token was at most `SIGN_IN_TTL_SECONDS` old and named that origin.
    pub fresh: bool,
    pub accepted: bool,
}

/// A request Cloud Services sent the server that is waiting for its answer.
struct Waiting {
    socket: u64,
    waiter: Option<oneshot::Sender<Outcome>>,
}

/// The Durable Object and the rows Cloud Services keeps.
#[derive(Default)]
pub(crate) struct Cloud {
    sockets: Vec<Socket>,
    next_socket: u64,
    next_request: u64,
    /// Counts every frame, upgrade and close. The world settles the
    /// connection by waiting until it stops moving.
    pub activity: u64,
    /// Replicas whose upgrades Cloud Services refuses: a partition.
    pub blocked: BTreeSet<usize>,
    pub servers: BTreeMap<String, ServerRow>,
    /// Billing rows, by server key and tenant ID.
    pub tenants: BTreeMap<(String, String), TenantRow>,
    /// Routing rows: the account's `sub` and the server key, with the origin
    /// the key announced. Visibility only: every answer comes from the server.
    pub routes: BTreeMap<(String, String), String>,
    /// Every `signed_in` a server forwarded.
    pub sign_ins: Vec<SignIn>,
    /// The tenants whose `purged` a server delivered, by server key.
    pub purges: BTreeSet<(String, String)>,
    waiting: BTreeMap<String, Waiting>,
    /// APNs signings by server key and day.
    apns: BTreeMap<(String, i64), u32>,
    /// Every limits Cloud Services sent, by server key, with whether the key
    /// was hosted then: in `hello` replies and pushes.
    pub limits_sent: Vec<(String, Limits, bool)>,
    /// Every limits Cloud Services sent, by server key and version.
    pub limit_history: BTreeMap<(String, u64), Limits>,
    /// The key the world's replicas proved.
    pub server_key: Option<String>,
    /// Whether the world's server key is in `HOSTED_SERVER_KEYS`.
    pub hosted_world: bool,
    /// Whether the key joined or left `HOSTED_SERVER_KEYS` during the trial.
    pub rehosted: bool,
}

impl Cloud {
    pub(crate) fn hosted(&self, key: &str) -> bool {
        self.hosted_world && self.server_key.as_deref() == Some(key)
    }

    fn authenticated<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a Socket> + 'a {
        self.sockets
            .iter()
            .filter(move |socket| socket.open() && socket.key_id.as_deref() == Some(key))
    }

    /// Whether any socket for `key` is open and authenticated.
    pub(crate) fn connected(&self, key: &str) -> bool {
        self.authenticated(key).next().is_some()
    }

    /// The replicas whose sockets are open and authenticated.
    pub(crate) fn connected_replicas(&self) -> BTreeSet<usize> {
        let Some(key) = self.server_key.as_deref() else {
            return BTreeSet::new();
        };
        self.authenticated(key)
            .filter_map(|socket| socket.replica)
            .collect()
    }

    /// The socket requests go to: the most recently active one. A later socket
    /// wins a tie, as landing's `>=` does.
    fn target(&self, key: &str) -> Option<usize> {
        let mut best: Option<(usize, u64)> = None;
        for (index, socket) in self.sockets.iter().enumerate() {
            if !socket.open() || socket.key_id.as_deref() != Some(key) {
                continue;
            }
            if best.is_none_or(|(_, at)| socket.active_at >= at) {
                best = Some((index, socket.active_at));
            }
        }
        best.map(|(index, _)| index)
    }

    fn write(&mut self, index: usize, text: String) {
        let sent = self.sockets[index]
            .to_server
            .as_ref()
            .is_some_and(|sender| sender.unbounded_send(text).is_ok());
        if !sent {
            self.close(index);
        }
    }

    /// Closes a socket from Cloud Services' side, or records that the server
    /// closed it. Requests waiting on it fail.
    fn close(&mut self, index: usize) {
        self.activity += 1;
        let socket = &mut self.sockets[index];
        if socket.to_server.take().is_none() {
            return;
        }
        let id = socket.id;
        let gone: Vec<String> = self
            .waiting
            .iter()
            .filter(|(_, waiting)| waiting.socket == id)
            .map(|(request, _)| request.clone())
            .collect();
        for request in gone {
            if let Some(waiting) = self.waiting.remove(&request)
                && let Some(waiter) = waiting.waiter
            {
                let _ = waiter.send(Outcome::error(
                    "disconnected",
                    "The server disconnected before it answered.",
                ));
            }
        }
        self.sockets.retain(Socket::open);
    }

    /// Lists or unlists the world's key in `HOSTED_SERVER_KEYS`. Changing it
    /// deploys the Worker, which resets the Durable Object and closes every
    /// socket. Reports whether the status changed.
    pub(crate) fn rehost(&mut self, hosted: bool) -> bool {
        if self.hosted_world == hosted {
            return false;
        }
        self.hosted_world = hosted;
        self.rehosted = true;
        while let Some(index) = self.sockets.iter().position(Socket::open) {
            self.close(index);
        }
        true
    }

    /// Closes the open sockets `replica` opened.
    pub(crate) fn drop_replica(&mut self, replica: usize) -> bool {
        let mut dropped = false;
        while let Some(index) = self
            .sockets
            .iter()
            .position(|socket| socket.open() && socket.replica == Some(replica))
        {
            self.close(index);
            dropped = true;
        }
        dropped
    }

    /// Sends the server a request on its most recently active socket, and
    /// says which replica it went to. `None` when no socket is open.
    pub(crate) fn request(
        &mut self,
        key: &str,
        request: CloudRequest,
        waiter: Option<oneshot::Sender<Outcome>>,
    ) -> Option<Option<usize>> {
        let index = self.target(key)?;
        if let CloudRequest::Limits(limits) = &request {
            self.record_limits(key, limits);
        }
        self.next_request += 1;
        let id = format!("c_{}", self.next_request);
        self.waiting.insert(
            id.clone(),
            Waiting {
                socket: self.sockets[index].id,
                waiter,
            },
        );
        let replica = self.sockets[index].replica;
        self.activity += 1;
        self.write(index, encode(&RequestFrame { id, request }));
        Some(replica)
    }

    /// Forgets requests whose caller stopped waiting.
    pub(crate) fn forget_abandoned(&mut self) {
        self.waiting.retain(|_, waiting| {
            waiting
                .waiter
                .as_ref()
                .is_none_or(|waiter| !waiter.is_closed())
        });
    }

    fn record_limits(&mut self, key: &str, limits: &Limits) {
        let hosted = self.hosted(key);
        self.limits_sent
            .push((key.to_owned(), limits.clone(), hosted));
        self.limit_history
            .insert((key.to_owned(), limits.version), limits.clone());
    }

    /// Landing's `serverLimits`: on a hosted server every tenant without a
    /// live subscription is capped; a self-hosted server has no cap. The
    /// version is bumped first when the key's hosted status changed since its
    /// limits were last computed.
    pub(crate) fn limits(&mut self, key: &str) -> Limits {
        let hosted = self.hosted(key);
        let version = match self.servers.get_mut(key) {
            Some(server) => {
                if server.limits_hosted != hosted {
                    server.limits_hosted = hosted;
                    server.limits_version += 1;
                }
                server.limits_version
            }
            None => 0,
        };
        if !hosted {
            return Limits {
                version,
                limit: None,
                exempt: Vec::new(),
            };
        }
        Limits {
            version,
            limit: Some(FREE_DEVICES),
            exempt: self
                .tenants
                .iter()
                .filter(|((owner, _), row)| owner == key && row.subscribed())
                .filter_map(|((_, tenant), _)| TenantId::parse(tenant).ok())
                .collect(),
        }
    }

    /// Changes a tenant's subscription and bumps its server's limits version,
    /// as landing's webhook does.
    pub(crate) fn subscribe(&mut self, key: &str, tenant: &str, status: &'static str) {
        self.tenants
            .entry((key.to_owned(), tenant.to_owned()))
            .or_insert(TenantRow { subscription: None })
            .subscription = Some(status);
        self.servers
            .entry(key.to_owned())
            .or_default()
            .limits_version += 1;
    }

    /// Cancels a tenant's subscription when its purge is delivered, as landing's
    /// `endTenantBilling` does. Reports whether a live one ended.
    fn end_subscription(&mut self, key: &str, tenant: &str) -> bool {
        let live = self
            .tenants
            .get(&(key.to_owned(), tenant.to_owned()))
            .is_some_and(TenantRow::subscribed);
        if live {
            self.subscribe(key, tenant, "canceled");
        }
        live
    }

    /// The origin the server announced, when Cloud Services has heard from it.
    fn origin(&self, key: &str) -> Option<String> {
        self.servers
            .get(key)
            .and_then(|server| server.origin.clone())
    }

    /// The servers an account is routed to, as `(server key, origin)` pairs.
    pub(crate) fn routes_of(&self, subject: &str) -> Vec<(String, String)> {
        self.routes
            .iter()
            .filter(|((sub, _), _)| sub == subject)
            .map(|((_, key), origin)| (key.clone(), origin.clone()))
            .collect()
    }

    /// Removes an account's route to a server.
    pub(crate) fn unroute(&mut self, subject: &str, key: &str) {
        self.routes.remove(&(subject.to_owned(), key.to_owned()));
    }

    /// Whether the tenant has a live subscription on the server `key`.
    pub(crate) fn subscribed(&self, key: &str, tenant: &str) -> bool {
        self.tenants
            .get(&(key.to_owned(), tenant.to_owned()))
            .is_some_and(TenantRow::subscribed)
    }

    /// The billing row for `tenant` on the server `key`, if one exists.
    pub(crate) fn billing_row(&self, key: &str, tenant: &str) -> Option<&TenantRow> {
        self.tenants.get(&(key.to_owned(), tenant.to_owned()))
    }
}

impl ServicesFake {
    pub(crate) fn cloud(&self) -> MutexGuard<'_, Cloud> {
        self.cloud.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn random_bytes<const N: usize>(&self) -> [u8; N] {
        let mut bytes = [0_u8; N];
        self.entropy.fill_bytes(&mut bytes);
        bytes
    }

    /// The Worker's upgrade route and the Durable Object's `fetch`: accepts the
    /// socket and sends the challenge.
    pub(crate) fn upgrade(&self, request: &WebSocketRequest) -> ConnectFuture<'_> {
        let replica = request
            .headers
            .get(REPLICA_HEADER)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<usize>().ok());
        let key_header = request
            .headers
            .get(mttx_services_sdk::KEY_ID_HEADER)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let path_ok = request.url.path() == mttx_services_sdk::CONNECT_PATH;
        let nonce = STANDARD.encode(self.random_bytes::<32>());
        let accepted = {
            let mut cloud = self.cloud();
            cloud.activity += 1;
            if !path_ok || !key_header.starts_with("sha256:") {
                Err("Cloud Services refused the upgrade")
            } else if replica.is_some_and(|replica| cloud.blocked.contains(&replica)) {
                Err("Cloud Services can't be reached")
            } else {
                let (to_server, from_cloud) = futures_channel::mpsc::unbounded::<String>();
                let _ = to_server.unbounded_send(encode(&Handshake::Challenge(Challenge {
                    nonce: nonce.clone(),
                })));
                cloud.next_socket += 1;
                let id = cloud.next_socket;
                cloud.sockets.push(Socket {
                    id,
                    replica,
                    key_header,
                    nonce,
                    key_id: None,
                    active_at: 0,
                    to_server: Some(to_server),
                });
                Ok((id, from_cloud))
            }
        };
        let fake = self.me.clone();
        Box::pin(async move {
            let (id, from_cloud) = accepted.map_err(mttx_egress::Error::new)?;
            Ok(WebSocket {
                sink: Box::pin(ToCloud { fake, id }),
                stream: Box::pin(from_cloud.map(Ok)),
            })
        })
    }

    /// The Durable Object's `webSocketMessage`.
    fn receive(&self, id: u64, text: &str) -> Result<(), mttx_egress::Error> {
        let mut cloud = self.cloud();
        cloud.activity += 1;
        let Some(index) = cloud
            .sockets
            .iter()
            .position(|socket| socket.id == id && socket.open())
        else {
            return Err(mttx_egress::Error::new("the socket is closed"));
        };
        let Ok(frame) = decode_cloud_inbound(text) else {
            cloud.close(index);
            return Ok(());
        };
        let activity = cloud.activity;
        let Some(key) = cloud.sockets[index].key_id.clone() else {
            let CloudInbound::Auth(auth) = frame else {
                cloud.close(index);
                return Ok(());
            };
            let socket = &cloud.sockets[index];
            match verify_auth(&auth, &socket.nonce) {
                Ok(key) if key == socket.key_header => {
                    let replica = socket.replica;
                    let socket = &mut cloud.sockets[index];
                    socket.key_id = Some(key.clone());
                    socket.active_at = activity;
                    if replica.is_some() && cloud.server_key.is_none() {
                        cloud.server_key = Some(key.clone());
                    }
                    cloud.servers.entry(key).or_default();
                }
                _ => cloud.close(index),
            }
            return Ok(());
        };
        cloud.sockets[index].active_at = activity;
        match frame {
            CloudInbound::Ping => cloud.write(index, mttx_services_sdk::PONG.to_owned()),
            CloudInbound::Auth(_) => cloud.close(index),
            CloudInbound::Request(RequestFrame { id, request }) => {
                let (outcome, follow_ups) = self.handle(&mut cloud, &key, request);
                cloud.write(index, encode(&ResponseFrame { id, outcome }));
                for request in follow_ups {
                    let _ = cloud.request(&key, request, None);
                }
            }
            CloudInbound::Response(ResponseFrame {
                id: request,
                outcome,
            }) => {
                let socket = cloud.sockets[index].id;
                if cloud
                    .waiting
                    .get(&request)
                    .is_some_and(|waiting| waiting.socket == socket)
                    && let Some(waiting) = cloud.waiting.remove(&request)
                    && let Some(waiter) = waiting.waiter
                {
                    let _ = waiter.send(outcome);
                }
            }
        }
        Ok(())
    }

    /// Landing's `handleServerRequest`: the reply, and the requests it sends
    /// the server afterwards.
    fn handle(
        &self,
        cloud: &mut Cloud,
        key: &str,
        request: ServerRequest,
    ) -> (Outcome, Vec<CloudRequest>) {
        let now = self.clock.now().to_offset_date_time().unix_timestamp();
        match request {
            ServerRequest::Hello(Hello { origin, .. }) => {
                cloud.servers.entry(key.to_owned()).or_default().origin = Some(origin);
                let limits = cloud.limits(key);
                cloud.record_limits(key, &limits);
                let reply = HelloReply { limits };
                (Outcome::Ok(json!(reply)), Vec::new())
            }
            ServerRequest::SignedIn(SignedIn { id_token }) => {
                let issued = self.mattrax.issued(&id_token);
                let origin = cloud.origin(key);
                let genuine = issued.is_some();
                let fresh = issued.as_ref().is_some_and(|issued| {
                    let age = now - issued.issued_at;
                    (0..=SIGN_IN_TTL_SECONDS).contains(&age)
                        && origin.as_deref() == Some(issued.audience.as_str())
                });
                let accepted = fresh;
                let (subject, audience) = issued
                    .map(|issued| (issued.subject, issued.audience))
                    .unwrap_or_default();
                let origin_text = origin.clone().unwrap_or_default();
                cloud.sign_ins.push(SignIn {
                    key: key.to_owned(),
                    subject: subject.clone(),
                    origin: origin_text.clone(),
                    genuine,
                    fresh,
                    accepted,
                });
                if accepted {
                    cloud.routes.insert((subject, key.to_owned()), audience);
                    return (Outcome::Ok(json!({})), Vec::new());
                }
                (
                    Outcome::error(
                        "invalid_token",
                        "The ID token is not a fresh Mattrax SSO ID token for this server's origin.",
                    ),
                    Vec::new(),
                )
            }
            ServerRequest::Purged(Purged { tenant_id }) => {
                let tenant = tenant_id.as_str().to_owned();
                let before = cloud.limits(key).version;
                cloud.end_subscription(key, &tenant);
                cloud.purges.insert((key.to_owned(), tenant));
                let limits = cloud.limits(key);
                let follow_ups = if limits.version == before {
                    Vec::new()
                } else {
                    vec![CloudRequest::Limits(limits)]
                };
                (Outcome::Ok(json!(Empty {})), follow_ups)
            }
            ServerRequest::ApnsSign(ApnsSign { csr, .. }) => {
                let Ok(csr) = STANDARD.decode(csr) else {
                    return (
                        Outcome::error("invalid_request", "The apns_sign body is not valid."),
                        Vec::new(),
                    );
                };
                let used = cloud
                    .apns
                    .entry((key.to_owned(), now.div_euclid(86_400)))
                    .or_insert(0);
                if *used >= APNS_SIGNS_PER_DAY {
                    return (
                        Outcome::error("rate_limited", "Too many APNs signings today"),
                        Vec::new(),
                    );
                }
                *used += 1;
                let plist = format!(
                    "<plist><dict><key>PushCertRequestCSR</key><string>{}</string></dict></plist>",
                    STANDARD.encode(&csr)
                );
                (Outcome::Ok(json!(ApnsSignReply { plist })), Vec::new())
            }
        }
    }

    /// The Durable Object's `webSocketClose`, when the server closes its end.
    fn closed(&self, id: u64) {
        let mut cloud = self.cloud();
        if let Some(index) = cloud.sockets.iter().position(|socket| socket.id == id) {
            cloud.close(index);
        }
    }

    /// APNs signings `key` has left today.
    pub(crate) fn apns_left(&self, key: &str) -> u32 {
        let day = self
            .clock
            .now()
            .to_offset_date_time()
            .unix_timestamp()
            .div_euclid(86_400);
        APNS_SIGNS_PER_DAY.saturating_sub(
            self.cloud()
                .apns
                .get(&(key.to_owned(), day))
                .copied()
                .unwrap_or(0),
        )
    }
}

/// The server's end of the socket: every frame it sends reaches the Durable
/// Object at once, and dropping it closes the socket.
struct ToCloud {
    fake: Weak<ServicesFake>,
    id: u64,
}

impl ToCloud {
    fn fake(&self) -> Result<Arc<ServicesFake>, mttx_egress::Error> {
        self.fake
            .upgrade()
            .ok_or_else(|| mttx_egress::Error::new("Cloud Services is gone"))
    }
}

impl Sink<String> for ToCloud {
    type Error = mttx_egress::Error;

    fn poll_ready(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn start_send(self: Pin<&mut Self>, item: String) -> Result<(), Self::Error> {
        self.fake()?.receive(self.id, &item)
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn poll_close(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        if let Ok(fake) = self.fake() {
            fake.closed(self.id);
        }
        Poll::Ready(Ok(()))
    }
}

impl Drop for ToCloud {
    fn drop(&mut self) {
        if let Some(fake) = self.fake.upgrade() {
            fake.closed(self.id);
        }
    }
}
