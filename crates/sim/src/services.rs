//! Cloud Services, in process: Mattrax SSO through its IdP, what `mttx` calls
//! with a Mattrax account (the device sign-in, the session and sign-out, ID
//! tokens and creation grants), and the server's connection (`cloud.rs`).
//! People act on it directly, as a browser on mattrax.app would: confirming a
//! device sign-in, opening the dashboard and a tenant's billing. Cloud Services
//! holds no access: every answer about an account comes from the server, asked
//! live over its connection.
#![expect(
    clippy::disallowed_types,
    reason = "the lock guards plain data and is never held across an await"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use base64::Engine as _;
use futures_util::{SinkExt as _, StreamExt as _};
use http::{HeaderValue, Method};
use mttx_domain::{Clock, TenantId};
use mttx_egress::{Egress, WebSocket, WebSocketRequest};
use mttx_services_sdk::{
    AccessReply, AccessRequest, CloudRequest, Hello, Outcome as CloudOutcome, RequestFrame,
    ResponseFrame, ServerInbound, ServerRequest, SigningKey, TenantAccess, decode_server_inbound,
    encode,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::base::config::{PUBLIC_URL, Provider, SERVICES_HOST, SERVICES_URL, ServicesMode};
use crate::base::failure::Auth;
use crate::base::failure::Failure;
use crate::base::people::{Actor, Role};
use crate::base::seams::Prng;
use crate::ctx::Ctx;
use crate::fakes::cloud::BILLING_PERMISSION;
use crate::fakes::services::{GrantRefused, ServicesFake, TENANTS_WRITE, account};
use crate::trace::Action;
use crate::world::World;

/// This module's part of a world.
pub(crate) struct ServicesWorld {
    pub(crate) fake: Arc<ServicesFake>,
    /// Another server key's socket, announcing the world's origin while it is open.
    pub(crate) squatter: Option<WebSocket>,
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
            squatter: None,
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
        self.fake.is_down() || self.fake.sso_down()
    }

    /// The key the world's replicas proved to Cloud Services.
    pub(crate) fn server_key(&self) -> Option<String> {
        self.fake.cloud().server_key()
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
    /// The actor opens mattrax.app's dashboard: every server it is routed to,
    /// with the answers the connected ones give live.
    Dashboard { actor: Actor },
    /// The actor opens the tenant's billing on mattrax.app. Cloud Services asks
    /// the server live first; Checkout or the portal follows when allowed.
    Billing { actor: Actor, tenant: usize },
    /// Stripe ends the tenant's subscription.
    Lapse { tenant: usize },
    /// A hosted server reports its tenants' usage from the replica.
    Usage { replica: usize },
    /// A server key that isn't the world's connects and announces the world's origin,
    /// or disconnects. The dashboard never asks it about the world's accounts.
    Squat { on: bool },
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
    "free-devices-used",
    "allowance-refreshed-live",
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
    let tenant = prng.below(world.env.tenant_count().max(1));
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
        64..=70 => ServicesAction::Usage { replica },
        71..=78 => ServicesAction::Squat {
            on: world.services.squatter.is_none(),
        },
        79..=94 => ServicesAction::SignApns {
            actor,
            replica,
            tenant,
        },
        _ => ServicesAction::Rehost {
            hosted: world.services.fake.cloud().rehost_target(),
        },
    }))
}

/// One server key a dashboard lists for an account.
#[derive(Clone, Debug)]
pub(crate) struct DashboardEntry {
    pub key: String,
    /// The keys the dashboard asked about the account while listing this one.
    pub asked: Vec<String>,
    /// The tenants the key answered `access` with.
    pub answer: Option<Vec<TenantAccess>>,
}

/// Whether a Cloud Services request failed only because the server or the
/// network didn't answer in time.
fn unanswered(code: &str) -> bool {
    matches!(code, "timeout" | "disconnected")
}

impl World {
    pub(crate) async fn act_services(&mut self, action: &ServicesAction) -> Result<(), Failure> {
        if self.config().services == ServicesMode::Off {
            return Ok(());
        }
        match action {
            ServicesAction::Outage { down } => {
                self.services.fake.set_down(*down);
                if *down {
                    self.env.cover("services-outage");
                }
                Ok(())
            }
            ServicesAction::Disconnect { replica, block } => {
                let replica = self.env.replica_slot(*replica);
                let mut cloud = self.services.fake.cloud();
                let dropped = cloud.drop_replica(replica);
                let blocked = *block && cloud.partition(replica);
                drop(cloud);
                if !dropped && !blocked {
                    return Ok(());
                }
                self.env.cover("replica-disconnected");
                Ok(())
            }
            ServicesAction::Reconnect { replica } => {
                let replica = self.env.replica_slot(*replica);
                if !self.services.fake.cloud().reconnect(replica) {
                    return Ok(());
                }
                self.env.cover("replica-unblocked");
                Ok(())
            }
            ServicesAction::Dashboard { actor } => self.dashboard_action(*actor).await,
            ServicesAction::Billing { actor, tenant } => self.billing(*actor, *tenant).await,
            ServicesAction::Lapse { tenant } => self.lapse(*tenant),
            ServicesAction::Usage { replica } => self.usage(*replica).await,
            ServicesAction::Squat { on } => self.squat(*on).await,
            ServicesAction::SignApns {
                actor,
                replica,
                tenant,
            } => self.sign_apns(*actor, *replica, *tenant).await,
            ServicesAction::Rehost { hosted } => {
                if !self.services.fake.cloud().rehost(*hosted) {
                    return Ok(());
                }
                self.env.cover("hosted-changed");
                Ok(())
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
        let outcome = match tokio::time::timeout(crate::fakes::cloud::REQUEST_TIMEOUT, answer).await
        {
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
    /// request: the tenants' rows and the live sessions.
    async fn access_fingerprint(&self) -> Result<String, Failure> {
        let fail = |error: mttx_depot::Error| Failure::new("setup", error.to_string());
        let depot = &self.env.depot();
        let tenants: Vec<_> = depot
            .tenant_list(true)
            .await
            .map_err(fail)?
            .into_iter()
            .map(|tenant| (tenant.id, tenant.active_deployment, tenant.deleted_at))
            .collect();
        let sessions: Vec<String> = depot
            .ephemeral_list("session", self.env.clock().now())
            .await
            .map_err(fail)?
            .into_iter()
            .map(|(key, _)| key)
            .collect();
        Ok(format!("{tenants:?} {sessions:?}"))
    }

    /// What the server must answer for `actor` at this moment: each live tenant whose
    /// active configuration gives the actor a role, with the role. Only the
    /// Mattrax provider gives an account a role.
    pub(crate) fn expected_access(&self, actor: Actor) -> BTreeMap<String, Role> {
        if self.config().provider != Provider::Mattrax {
            return BTreeMap::new();
        }
        self.env
            .tenants()
            .filter(|tenant| tenant.live())
            .filter_map(|tenant| {
                tenant
                    .active_access()
                    .and_then(|access| access.get(&actor))
                    .map(|role| (tenant.id.to_string(), *role))
            })
            .collect()
    }

    /// Whether the rule the server applies lets `actor` create tenants with a
    /// Cloud Services grant on `replica`: a `services` or `mattrax:` entry that
    /// names the account. Services off on the replica accepts no such grant at all.
    pub(crate) fn services_allows(&self, actor: Actor, replica: usize) -> bool {
        if !self.services_on(replica) {
            return false;
        }
        match self.config().services {
            ServicesMode::Off => false,
            ServicesMode::Cloud => true,
            ServicesMode::SelfHosted => actor == Actor::Alice,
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
                .creation_grant(actor.email().as_str(), &key, tenant),
            None => Err(GrantRefused::Unknown),
        };
        match requested {
            Err(GrantRefused::Down) => {
                self.env.cover("services-outage");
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

    /// The dashboard mattrax.app shows `actor`: every server key Cloud Services issued
    /// the account an ID token for, asked `access` live over its connection. An answer
    /// with no tenants forgets the route; a key that isn't connected is offline.
    pub(crate) async fn dashboard(&mut self, actor: Actor) -> Result<Vec<DashboardEntry>, Failure> {
        let subject = actor.email();
        let keys = self.services.fake.sso_routes(subject.as_str());
        let mut entries = Vec::new();
        for key in keys {
            let before = self.services.fake.cloud().requests_to(&key);
            let request = CloudRequest::Access(AccessRequest {
                account: account(subject.as_str()),
            });
            let answer = match self.cloud_request_for(&key, request).await? {
                Some((_, CloudOutcome::Ok(body))) => {
                    let reply: AccessReply =
                        serde_json::from_value(body.clone()).map_err(|error| {
                            Failure::new(
                                "access",
                                format!("the server answered access with {body}: {error}"),
                            )
                        })?;
                    if reply.tenants.is_empty() {
                        self.services.fake.sso_unroute(subject.as_str(), &key);
                    }
                    Some(reply.tenants)
                }
                None => None,
                Some((_, CloudOutcome::Error(error))) if unanswered(&error.code) => None,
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
            let after = self.services.fake.cloud().requests_to(&key);
            let asked = std::iter::once(key.clone())
                .filter(|_| after != before)
                .collect();
            entries.push(DashboardEntry { key, asked, answer });
        }
        Ok(entries)
    }

    /// The actor opens the dashboard on mattrax.app.
    async fn dashboard_action(&mut self, actor: Actor) -> Result<(), Failure> {
        let Some(key) = self.services.server_key() else {
            return Ok(());
        };
        if self.services.is_down() {
            self.env.cover("services-outage");
            return Ok(());
        }
        if !self.services.fake.account_active(actor.email().as_str()) {
            return Ok(());
        }
        let entries = self.dashboard(actor).await?;
        self.check_dashboard_routing(actor, &entries)?;
        for entry in entries {
            match entry.answer {
                None => {
                    self.env.cover("dashboard-offline");
                }
                Some(tenants) if entry.key == key => {
                    self.judge_access(actor, &tenants)?;
                    self.env.cover("dashboard-answered");
                }
                Some(_) => {}
            }
        }
        Ok(())
    }

    /// The actor opens the tenant's billing: landing's `startBilling`, then
    /// a completed checkout or the portal. Billing needs the server's live
    /// answer that the account holds `billing:manage` on the tenant.
    async fn billing(&mut self, actor: Actor, tenant: usize) -> Result<(), Failure> {
        let Some(index) = self.env.tenant_slot(tenant) else {
            return Ok(());
        };
        let Some(key) = self.services.server_key() else {
            return Ok(());
        };
        if self.services.is_down() {
            self.env.cover("services-outage");
            return Ok(());
        }
        if !self.services.fake.account_active(actor.email().as_str()) {
            return Ok(());
        }
        let id = self.env.tenant(index).id.clone();
        if !self.services.fake.cloud().hosted(&key) {
            self.env.cover("billing-not-hosted");
            return Ok(());
        }
        let subscribed = self.services.fake.cloud().subscribed(&key, id.as_str());
        let request = CloudRequest::Access(AccessRequest {
            account: account(actor.email().as_str()),
        });
        let allowed = match self.cloud_request(request).await? {
            None => {
                self.env.cover("billing-not-connected");
                return Ok(());
            }
            Some((replica, CloudOutcome::Ok(body))) => {
                let reply: AccessReply = serde_json::from_value(body.clone()).map_err(|error| {
                    Failure::new(
                        "access",
                        format!("replica {replica:?} answered access with {body}: {error}"),
                    )
                })?;
                let allowed = reply.tenants.iter().any(|tenant| {
                    tenant.tenant_id == id
                        && tenant
                            .permissions
                            .iter()
                            .any(|name| name == BILLING_PERMISSION)
                });
                let administers = self
                    .expected_access(actor)
                    .get(id.as_str())
                    .is_some_and(|role| *role == Role::Administrator);
                if allowed != administers {
                    return Err(Failure::new(
                        "billing-authorized",
                        format!(
                            "the server answered {actor:?}'s billing on tenant {id} with {allowed}, but its access gives {administers}"
                        ),
                    ));
                }
                self.env.cover("access-answered");
                allowed
            }
            Some((_, CloudOutcome::Error(error))) => {
                let explained = self.env.idp().is_down()
                    || self.services.fake.sso_down()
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
                self.env.cover("billing-unreachable");
                return Ok(());
            }
        };
        if !allowed {
            self.env.cover("billing-refused");
            return Ok(());
        }
        if subscribed {
            self.env.cover("billing-portal");
        } else {
            let now = self.env.clock().now().unix_timestamp();
            self.services
                .fake
                .cloud()
                .subscribe(&key, id.as_str(), "active", now);
            self.env.cover("subscribed");
        }
        Ok(())
    }

    /// A server key other than the world's connects as any server does and announces
    /// the origin the world's server uses, or the squatter disconnects.
    async fn squat(&mut self, on: bool) -> Result<(), Failure> {
        if !on {
            self.services.squatter.take();
            return Ok(());
        }
        if self.services.squatter.is_some() {
            return Ok(());
        }
        let rogue = SigningKey::generate(&**self.env.entropy());
        let (url, audience) = mttx_api_backend::jobs::services::connect_url(SERVICES_URL)
            .map_err(|error| Failure::new("setup", error))?;
        let connect = rogue
            .connect(
                &audience,
                self.env.clock().now().unix_timestamp(),
                &**self.env.entropy(),
            )
            .map_err(|error| Failure::new("setup", error.to_string()))?;
        let mut request = WebSocketRequest::new(url);
        for (name, value) in connect.headers() {
            request.headers.insert(
                name,
                HeaderValue::from_str(&value)
                    .map_err(|error| Failure::new("setup", error.to_string()))?,
            );
        }
        let cloud = self.services.fake.cloud_handle();
        let mut socket = crate::fakes::cloud::Cloud::upgrade(&cloud, &request)
            .await
            .map_err(|error| Failure::new("squat", error.to_string()))?;
        let hello = ServerRequest::Hello(Hello {
            origin: PUBLIC_URL.to_owned(),
            version: "squatter".to_owned(),
        });
        send_request(&mut socket, "1", hello).await?;
        self.services.squatter = Some(socket);
        self.env.cover("origin-squatted");
        Ok(())
    }

    /// Stripe ends a subscription.
    fn lapse(&mut self, tenant: usize) -> Result<(), Failure> {
        let Some(index) = self.env.tenant_slot(tenant) else {
            return Ok(());
        };
        let Some(key) = self.services.server_key() else {
            return Ok(());
        };
        let id = self.env.tenant(index).id.clone();
        let now = self.env.clock().now().unix_timestamp();
        {
            let mut cloud = self.services.fake.cloud();
            if !cloud.subscribed(&key, id.as_str()) {
                return Ok(());
            }
            cloud.subscribe(&key, id.as_str(), "canceled", now);
        }
        self.env.cover("subscription-lapsed");
        Ok(())
    }

    /// The hourly usage report of a hosted server, from `replica` without its lease: each
    /// live tenant reports its active devices as the world counts them, and stores the
    /// allowance Cloud Services answers.
    pub(crate) async fn usage(&mut self, replica: usize) -> Result<(), Failure> {
        let Some(key) = self.services.server_key() else {
            return Ok(());
        };
        let replica = self.env.replica_slot(replica);
        let state = Arc::clone(&self.env.replica(replica).state);
        if !state.cloud.services.status().connected {
            self.env.cover("usage-not-connected");
            return Ok(());
        }
        for tenant in (0..self.env.tenant_count()).filter(|tenant| self.env.tenant(*tenant).live())
        {
            let id = self.env.tenant(tenant).id.clone();
            let reported = mttx_api_backend::jobs::services::report_usage(
                &state,
                &self.env.replica(replica).authority.background(),
                &id,
            )
            .await;
            let counted = self.counted(tenant);
            let now = self.env.clock().now().unix_timestamp();
            let cloud = self.services.fake.cloud();
            let expected = cloud.allowance(&key, id.as_str(), now);
            let seen = cloud.usage(&key, id.as_str());
            drop(cloud);
            let allowance = reported.map_err(|error| {
                Failure::new(
                    "usage",
                    format!("replica {replica} couldn't report usage: {error:?}"),
                )
            })?;
            if allowance != expected
                || (self.services.fake.cloud().hosted(&key) && seen != Some(counted))
            {
                return Err(Failure::new(
                    "usage",
                    format!(
                        "tenant {id} has {counted} devices: Cloud Services saw {seen:?} and answered {allowance:?}, expected {expected:?}"
                    ),
                ));
            }
        }
        self.env.cover("usage-reported");
        Ok(())
    }

    /// The tenant's devices that count toward its device limit.
    pub(crate) fn counted(&self, tenant: usize) -> u32 {
        let count = self
            .env
            .tenant(tenant)
            .devices
            .iter()
            .filter(|device| device.counted())
            .count();
        u32::try_from(count).unwrap_or(u32::MAX)
    }

    /// An administrator starts an APNs signing request: the replica has
    /// Cloud Services sign it over its own connection.
    async fn sign_apns(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
    ) -> Result<(), Failure> {
        let Some(index) = self.env.tenant_slot(tenant) else {
            return Ok(());
        };
        if self.env.tenant(index).purged {
            return Ok(());
        }
        let Some(credential) = self.env.first_credential(actor).cloned() else {
            return Ok(());
        };
        let replica = self.env.replica_slot(replica);
        let id = self.env.tenant(index).id.clone();
        let allowed = self.env.role_of(actor, index) == Some(Role::Administrator);
        let state = Arc::clone(&self.env.replica(replica).state);
        let services_on = state.services_enabled();
        let connected = state.cloud.services.status().connected;
        let left = self
            .services
            .server_key()
            .map_or(0, |key| self.services.fake.cloud().apns_left(&key));
        let outage = self.env.outage();
        self.env
            .set_outage(outage || !services_on || !connected || left == 0);
        let reply = self
            .call(
                replica,
                Method::POST,
                &format!("/api/v1/tenants/{id}/apple/apns/requests"),
                Auth::Bearer(&credential),
                Some(json!({ "apple_id": "it@example.test" })),
            )
            .await;
        self.env.set_outage(outage);
        let reply = reply?;
        let code = reply.code();
        let refused = |expected: &str| -> Result<(), Failure> {
            if reply.status == 503 && code == Some(expected) {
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
            crate::base::failure::expect_denied(&reply, "effective-access")?;
            self.env.cover("denied-write");
        } else if !services_on {
            refused("services-signing-unavailable")?;
        } else if !connected {
            refused("services-unavailable")?;
            self.env.cover("apns-not-connected");
        } else if left == 0 {
            refused("services-unavailable")?;
            self.env.cover("apns-rate-limited");
        } else {
            crate::base::failure::expect(&reply, "apns-signing", |status| {
                (200..300).contains(&status)
            })?;
            if reply.body.get("plist").and_then(Value::as_str).is_none() {
                return Err(Failure::new(
                    "apns-signing",
                    format!("the signing request returned no plist: {}", reply.body),
                ));
            }
            self.env.cover("apns-signed");
        }
        Ok(())
    }

    /// Whether the tenant exists, deleted or not.
    pub(crate) async fn tenant_exists(&self, tenant: &TenantId) -> Result<bool, Failure> {
        Ok(self
            .env
            .depot()
            .tenant_record(tenant)
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?
            .map(|record| record.tenant)
            .is_some())
    }

    pub(crate) fn services_on(&self, replica: usize) -> bool {
        self.env
            .replica(self.env.replica_slot(replica))
            .state
            .services_enabled()
    }

    /// Healing: Cloud Services is reachable again from every replica.
    pub(crate) fn heal_services(&mut self) {
        self.services.fake.set_down(false);
        self.services.fake.cloud().heal_partitions();
    }
}

/// The next frame a Cloud Services socket sends, decoded as a frame for a server.
async fn read_frame(socket: &mut WebSocket) -> Result<ServerInbound, Failure> {
    let Some(Ok(text)) = socket.stream.next().await else {
        return Err(Failure::new(
            "squat",
            "the socket closed before its next frame",
        ));
    };
    decode_server_inbound(&text).map_err(|error| Failure::new("squat", error.to_string()))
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
        .map_err(|error| Failure::new("squat", error.to_string()))?;
    match read_frame(socket).await? {
        ServerInbound::Response(ResponseFrame {
            id: answered,
            outcome,
        }) if answered == id => Ok(outcome),
        other => Err(Failure::new(
            "squat",
            format!("expected the answer to {id}, got {other:?}"),
        )),
    }
}
