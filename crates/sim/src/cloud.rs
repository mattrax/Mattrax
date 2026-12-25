//! Cloud Services' side of the server connection, in process: the Durable
//! Object every replica's WebSocket reaches through the `Egress::connect`
//! seam, and the rows Cloud Services keeps for the server (`servers`,
//! `tenants`, `tenant_access`). Its rules mirror `apps/landing`: the
//! handshake, routing requests to the most recently active socket, answering
//! `ping` with `pong`, `hello` with the claim code and versioned hosted
//! limits, `tenants` replacing every row and cancelling purged tenants'
//! subscriptions, origin confirmation, the creation grant rule binding a grant
//! to one server key, and the enrollment limit. It sends the server only what
//! landing sends.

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
    Account, ApnsSign, ApnsSignReply, Challenge, CloudInbound, CloudRequest, Empty, Handshake,
    Hello, Narrowing, Outcome, PublishedTenant, RequestFrame, ResponseFrame, ServerRequest,
    SetLimit, Tenants, decode_cloud_inbound, encode,
};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::net::REPLICA_HEADER;
use crate::services::ServicesFake;
use crate::world::SERVICES_URL;

/// The devices a hosted tenant without a live subscription may have. Landing
/// allows 5; the simulation allows 1 so a short trial can reach the limit.
pub(crate) const FREE_DEVICES: u32 = 1;
/// APNs signings per server key per day, as landing allows.
pub(crate) const APNS_SIGNS_PER_DAY: u32 = 20;
/// How long a claim code lasts.
const CLAIM_CODE_TTL_SECONDS: i64 = 24 * 3600;
/// How long Cloud Services waits for the server to answer a request.
pub(crate) const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// Subscription statuses that lift the enrollment limit.
const LIVE_STATUSES: [&str; 3] = ["active", "trialing", "past_due"];
/// The permission billing needs.
pub(crate) const BILLING_PERMISSION: &str = "billing:manage";
/// The permission that lets an account create tenants on a self-hosted server.
pub(crate) const TENANTS_WRITE: &str = "tenants:write";
/// The impostor's server key ID: not any replica's key.
pub(crate) const IMPOSTOR_KEY: &str =
    "sha256:0000000000000000000000000000000000000000000000000000000000000000";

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
    pub origin: Option<String>,
    pub connected: bool,
    /// The account that claimed the server.
    pub owner: Option<String>,
    pub claim_code: Option<String>,
    pub claim_expires_at: i64,
    /// Whether the origin's health endpoint reported this key.
    pub confirmed: bool,
}

/// A `tenants` row.
#[derive(Clone, Debug)]
pub(crate) struct TenantRow {
    pub deleted: bool,
    pub subscription: Option<&'static str>,
    /// The limit's version, bumped on every subscription change.
    pub limit_version: u64,
}

impl TenantRow {
    /// Changes the subscription and bumps the limit's version.
    pub(crate) fn subscribe(&mut self, status: &'static str) {
        self.subscription = Some(status);
        self.limit_version += 1;
    }

    pub(crate) fn subscribed(&self) -> bool {
        self.subscription
            .is_some_and(|status| LIVE_STATUSES.contains(&status))
    }
}

/// A `tenant_access` row.
#[derive(Clone, Debug)]
struct AccessRow {
    key: String,
    tenant: String,
    kind: &'static str,
    value: String,
    permissions: Vec<String>,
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
    pub tenants: BTreeMap<(String, String), TenantRow>,
    access: Vec<AccessRow>,
    /// The last `tenants` snapshot each server key sent.
    pub published: BTreeMap<String, Vec<PublishedTenant>>,
    waiting: BTreeMap<String, Waiting>,
    /// APNs signings by server key and day.
    apns: BTreeMap<(String, i64), u32>,
    /// Every limit Cloud Services sent, by server key: in `hello` replies,
    /// `set_limit` follow-ups and pushes.
    pub limits_sent: Vec<(String, TenantId, Option<u32>, u64)>,
    /// Every limit Cloud Services sent, by server key, tenant and version.
    pub limit_history: BTreeMap<(String, String, u64), Option<u32>>,
    /// Subscriptions Cloud Services cancelled because purge removed the tenant.
    pub purge_cancelled: u64,
    /// While set, Cloud Services misbehaves: the limits it sends aren't
    /// landing's, so they aren't recorded as sent.
    pub misbehaving: bool,
    /// The key the world's replicas proved.
    pub server_key: Option<String>,
    /// Whether the world's server key is in `HOSTED_SERVER_KEYS`.
    pub hosted_world: bool,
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
        let key = socket.key_id.clone();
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
        if let Some(key) = key
            && !self.connected(&key)
            && let Some(server) = self.servers.get_mut(&key)
        {
            server.connected = false;
        }
        self.sockets.retain(Socket::open);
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
        if let CloudRequest::SetLimit(SetLimit {
            tenant_id,
            limit,
            version,
        }) = &request
            && !self.misbehaving
        {
            self.record_limit(key, tenant_id, *limit, *version);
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

    fn record_limit(&mut self, key: &str, tenant: &TenantId, limit: Option<u32>, version: u64) {
        self.limits_sent
            .push((key.to_owned(), tenant.clone(), limit, version));
        self.limit_history
            .insert((key.to_owned(), tenant.as_str().to_owned(), version), limit);
    }

    /// A tenant's limit and its version, as `set_limit` sends them.
    pub(crate) fn versioned_limit(&self, key: &str, tenant: &str) -> (Option<u32>, u64) {
        let version = self
            .tenants
            .get(&(key.to_owned(), tenant.to_owned()))
            .map_or(0, |row| row.limit_version);
        (self.tenant_limit(key, tenant), version)
    }

    pub(crate) fn tenant_limit(&self, key: &str, tenant: &str) -> Option<u32> {
        let subscribed = self
            .tenants
            .get(&(key.to_owned(), tenant.to_owned()))
            .is_some_and(TenantRow::subscribed);
        (self.hosted(key) && !subscribed).then_some(FREE_DEVICES)
    }

    /// Every limit of a hosted server's live tenants, as `hello` returns them.
    /// A subscribed tenant's limit is `null`, as landing sends it.
    fn hosted_limits(&self, key: &str) -> Vec<Value> {
        if !self.hosted(key) {
            return Vec::new();
        }
        self.tenants
            .iter()
            .filter(|((owner, _), row)| owner == key && !row.deleted)
            .map(|((_, tenant), row)| {
                json!({
                    "tenant_id": tenant,
                    "limit": self.tenant_limit(key, tenant),
                    "version": row.limit_version,
                })
            })
            .collect()
    }

    /// Replaces every row for `key` with a snapshot, as landing's
    /// `replaceTenants` does: tenants it leaves out were purged, so they are
    /// kept as deleted and their subscriptions are cancelled.
    fn replace_tenants(&mut self, key: &str, tenants: &[PublishedTenant]) {
        let listed: BTreeSet<&str> = tenants.iter().map(|tenant| tenant.id.as_str()).collect();
        for ((owner, tenant), row) in &mut self.tenants {
            if owner != key {
                continue;
            }
            row.deleted = true;
            if !listed.contains(tenant.as_str()) && row.subscribed() {
                row.subscribe("canceled");
                self.purge_cancelled += 1;
            }
        }
        self.access.retain(|row| row.key != key);
        for tenant in tenants {
            let entry = self
                .tenants
                .entry((key.to_owned(), tenant.id.as_str().to_owned()))
                .or_insert(TenantRow {
                    deleted: tenant.deleted,
                    subscription: None,
                    limit_version: 1,
                });
            entry.deleted = tenant.deleted;
            for published in &tenant.access {
                let (kind, value) = match &published.narrowing {
                    Narrowing::Subject(value) => ("subject", value.clone()),
                    Narrowing::Email(value) => ("email", value.clone()),
                    Narrowing::EmailDomain(value) => ("email_domain", value.clone()),
                };
                self.access.push(AccessRow {
                    key: key.to_owned(),
                    tenant: tenant.id.as_str().to_owned(),
                    kind,
                    value,
                    permissions: published.permissions.clone(),
                });
            }
        }
        self.published.insert(key.to_owned(), tenants.to_vec());
    }

    /// The tenants an account sees on mattrax.app, with its permissions on
    /// each, by landing's `accessFor`: `tenant_access` rows looked up by the
    /// account's subject, verified email and its domain.
    pub(crate) fn access_for(
        &self,
        account: &Account,
    ) -> BTreeMap<(String, String), BTreeSet<String>> {
        let email = account
            .email_verified
            .then(|| account.email.to_ascii_lowercase());
        let confirmed = |key: &str| self.servers.get(key).is_some_and(|server| server.confirmed);
        let domain = email
            .as_deref()
            .and_then(|email| email.rsplit_once('@'))
            .map(|(_, domain)| domain.to_owned());
        let mut found: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
        for row in &self.access {
            let hit = match row.kind {
                "subject" => row.value == account.id,
                "email" => email.as_deref() == Some(row.value.as_str()),
                _ => confirmed(&row.key) && domain.as_deref() == Some(row.value.as_str()),
            };
            if hit
                && self
                    .tenants
                    .contains_key(&(row.key.clone(), row.tenant.clone()))
                && self.servers.contains_key(&row.key)
            {
                found
                    .entry((row.key.clone(), row.tenant.clone()))
                    .or_default()
                    .extend(row.permissions.iter().cloned());
            }
        }
        found
    }

    /// The permissions `account` has on one tenant by `tenant_access`.
    pub(crate) fn permissions_on(
        &self,
        account: &Account,
        key: &str,
        tenant: &str,
    ) -> BTreeSet<String> {
        self.access_for(account)
            .remove(&(key.to_owned(), tenant.to_owned()))
            .unwrap_or_default()
    }

    /// The server keys whose `hello` reported `origin` on which the account
    /// may create tenants: any hosted one, and each one the account claimed
    /// or holds `tenants:write` on a live tenant of.
    pub(crate) fn creatable_keys(&self, account: &Account, origin: &str) -> Vec<String> {
        let access = self.access_for(account);
        self.servers
            .iter()
            .filter(|(_, server)| server.origin.as_deref() == Some(origin))
            .filter(|(key, server)| {
                self.hosted(key)
                    || server.owner.as_deref() == Some(account.id.as_str())
                    || access.iter().any(|((owner, tenant), permissions)| {
                        owner == *key
                            && permissions.contains(TENANTS_WRITE)
                            && self
                                .tenants
                                .get(&(owner.clone(), tenant.clone()))
                                .is_some_and(|row| !row.deleted)
                    })
            })
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// The key a grant for `origin` is bound to: one the account may create
    /// tenants on, preferring a confirmed origin, then a hosted key, then a
    /// connected one.
    pub(crate) fn grant_key(&self, account: &Account, origin: &str) -> Option<String> {
        self.creatable_keys(account, origin)
            .into_iter()
            .max_by_key(|key| {
                (
                    self.servers.get(key).is_some_and(|server| server.confirmed),
                    self.hosted(key),
                    self.connected(key),
                )
            })
    }

    /// Landing's origin check: `<origin>/api/v1/health` reported `key_id`, so
    /// the key that reported that origin and has that ID is confirmed.
    pub(crate) fn confirm(&mut self, origin: &str, key_id: &str) -> bool {
        let mut confirmed = false;
        for (key, server) in &mut self.servers {
            if server.origin.as_deref() == Some(origin) && key == key_id {
                server.confirmed = true;
                confirmed = true;
            }
        }
        confirmed
    }

    /// Claims the server whose unexpired code `code` is, for `user`.
    pub(crate) fn claim(&mut self, code: &str, user: &str, now: i64) -> bool {
        let Some(server) = self.servers.values_mut().find(|server| {
            server.owner.is_none()
                && server.claim_code.as_deref() == Some(code)
                && server.claim_expires_at > now
        }) else {
            return false;
        };
        server.owner = Some(user.to_owned());
        server.claim_code = None;
        true
    }

    /// The world's server's current claim code.
    pub(crate) fn claim_code(&self) -> Option<String> {
        self.servers
            .get(self.server_key.as_deref()?)?
            .claim_code
            .clone()
    }

    /// Another server key that reports `origin` and is claimed by `owner`.
    pub(crate) fn add_impostor(&mut self, origin: &str, owner: &str) {
        let server = self.servers.entry(IMPOSTOR_KEY.to_owned()).or_default();
        server.origin = Some(origin.to_owned());
        server.owner = Some(owner.to_owned());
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

    fn new_claim_code(&self) -> String {
        const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        let letters: String = self
            .random_bytes::<8>()
            .iter()
            .map(|byte| char::from(ALPHABET[usize::from(*byte) % ALPHABET.len()]))
            .collect();
        format!("{}-{}", &letters[..4], &letters[4..])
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
                    cloud.servers.entry(key).or_default().connected = true;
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
                let hosted = cloud.hosted(key);
                let server = cloud.servers.entry(key.to_owned()).or_default();
                server.origin = Some(origin);
                let claimed = server.owner.is_some();
                let current = server
                    .claim_code
                    .clone()
                    .filter(|_| server.claim_expires_at > now);
                let mut claim_url = None;
                if !hosted && !claimed {
                    let code = match current {
                        Some(code) => code,
                        None => {
                            let code = self.new_claim_code();
                            let server = cloud.servers.entry(key.to_owned()).or_default();
                            server.claim_code = Some(code.clone());
                            server.claim_expires_at = now + CLAIM_CODE_TTL_SECONDS;
                            code
                        }
                    };
                    claim_url = Some(format!("{SERVICES_URL}/services/claim?code={code}"));
                }
                let limits = cloud.hosted_limits(key);
                for limit in &limits {
                    if let Ok(tenant) = TenantId::parse(limit["tenant_id"].as_str().unwrap_or("")) {
                        let value = limit["limit"]
                            .as_u64()
                            .and_then(|value| u32::try_from(value).ok());
                        let version = limit["version"].as_u64().unwrap_or(0);
                        cloud.record_limit(key, &tenant, value, version);
                    }
                }
                let mut reply = json!({ "hosted": hosted, "claimed": claimed, "limits": limits });
                if let Some(url) = claim_url {
                    reply["claim_url"] = json!(url);
                }
                (Outcome::Ok(reply), Vec::new())
            }
            ServerRequest::Tenants(Tenants { tenants }) => {
                let live: BTreeSet<String> = cloud
                    .tenants
                    .iter()
                    .filter(|((owner, _), row)| owner == key && !row.deleted)
                    .map(|((_, tenant), _)| tenant.clone())
                    .collect();
                cloud.replace_tenants(key, &tenants);
                let mut follow_ups = Vec::new();
                if cloud.hosted(key) {
                    for tenant in &tenants {
                        if tenant.deleted || live.contains(tenant.id.as_str()) {
                            continue;
                        }
                        let (limit, version) = cloud.versioned_limit(key, tenant.id.as_str());
                        follow_ups.push(CloudRequest::SetLimit(SetLimit {
                            tenant_id: tenant.id.clone(),
                            limit,
                            version,
                        }));
                    }
                }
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
