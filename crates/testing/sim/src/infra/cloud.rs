//! Cloud Services' side of the server connection, in process: the Durable
//! Object every replica's WebSocket reaches through the `Egress::connect` seam, and
//! Stripe's subscriptions. Its rules mirror `apps/landing`: the signed upgrade, routing
//! requests to the most recently active socket, answering `ping` with `pong`, `hello`
//! with whether the key is hosted and its Mattrax SSO client secret, `usage` with
//! the tenant's device allowance, and `purged` by cancelling that tenant's subscription. It sends
//! the server only what landing sends.

#![expect(
    clippy::disallowed_types,
    reason = "the locks guard plain data and are never held across an await"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures_util::{Sink, StreamExt as _};
use mttx_egress::{ConnectFuture, WebSocket, WebSocketRequest};
use mttx_services_sdk::signing::CONNECT_SKEW_SECONDS;
use mttx_services_sdk::{
    Allowance, ApnsSign, ApnsSignReply, CloudInbound, CloudRequest, Connect, Empty, Hello,
    HelloReply, HostedAllowance, Outcome, Purged, RequestFrame, ResponseFrame, ServerRequest,
    Usage, decode_cloud_inbound, encode,
};
use serde_json::json;
use tokio::sync::oneshot;

use mttx_domain::Clock;

use crate::infra::idp::SimIdp;
use crate::infra::net::REPLICA_HEADER;
use crate::run::config::SERVICES_URL;
use crate::seams::util::lock;

/// The devices a hosted tenant without a live subscription may have, Cloud Services'
/// `FREE_DEVICES`. Landing defaults to 5; the simulation allows 1 so a short trial
/// reaches it.
pub(crate) const FREE_DEVICES: u32 = 1;
/// How long an allowance without a subscription stays valid, as landing answers.
pub(crate) const UNSUBSCRIBED_VALID_SECONDS: i64 = 60 * 60;
/// A subscription's billing period. Shorter than Stripe's month so a trial passes
/// the end of one.
pub(crate) const SUBSCRIPTION_PERIOD_SECONDS: i64 = 24 * 60 * 60;
/// APNs signings per server key per day, as landing allows.
pub(crate) const APNS_SIGNS_PER_DAY: u32 = 20;
/// How long Cloud Services waits for the server to answer a request.
pub(crate) const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// Subscription statuses that lift the free-device allowance.
const LIVE_STATUSES: [&str; 3] = ["active", "trialing", "past_due"];
/// The permission billing needs.
pub(crate) const BILLING_PERMISSION: &str = "billing:manage";

/// A fault injected into the connection between replicas and Cloud Services.
#[derive(Clone, Copy, Debug)]
pub(crate) enum CloudFault {
    DropReplica(usize),
    Partition(usize),
    Reconnect(usize),
    Rehost(bool),
    HealPartitions,
}

/// What Cloud Services holds for one tenant on one server.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TenantView {
    pub(crate) subscribed: bool,
    pub(crate) usage: Option<u32>,
    pub(crate) answered: bool,
    pub(crate) unlimited_until: Option<i64>,
}

/// One WebSocket the Durable Object accepted.
#[derive(Debug)]
struct Socket {
    id: u64,
    /// The replica that opened it, from the simulation's own header.
    replica: Option<usize>,
    /// The key the upgrade proved.
    key_id: String,
    /// When the socket opened or last pinged, by Cloud Services' activity count.
    active_at: u64,
    /// The origin the socket announced in `hello`.
    origin: Option<String>,
    /// Cloud Services' end of the socket. `None` once it closed.
    to_server: Option<futures_channel::mpsc::UnboundedSender<String>>,
}

impl Socket {
    fn open(&self) -> bool {
        self.to_server.is_some()
    }
}

/// A tenant's Stripe customer, keyed by its server key and tenant ID.
#[derive(Clone, Debug)]
pub(crate) struct TenantRow {
    pub subscription: Option<&'static str>,
    /// When the subscription's first billing period started.
    pub started: i64,
}

impl TenantRow {
    pub(crate) fn subscribed(&self) -> bool {
        self.subscription
            .is_some_and(|status| LIVE_STATUSES.contains(&status))
    }

    /// The end of the billing period `now` falls in.
    fn period_end(&self, now: i64) -> i64 {
        let elapsed = (now - self.started).max(0);
        self.started + (elapsed / SUBSCRIPTION_PERIOD_SECONDS + 1) * SUBSCRIPTION_PERIOD_SECONDS
    }
}

/// A request Cloud Services sent the server that is waiting for its answer.
struct Waiting {
    socket: u64,
    waiter: Option<oneshot::Sender<Outcome>>,
}

/// The Durable Object and the rows Cloud Services keeps.
pub(crate) struct Cloud {
    clock: Arc<dyn Clock>,
    mattrax: Arc<SimIdp>,
    sockets: Vec<Socket>,
    next_socket: u64,
    next_request: u64,
    /// Counts every frame, upgrade and close. The world settles the
    /// connection by waiting until it stops moving.
    activity: u64,
    /// Replicas whose upgrades Cloud Services refuses: a partition.
    blocked: BTreeSet<usize>,
    /// Stripe's customers, by server key and tenant ID.
    tenants: BTreeMap<(String, String), TenantRow>,
    /// How many requests Cloud Services sent each key.
    requests: BTreeMap<String, u64>,
    /// The tenants whose `purged` a server delivered, by server key.
    purges: BTreeSet<(String, String)>,
    waiting: BTreeMap<String, Waiting>,
    /// APNs signings by server key and day.
    apns: BTreeMap<(String, i64), u32>,
    /// The last `usage` each tenant reported, by server key and tenant ID.
    usage: BTreeMap<(String, String), u32>,
    /// Tenants Cloud Services answered `usage` for as hosted since the key was last
    /// listed or unlisted in `HOSTED_SERVER_KEYS`.
    answered: BTreeSet<(String, String)>,
    /// The latest `valid_until` of an unlimited allowance Cloud Services answered each
    /// tenant: until then a server may admit it any number of devices.
    unlimited_until: BTreeMap<(String, String), i64>,
    /// The key the world's replicas proved.
    server_key: Option<String>,
    /// Whether the world's server key is in `HOSTED_SERVER_KEYS`.
    hosted_world: bool,
    /// The nonces of accepted upgrades, until their timestamps go stale.
    nonces: BTreeMap<String, i64>,
}

impl Cloud {
    pub(crate) fn new(clock: Arc<dyn Clock>, mattrax: Arc<SimIdp>, hosted_world: bool) -> Self {
        Self {
            clock,
            mattrax,
            sockets: Vec::new(),
            next_socket: 0,
            next_request: 0,
            activity: 0,
            blocked: BTreeSet::new(),
            tenants: BTreeMap::new(),
            requests: BTreeMap::new(),
            purges: BTreeSet::new(),
            waiting: BTreeMap::new(),
            apns: BTreeMap::new(),
            usage: BTreeMap::new(),
            answered: BTreeSet::new(),
            unlimited_until: BTreeMap::new(),
            server_key: None,
            hosted_world,
            nonces: BTreeMap::new(),
        }
    }

    pub(crate) fn hosted(&self, key: &str) -> bool {
        self.hosted_world && self.server_key.as_deref() == Some(key)
    }

    fn authenticated<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a Socket> + 'a {
        self.sockets
            .iter()
            .filter(move |socket| socket.open() && socket.key_id == key)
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
            if !socket.open() || socket.key_id != key {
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
    fn rehost(&mut self, hosted: bool) -> bool {
        if self.hosted_world == hosted {
            return false;
        }
        self.hosted_world = hosted;
        self.answered.clear();
        while let Some(index) = self.sockets.iter().position(Socket::open) {
            self.close(index);
        }
        true
    }

    /// Closes the open sockets `replica` opened.
    fn drop_replica(&mut self, replica: usize) -> bool {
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
        *self.requests.entry(key.to_owned()).or_default() += 1;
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

    /// Landing's allowance for a tenant at `now`: a hosted tenant with a live subscription
    /// is unlimited until its billing period ends; one without may have its free devices,
    /// for an hour. A self-hosted server's tenants get none.
    pub(crate) fn allowance(&self, key: &str, tenant: &str, now: i64) -> Allowance {
        if !self.hosted(key) {
            return Allowance::Unlimited;
        }
        let live = self
            .tenants
            .get(&(key.to_owned(), tenant.to_owned()))
            .filter(|row| row.subscribed());
        Allowance::Hosted(HostedAllowance {
            allowed_devices: live.is_none().then_some(FREE_DEVICES),
            free_devices: FREE_DEVICES,
            valid_until: live.map_or(now + UNSUBSCRIBED_VALID_SECONDS, |row| row.period_end(now)),
        })
    }

    /// Changes a tenant's subscription in Stripe at `now`.
    pub(crate) fn subscribe(&mut self, key: &str, tenant: &str, status: &'static str, now: i64) {
        let row = self
            .tenants
            .entry((key.to_owned(), tenant.to_owned()))
            .or_insert(TenantRow {
                subscription: None,
                started: now,
            });
        if !row.subscribed() {
            row.started = now;
        }
        row.subscription = Some(status);
    }

    /// Cancels a tenant's subscription when its purge is delivered, as landing's
    /// `purged` does.
    fn end_subscription(&mut self, key: &str, tenant: &str, now: i64) {
        if self.subscribed(key, tenant) {
            self.subscribe(key, tenant, "canceled", now);
        }
    }

    /// The origin the socket requests go to announced, as landing's `Connections.origin`
    /// asks the Durable Object.
    pub(crate) fn origin(&self, key: &str) -> Option<String> {
        self.target(key)
            .and_then(|index| self.sockets[index].origin.clone())
    }

    /// What Cloud Services holds for the tenant on the server `key`.
    pub(crate) fn view(&self, key: &str, tenant: &str) -> TenantView {
        TenantView {
            subscribed: self.subscribed(key, tenant),
            usage: self.usage(key, tenant),
            answered: self.answered(key, tenant),
            unlimited_until: self.unlimited_until(key, tenant),
        }
    }

    fn subscribed(&self, key: &str, tenant: &str) -> bool {
        self.tenants
            .get(&(key.to_owned(), tenant.to_owned()))
            .is_some_and(TenantRow::subscribed)
    }
}

impl Cloud {
    /// Applies one fault to the connection, reporting whether it changed anything.
    pub(crate) fn fault(&mut self, fault: CloudFault) -> bool {
        match fault {
            CloudFault::DropReplica(replica) => self.drop_replica(replica),
            CloudFault::Partition(replica) => self.blocked.insert(replica),
            CloudFault::Reconnect(replica) => self.blocked.remove(&replica),
            CloudFault::Rehost(hosted) => self.rehost(hosted),
            CloudFault::HealPartitions => {
                let healed = !self.blocked.is_empty();
                self.blocked.clear();
                healed
            }
        }
    }

    pub(crate) fn rehost_target(&self) -> bool {
        !self.hosted_world
    }

    pub(crate) fn server_key(&self) -> Option<String> {
        self.server_key.clone()
    }

    pub(crate) fn requests_to(&self, key: &str) -> u64 {
        self.requests.get(key).copied().unwrap_or(0)
    }

    fn usage(&self, key: &str, tenant: &str) -> Option<u32> {
        self.usage
            .get(&(key.to_owned(), tenant.to_owned()))
            .copied()
    }

    pub(crate) fn forget_purge(&mut self, key: &str, tenant: &str) -> bool {
        self.purges.remove(&(key.to_owned(), tenant.to_owned()))
    }

    fn answered(&self, key: &str, tenant: &str) -> bool {
        self.answered.contains(&(key.to_owned(), tenant.to_owned()))
    }

    fn unlimited_until(&self, key: &str, tenant: &str) -> Option<i64> {
        self.unlimited_until
            .get(&(key.to_owned(), tenant.to_owned()))
            .copied()
    }

    pub(crate) fn first_live_purge(&self) -> Option<(String, String)> {
        self.purges
            .iter()
            .find(|(key, tenant)| self.subscribed(key, tenant))
            .cloned()
    }

    pub(crate) fn settle_mark(&self) -> u64 {
        self.activity
    }

    pub(crate) fn apns_left(&self, key: &str) -> u32 {
        let day = self
            .clock
            .now()
            .to_offset_date_time()
            .unix_timestamp()
            .div_euclid(86_400);
        APNS_SIGNS_PER_DAY
            .saturating_sub(self.apns.get(&(key.to_owned(), day)).copied().unwrap_or(0))
    }

    /// The Worker's upgrade route and the Durable Object's `fetch`: accepts the
    /// socket when its signature proves a key for Cloud Services, now, with a nonce
    /// not seen before.
    pub(crate) fn upgrade(
        shared: &Arc<Mutex<Cloud>>,
        request: &WebSocketRequest,
    ) -> ConnectFuture<'static> {
        let header = |name: &str| {
            request
                .headers
                .get(name)
                .and_then(|value| value.to_str().ok())
        };
        let replica = header(REPLICA_HEADER).and_then(|value| value.parse::<usize>().ok());
        let now = lock(shared).clock.now().unix_timestamp();
        let audience = url::Url::parse(SERVICES_URL)
            .map(|url| url.origin().ascii_serialization())
            .unwrap_or_default();
        let proved = Connect::from_headers(header)
            .filter(|_| request.url.path() == mttx_services_sdk::CONNECT_PATH)
            .and_then(|connect| {
                let key = connect.verify(&audience, now).ok()?;
                Some((key, connect))
            });
        let accepted = {
            let mut cloud = lock(shared);
            cloud.activity += 1;
            cloud
                .nonces
                .retain(|_, timestamp| now - *timestamp <= CONNECT_SKEW_SECONDS.cast_signed());
            match proved {
                Some((key_id, connect))
                    if !cloud.nonces.contains_key(&connect.nonce)
                        && !replica.is_some_and(|replica| cloud.blocked.contains(&replica)) =>
                {
                    cloud.nonces.insert(connect.nonce, connect.timestamp);
                    let (to_server, from_cloud) = futures_channel::mpsc::unbounded::<String>();
                    cloud.next_socket += 1;
                    let id = cloud.next_socket;
                    let active_at = cloud.activity;
                    if replica.is_some() && cloud.server_key.is_none() {
                        cloud.server_key = Some(key_id.clone());
                    }
                    cloud.sockets.push(Socket {
                        id,
                        replica,
                        key_id,
                        active_at,
                        origin: None,
                        to_server: Some(to_server),
                    });
                    Ok((id, from_cloud))
                }
                Some(_) if replica.is_some_and(|replica| cloud.blocked.contains(&replica)) => {
                    Err("Cloud Services can't be reached")
                }
                _ => Err("Cloud Services refused the upgrade"),
            }
        };
        let shared = Arc::downgrade(shared);
        Box::pin(async move {
            let (id, from_cloud) = accepted.map_err(mttx_egress::Error::new)?;
            Ok(WebSocket {
                sink: Box::pin(ToCloud { cloud: shared, id }),
                stream: Box::pin(from_cloud.map(Ok)),
            })
        })
    }

    /// The Durable Object's `webSocketMessage`.
    fn receive(&mut self, id: u64, text: &str) -> Result<(), mttx_egress::Error> {
        self.activity += 1;
        let Some(index) = self
            .sockets
            .iter()
            .position(|socket| socket.id == id && socket.open())
        else {
            return Err(mttx_egress::Error::new("the socket is closed"));
        };
        let Ok(frame) = decode_cloud_inbound(text) else {
            self.close(index);
            return Ok(());
        };
        let key = self.sockets[index].key_id.clone();
        match frame {
            CloudInbound::Ping => {
                self.sockets[index].active_at = self.activity;
                self.write(index, mttx_services_sdk::PONG.to_owned());
            }
            CloudInbound::Request(RequestFrame { id, request }) => {
                let outcome = self.handle(index, &key, request);
                self.write(index, encode(&ResponseFrame { id, outcome }));
            }
            CloudInbound::Response(ResponseFrame {
                id: request,
                outcome,
            }) => {
                let socket = self.sockets[index].id;
                if self
                    .waiting
                    .get(&request)
                    .is_some_and(|waiting| waiting.socket == socket)
                    && let Some(waiting) = self.waiting.remove(&request)
                    && let Some(waiter) = waiting.waiter
                {
                    let _ = waiter.send(outcome);
                }
            }
        }
        Ok(())
    }

    /// Landing's `handleServerRequest` for the socket at `index`.
    fn handle(&mut self, index: usize, key: &str, request: ServerRequest) -> Outcome {
        let now = self.clock.now().to_offset_date_time().unix_timestamp();
        match request {
            ServerRequest::Hello(Hello { origin, .. }) => {
                self.sockets[index].origin = Some(origin);
                Outcome::Ok(json!(HelloReply {
                    hosted: self.hosted(key),
                    client_secret: self.mattrax.client_secret(key),
                }))
            }
            ServerRequest::Usage(Usage {
                tenant_id,
                active_devices,
            }) => {
                let tenant = (key.to_owned(), tenant_id.as_str().to_owned());
                let allowance = self.allowance(key, &tenant.1, now);
                let Allowance::Hosted(hosted) = allowance else {
                    return Outcome::Ok(json!({}));
                };
                if hosted.allowed_devices.is_none() {
                    let until = self.unlimited_until.entry(tenant.clone()).or_default();
                    *until = (*until).max(hosted.valid_until);
                }
                self.usage.insert(tenant.clone(), active_devices);
                self.answered.insert(tenant);
                Outcome::Ok(json!(allowance))
            }
            ServerRequest::Purged(Purged { tenant_id }) => {
                let tenant = tenant_id.as_str().to_owned();
                self.end_subscription(key, &tenant, now);
                self.purges.insert((key.to_owned(), tenant));
                Outcome::Ok(json!(Empty {}))
            }
            ServerRequest::ApnsSign(ApnsSign { csr, .. }) => {
                let Ok(csr) = STANDARD.decode(csr) else {
                    return Outcome::error("invalid_request", "The apns_sign body is not valid.");
                };
                let used = self
                    .apns
                    .entry((key.to_owned(), now.div_euclid(86_400)))
                    .or_insert(0);
                if *used >= APNS_SIGNS_PER_DAY {
                    return Outcome::error("rate_limited", "Too many APNs signings today");
                }
                *used += 1;
                let plist = format!(
                    "<plist><dict><key>PushCertRequestCSR</key><string>{}</string></dict></plist>",
                    STANDARD.encode(&csr)
                );
                Outcome::Ok(json!(ApnsSignReply { plist }))
            }
        }
    }

    /// The Durable Object's `webSocketClose`, when the server closes its end.
    fn closed(&mut self, id: u64) {
        if let Some(index) = self.sockets.iter().position(|socket| socket.id == id) {
            self.close(index);
        }
    }
}

/// The server's end of the socket: every frame it sends reaches the Durable
/// Object at once, and dropping it closes the socket.
struct ToCloud {
    cloud: Weak<Mutex<Cloud>>,
    id: u64,
}

impl ToCloud {
    fn live(&self) -> Result<Arc<Mutex<Cloud>>, mttx_egress::Error> {
        self.cloud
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
        let cloud = self.live()?;
        let mut cloud = lock(&cloud);
        cloud.receive(self.id, &item)
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn poll_close(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        if let Ok(cloud) = self.live() {
            lock(&cloud).closed(self.id);
        }
        Poll::Ready(Ok(()))
    }
}

impl Drop for ToCloud {
    fn drop(&mut self) {
        if let Some(cloud) = self.cloud.upgrade() {
            lock(&cloud).closed(self.id);
        }
    }
}
