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

use crate::config::TENANT_NAME;
use crate::creators::{Creator, OPERATOR_SECRET, WRONG_SECRET};
use crate::grants::Extras;
use crate::saml::SamlWorld;
use crate::tenant::CreatedBy;
use mttx_services_sdk::Allowance;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use futures_util::{SinkExt as _, StreamExt as _};
use http::{HeaderValue, Method};
use mttx_domain::TenantId;
use mttx_egress::{Egress, WebSocket, WebSocketRequest};
use mttx_services_sdk::{
    AccessReply, AccessRequest, CloudRequest, Hello, Outcome as CloudOutcome, RequestFrame,
    ResponseFrame, ServerInbound, ServerRequest, SigningKey, TenantAccess, decode_server_inbound,
    encode,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cloud::BILLING_PERMISSION;
use crate::cloud::FREE_DEVICES;
use crate::config::{PUBLIC_URL, Provider, SERVICES_HOST, SERVICES_URL, ServicesMode};
use crate::ctx::Ctx;
use crate::env::Env;
use crate::failure::Auth;
use crate::failure::Failure;
use crate::failure::Reply;
use crate::fake_services::{GrantRefused, ServicesFake, TENANTS_WRITE, account};
use crate::people::{Actor, Role};
use crate::race::Prepared;
use crate::seams::Prng;
use crate::trace::Action;

/// This module's part of a world.
pub(crate) struct ServicesWorld {
    pub(crate) fake: Arc<ServicesFake>,
    /// Another server key's socket, announcing the world's origin while it is open.
    squatter: Option<WebSocket>,
    /// The last check of the Cloud Services allowance.
    allowance: Option<AllowanceCheck>,
}

impl ServicesWorld {
    pub(crate) fn fake_handle(&self) -> Arc<ServicesFake> {
        Arc::clone(&self.fake)
    }

    pub(crate) fn squatting(&self) -> bool {
        self.squatter.is_some()
    }

    pub(crate) async fn send(&self, env: &Env, request: &Prepared) -> Result<Reply, Failure> {
        env.send(&self.fake, request).await
    }

    pub(crate) fn new(ctx: &Ctx<'_>) -> Self {
        let fake = ServicesFake::new(ctx);
        if ctx.config.services != ServicesMode::Off {
            ctx.net
                .register(SERVICES_HOST, Arc::clone(&fake) as Arc<dyn Egress>);
        }
        Self {
            fake,
            squatter: None,
            allowance: None,
        }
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
pub(crate) fn generate(prng: &mut Prng, env: &Env, services: &ServicesWorld) -> Option<Action> {
    if env.config().services == ServicesMode::Off {
        return None;
    }
    let actor = prng.pick(&Actor::ALL);
    let replica = prng.below(env.replica_count());
    let tenant = prng.below(env.tenant_count().max(1));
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
            on: !services.squatting(),
        },
        79..=94 => ServicesAction::SignApns {
            actor,
            replica,
            tenant,
        },
        _ => ServicesAction::Rehost {
            hosted: services.fake_handle().cloud().rehost_target(),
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

impl ServicesWorld {
    pub(crate) async fn act_services(
        &mut self,
        env: &mut Env,
        action: &ServicesAction,
    ) -> Result<(), Failure> {
        if env.config().services == ServicesMode::Off {
            return Ok(());
        }
        match action {
            ServicesAction::Outage { down } => {
                self.fake.set_down(*down);
                if *down {
                    env.cover("services-outage");
                }
                Ok(())
            }
            ServicesAction::Disconnect { replica, block } => {
                let replica = env.replica_slot(*replica);
                let mut cloud = self.fake.cloud();
                let dropped = cloud.drop_replica(replica);
                let blocked = *block && cloud.partition(replica);
                drop(cloud);
                if !dropped && !blocked {
                    return Ok(());
                }
                env.cover("replica-disconnected");
                Ok(())
            }
            ServicesAction::Reconnect { replica } => {
                let replica = env.replica_slot(*replica);
                if !self.fake.cloud().reconnect(replica) {
                    return Ok(());
                }
                env.cover("replica-unblocked");
                Ok(())
            }
            ServicesAction::Dashboard { actor } => self.dashboard_action(env, *actor).await,
            ServicesAction::Billing { actor, tenant } => self.billing(env, *actor, *tenant).await,
            ServicesAction::Lapse { tenant } => self.lapse(env, *tenant),
            ServicesAction::Usage { replica } => self.usage(env, *replica).await,
            ServicesAction::Squat { on } => self.squat(env, *on).await,
            ServicesAction::SignApns {
                actor,
                replica,
                tenant,
            } => self.sign_apns(env, *actor, *replica, *tenant).await,
            ServicesAction::Rehost { hosted } => {
                if !self.fake.cloud().rehost(*hosted) {
                    return Ok(());
                }
                env.cover("hosted-changed");
                Ok(())
            }
        }
    }

    /// Asks the server for `request` over the connection of `key`, and waits up to
    /// 10 seconds. Returns the replica it went to and the answer, or `None` when no
    /// socket for the key was open. Nothing the server answers may change its access.
    pub(crate) async fn cloud_request_for(
        &mut self,
        env: &mut Env,
        key: &str,
        request: CloudRequest,
    ) -> Result<Option<(Option<usize>, CloudOutcome)>, Failure> {
        let before = self.access_fingerprint(env).await?;
        let (waiter, answer) = tokio::sync::oneshot::channel();
        let sent = self
            .fake
            .cloud()
            .request(key, request.clone(), Some(waiter));
        let Some(replica) = sent else {
            return Ok(None);
        };
        env.settle_connections(&self.fake).await;
        let outcome = match tokio::time::timeout(crate::cloud::REQUEST_TIMEOUT, answer).await {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(_)) => CloudOutcome::error("disconnected", "the socket closed"),
            Err(_) => {
                self.fake.cloud().forget_abandoned();
                CloudOutcome::error("timeout", "The server did not answer in time.")
            }
        };
        env.settle_connections(&self.fake).await;
        let after = self.access_fingerprint(env).await?;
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
        env: &mut Env,
        request: CloudRequest,
    ) -> Result<Option<(Option<usize>, CloudOutcome)>, Failure> {
        let Some(key) = self.fake.server_key() else {
            return Ok(None);
        };
        self.cloud_request_for(env, &key, request).await
    }

    /// What the server's access depends on, read twice around a Cloud Services
    /// request: the tenants' rows and the live sessions.
    async fn access_fingerprint(&self, env: &Env) -> Result<String, Failure> {
        let fail = |error: mttx_depot::Error| Failure::new("setup", error.to_string());
        let depot = &env.depot();
        let tenants: Vec<_> = depot
            .tenant_list(true)
            .await
            .map_err(fail)?
            .into_iter()
            .map(|tenant| (tenant.id, tenant.active_deployment, tenant.deleted_at))
            .collect();
        let sessions: Vec<String> = depot
            .ephemeral_list("session", env.clock().now())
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
    pub(crate) fn expected_access(&self, env: &Env, actor: Actor) -> BTreeMap<String, Role> {
        if env.config().provider != Provider::Mattrax {
            return BTreeMap::new();
        }
        env.tenants_where(|tenant| tenant.live())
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
    pub(crate) fn services_allows(&self, env: &Env, actor: Actor, replica: usize) -> bool {
        if !self.services_on(env, replica) {
            return false;
        }
        match env.config().services {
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
        env: &mut Env,
        actor: Actor,
        replica: usize,
        tenant: &str,
    ) -> Result<Option<(String, bool)>, Failure> {
        let requested = match self.fake.server_key() {
            Some(key) => self
                .fake
                .creation_grant(actor.email().as_str(), &key, tenant),
            None => Err(GrantRefused::Unknown),
        };
        match requested {
            Err(GrantRefused::Down) => {
                env.cover("services-outage");
                Ok(None)
            }
            Err(GrantRefused::Unknown) => Ok(None),
            Ok(grant) => Ok(Some((grant, self.services_allows(env, actor, replica)))),
        }
    }

    /// Checks an account's answer to `access`: exactly the live tenants where its
    /// active configuration gives it a role, and the permissions that role gives. Only
    /// administrators have billing and `tenants:write`.
    pub(crate) fn judge_access(
        &self,
        env: &Env,
        actor: Actor,
        tenants: &[TenantAccess],
    ) -> Result<(), Failure> {
        let expected = self.expected_access(env, actor);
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
    pub(crate) async fn dashboard(
        &mut self,
        env: &mut Env,
        actor: Actor,
    ) -> Result<Vec<DashboardEntry>, Failure> {
        let subject = actor.email();
        let keys = self.fake.sso_routes(subject.as_str());
        let mut entries = Vec::new();
        for key in keys {
            let before = self.fake.cloud().requests_to(&key);
            let request = CloudRequest::Access(AccessRequest {
                account: account(subject.as_str()),
            });
            let answer = match self.cloud_request_for(env, &key, request).await? {
                Some((_, CloudOutcome::Ok(body))) => {
                    let reply: AccessReply =
                        serde_json::from_value(body.clone()).map_err(|error| {
                            Failure::new(
                                "access",
                                format!("the server answered access with {body}: {error}"),
                            )
                        })?;
                    if reply.tenants.is_empty() {
                        self.fake.sso_unroute(subject.as_str(), &key);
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
            let after = self.fake.cloud().requests_to(&key);
            let asked = std::iter::once(key.clone())
                .filter(|_| after != before)
                .collect();
            entries.push(DashboardEntry { key, asked, answer });
        }
        Ok(entries)
    }

    /// The actor opens the dashboard on mattrax.app.
    async fn dashboard_action(&mut self, env: &mut Env, actor: Actor) -> Result<(), Failure> {
        let Some(key) = self.fake.server_key() else {
            return Ok(());
        };
        if self.fake.is_down() {
            env.cover("services-outage");
            return Ok(());
        }
        if !self.fake.account_active(actor.email().as_str()) {
            return Ok(());
        }
        let entries = self.dashboard(env, actor).await?;
        self.check_dashboard_routing(env, actor, &entries)?;
        for entry in entries {
            match entry.answer {
                None => {
                    env.cover("dashboard-offline");
                }
                Some(tenants) if entry.key == key => {
                    self.judge_access(env, actor, &tenants)?;
                    env.cover("dashboard-answered");
                }
                Some(_) => {}
            }
        }
        Ok(())
    }

    /// The actor opens the tenant's billing: landing's `startBilling`, then
    /// a completed checkout or the portal. Billing needs the server's live
    /// answer that the account holds `billing:manage` on the tenant.
    async fn billing(&mut self, env: &mut Env, actor: Actor, tenant: usize) -> Result<(), Failure> {
        let Some(index) = env.tenant_slot(tenant) else {
            return Ok(());
        };
        let Some(key) = self.fake.server_key() else {
            return Ok(());
        };
        if self.fake.is_down() {
            env.cover("services-outage");
            return Ok(());
        }
        if !self.fake.account_active(actor.email().as_str()) {
            return Ok(());
        }
        let id = env.tenant(index).id.clone();
        if !self.fake.cloud().hosted(&key) {
            env.cover("billing-not-hosted");
            return Ok(());
        }
        let subscribed = self.fake.cloud().subscribed(&key, id.as_str());
        let request = CloudRequest::Access(AccessRequest {
            account: account(actor.email().as_str()),
        });
        let allowed = match self.cloud_request(env, request).await? {
            None => {
                env.cover("billing-not-connected");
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
                    .expected_access(env, actor)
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
                env.cover("access-answered");
                allowed
            }
            Some((_, CloudOutcome::Error(error))) => {
                let explained =
                    env.idp().is_down() || self.fake.sso_down() || unanswered(&error.code);
                if !explained {
                    return Err(Failure::new(
                        "access",
                        format!(
                            "the server couldn't answer access for billing: {} {}",
                            error.code, error.message
                        ),
                    ));
                }
                env.cover("billing-unreachable");
                return Ok(());
            }
        };
        if !allowed {
            env.cover("billing-refused");
            return Ok(());
        }
        if subscribed {
            env.cover("billing-portal");
        } else {
            let now = env.clock().now().unix_timestamp();
            self.fake
                .cloud()
                .subscribe(&key, id.as_str(), "active", now);
            env.cover("subscribed");
        }
        Ok(())
    }

    /// A server key other than the world's connects as any server does and announces
    /// the origin the world's server uses, or the squatter disconnects.
    async fn squat(&mut self, env: &mut Env, on: bool) -> Result<(), Failure> {
        if !on {
            self.squatter.take();
            return Ok(());
        }
        if self.squatter.is_some() {
            return Ok(());
        }
        let rogue = SigningKey::generate(&**env.entropy());
        let (url, audience) = mttx_api_backend::jobs::services::connect_url(SERVICES_URL)
            .map_err(|error| Failure::new("setup", error))?;
        let connect = rogue
            .connect(
                &audience,
                env.clock().now().unix_timestamp(),
                &**env.entropy(),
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
        let cloud = self.fake.cloud_handle();
        let mut socket = crate::cloud::Cloud::upgrade(&cloud, &request)
            .await
            .map_err(|error| Failure::new("squat", error.to_string()))?;
        let hello = ServerRequest::Hello(Hello {
            origin: PUBLIC_URL.to_owned(),
            version: "squatter".to_owned(),
        });
        send_request(&mut socket, "1", hello).await?;
        self.squatter = Some(socket);
        env.cover("origin-squatted");
        Ok(())
    }

    /// Stripe ends a subscription.
    fn lapse(&mut self, env: &mut Env, tenant: usize) -> Result<(), Failure> {
        let Some(index) = env.tenant_slot(tenant) else {
            return Ok(());
        };
        let Some(key) = self.fake.server_key() else {
            return Ok(());
        };
        let id = env.tenant(index).id.clone();
        let now = env.clock().now().unix_timestamp();
        {
            let mut cloud = self.fake.cloud();
            if !cloud.subscribed(&key, id.as_str()) {
                return Ok(());
            }
            cloud.subscribe(&key, id.as_str(), "canceled", now);
        }
        env.cover("subscription-lapsed");
        Ok(())
    }

    /// The hourly usage report of a hosted server, from `replica` without its lease: each
    /// live tenant reports its active devices as the world counts them, and stores the
    /// allowance Cloud Services answers.
    pub(crate) async fn usage(&mut self, env: &mut Env, replica: usize) -> Result<(), Failure> {
        let Some(key) = self.fake.server_key() else {
            return Ok(());
        };
        let replica = env.replica_slot(replica);
        let state = Arc::clone(&env.replica(replica).state);
        if !state.cloud.services.status().connected {
            env.cover("usage-not-connected");
            return Ok(());
        }
        for tenant in (0..env.tenant_count()).filter(|tenant| env.tenant(*tenant).live()) {
            let id = env.tenant(tenant).id.clone();
            let reported = mttx_api_backend::jobs::services::report_usage(
                &state,
                &env.replica(replica).authority.background(),
                &id,
            )
            .await;
            let counted = self.counted(env, tenant);
            let now = env.clock().now().unix_timestamp();
            let cloud = self.fake.cloud();
            let expected = cloud.allowance(&key, id.as_str(), now);
            let seen = cloud.usage(&key, id.as_str());
            drop(cloud);
            let allowance = reported.map_err(|error| {
                Failure::new(
                    "usage",
                    format!("replica {replica} couldn't report usage: {error:?}"),
                )
            })?;
            if allowance != expected || (self.fake.cloud().hosted(&key) && seen != Some(counted)) {
                return Err(Failure::new(
                    "usage",
                    format!(
                        "tenant {id} has {counted} devices: Cloud Services saw {seen:?} and answered {allowance:?}, expected {expected:?}"
                    ),
                ));
            }
        }
        env.cover("usage-reported");
        Ok(())
    }

    /// The tenant's devices that count toward its device limit.
    pub(crate) fn counted(&self, env: &Env, tenant: usize) -> u32 {
        let count = env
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
        env: &mut Env,
        actor: Actor,
        replica: usize,
        tenant: usize,
    ) -> Result<(), Failure> {
        let Some(index) = env.tenant_slot(tenant) else {
            return Ok(());
        };
        if env.tenant(index).purged {
            return Ok(());
        }
        let Some(credential) = env.first_credential(actor).cloned() else {
            return Ok(());
        };
        let replica = env.replica_slot(replica);
        let id = env.tenant(index).id.clone();
        let allowed = env.role_of(actor, index) == Some(Role::Administrator);
        let state = Arc::clone(&env.replica(replica).state);
        let services_on = state.services_enabled();
        let connected = state.cloud.services.status().connected;
        let left = self
            .fake
            .server_key()
            .map_or(0, |key| self.fake.cloud().apns_left(&key));
        let reply = env
            .with_outage(!services_on || !connected || left == 0, async |env| {
                env.call(
                    &self.fake,
                    replica,
                    Method::POST,
                    &format!("/api/v1/tenants/{id}/apple/apns/requests"),
                    Auth::Bearer(&credential),
                    Some(json!({ "apple_id": "it@example.test" })),
                )
                .await
            })
            .await;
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
            crate::failure::expect_denied(&reply, "effective-access")?;
            env.cover("denied-write");
        } else if !services_on {
            refused("services-signing-unavailable")?;
        } else if !connected {
            refused("services-unavailable")?;
            env.cover("apns-not-connected");
        } else if left == 0 {
            refused("services-unavailable")?;
            env.cover("apns-rate-limited");
        } else {
            crate::failure::expect(&reply, "apns-signing", |status| {
                (200..300).contains(&status)
            })?;
            if reply.body.get("plist").and_then(Value::as_str).is_none() {
                return Err(Failure::new(
                    "apns-signing",
                    format!("the signing request returned no plist: {}", reply.body),
                ));
            }
            env.cover("apns-signed");
        }
        Ok(())
    }

    /// Whether the tenant exists, deleted or not.
    pub(crate) async fn tenant_exists(
        &self,
        env: &Env,
        tenant: &TenantId,
    ) -> Result<bool, Failure> {
        Ok(env
            .depot()
            .tenant_record(tenant)
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?
            .map(|record| record.tenant)
            .is_some())
    }

    pub(crate) fn services_on(&self, env: &Env, replica: usize) -> bool {
        env.replica(env.replica_slot(replica))
            .state
            .services_enabled()
    }

    /// Healing: Cloud Services is reachable again from every replica.
    pub(crate) fn heal_services(&mut self, _env: &mut Env) {
        self.fake.set_down(false);
        self.fake.cloud().heal_partitions();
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

impl ServicesWorld {
    /// The properties checked after every step.
    pub(crate) async fn check_services(&mut self, env: &mut Env) -> Result<(), Failure> {
        if env.config().services == ServicesMode::Off {
            return Ok(());
        }
        self.check_allowance(env).await?;
        self.check_purge_ends_billing(env)?;
        let connected = self.fake.cloud().connected_replicas();
        let replicas: BTreeSet<usize> = (0..env.replica_count())
            .filter(|replica| env.replica(*replica).state.services_enabled())
            .collect();
        if !replicas.is_empty() && connected.is_superset(&replicas) {
            env.cover("services-connected");
        } else if !connected.is_empty() {
            env.cover("services-partly-connected");
        }
        Ok(())
    }

    /// The dashboard asks only the key each entry lists, and only a key Cloud Services
    /// issued the account an ID token for: never a key that merely announced the
    /// origin of a server the account signed in to.
    pub(crate) fn check_dashboard_routing(
        &self,
        _env: &Env,
        actor: Actor,
        entries: &[DashboardEntry],
    ) -> Result<(), Failure> {
        let subject = actor.email();
        for entry in entries {
            if let Some(asked) = entry.asked.iter().find(|asked| {
                **asked != entry.key || !self.fake.sso_issued(subject.as_str(), asked)
            }) {
                return Err(Failure::new(
                    "dashboard-routing",
                    format!(
                        "the dashboard asked {asked} about {actor:?} while listing {}, but Cloud Services issued {actor:?} ID tokens only for {:?}",
                        entry.key,
                        self.fake.sso_routes(subject.as_str())
                    ),
                ));
            }
        }
        Ok(())
    }

    /// A hosted tenant Cloud Services has answered never gains devices past its free
    /// ones, except while an unlimited allowance Cloud Services answered it is still
    /// valid: an unsubscribed tenant is held to its free devices, a lapsed subscription
    /// stops counting once its period ends, and a server that can't reach Cloud
    /// Services after its allowance expired falls back to the free devices.
    async fn check_allowance(&mut self, env: &mut Env) -> Result<(), Failure> {
        let Some(key) = self.fake.server_key() else {
            return Ok(());
        };
        let fail = |error: String| Failure::new("setup", error);
        let now = env.clock().now().unix_timestamp();
        let previous = self.allowance.take();
        let mut checked = BTreeMap::new();
        let live: Vec<crate::tenant::TenantModel> =
            env.tenants_where(|tenant| tenant.live()).cloned().collect();
        for model in live {
            let id = model.id.clone();
            let counted = env
                .depot()
                .tenant_enrolled_device_count(&id)
                .await
                .map_err(|error| fail(error.to_string()))?;
            let cloud = self.fake.cloud();
            let tenant = (key.clone(), model.id.to_string());
            let hosted = cloud.hosted(&key);
            let answered = hosted && cloud.answered(&key, &tenant.1);
            let unlimited_until = cloud.unlimited_until(&key, &tenant.1);
            let offline = cloud.connected_replicas().is_empty();
            let subscribed = cloud.subscribed(&key, model.id.as_str());
            drop(cloud);
            checked.insert(model.id.to_string(), (counted, answered));
            if answered && !subscribed && counted >= FREE_DEVICES {
                env.cover("free-devices-used");
            }
            let Some((since, before)) = previous
                .as_ref()
                .and_then(|check| Some((check.at, *check.tenants.get(model.id.as_str())?)))
            else {
                continue;
            };
            let (before, was_answered) = before;
            let unlimited = unlimited_until.is_some_and(|until| since < until);
            if hosted && was_answered && counted > before && counted > FREE_DEVICES && !unlimited {
                return Err(Failure::new(
                    if offline {
                        "free-devices-offline"
                    } else {
                        "allowance"
                    },
                    format!(
                        "hosted tenant {} went from {before} to {counted} devices, past its {FREE_DEVICES} free devices, with no unlimited allowance valid at {since} (last valid until {unlimited_until:?})",
                        model.id
                    ),
                ));
            }
        }
        self.allowance = Some(AllowanceCheck {
            at: now,
            tenants: checked,
        });
        Ok(())
    }

    /// A purge Cloud Services received cancels its tenant's subscription.
    fn check_purge_ends_billing(&self, _env: &Env) -> Result<(), Failure> {
        let cloud = self.fake.cloud();
        if let Some((key, tenant)) = cloud.first_live_purge() {
            return Err(Failure::new(
                "purge-ends-billing",
                format!("purged tenant {tenant} on {key} still has a live subscription"),
            ));
        }
        Ok(())
    }

    /// Liveness: once every replica is connected again, the server answers
    /// each account's access as its active configurations give it, and every
    /// tenant's allowance, once reported, is Cloud Services'.
    pub(crate) async fn converged_services(&mut self, env: &mut Env) -> Result<(), Failure> {
        if env.config().services == ServicesMode::Off {
            return Ok(());
        }
        let fail = |detail: String| Failure::new("services-liveness", detail);
        if self.fake.server_key().is_none() {
            return Err(fail(
                "no replica ever authenticated to Cloud Services".to_owned(),
            ));
        }
        let connected = self.fake.cloud().connected_replicas();
        for (index, replica) in env.replicas().enumerate() {
            if !replica.state.services_enabled() {
                continue;
            }
            if !replica.state.cloud.services.status().connected || !connected.contains(&index) {
                return Err(fail(format!(
                    "replica {index} isn't connected to Cloud Services after healing (Cloud Services sees {connected:?})"
                )));
            }
        }
        let enabled = env
            .replicas()
            .any(|replica| replica.state.services_enabled());
        for actor in Actor::ALL.into_iter().filter(|_| enabled) {
            let request = CloudRequest::Access(AccessRequest {
                account: account(actor.email().as_str()),
            });
            match self.cloud_request(env, request).await? {
                Some((_, CloudOutcome::Ok(body))) => {
                    let reply: AccessReply = serde_json::from_value(body.clone())
                        .map_err(|error| fail(format!("access answered {body}: {error}")))?;
                    self.judge_access(env, actor, &reply.tenants)
                        .map_err(|failure| fail(failure.to_string()))?;
                }
                other => {
                    return Err(fail(format!(
                        "the connected server couldn't answer access for {actor:?}: {other:?}"
                    )));
                }
            }
        }
        self.usage(env, 0)
            .await
            .map_err(|failure| fail(failure.to_string()))?;
        env.cover("services-converged");
        Ok(())
    }

    /// Whether the tenant's Cloud Services allowance refuses a new device on `replica`.
    /// A stored allowance that is valid and admits one more device decides alone.
    /// Otherwise, and for a tenant without one once the replica heard it is hosted,
    /// Cloud Services is asked over the replica's connection. When it can't be, a valid
    /// allowance still decides, an expired one allows its free devices, and none at all
    /// allows no new device.
    pub(crate) async fn refused_by_allowance(
        &self,
        env: &mut Env,
        tenant: usize,
        replica: usize,
    ) -> Result<bool, Failure> {
        let id = env.tenant(tenant).id.clone();
        let stored = mttx_api_backend::jobs::services::allowance(&env.replica(0).state, &id)
            .await
            .map_err(|error| Failure::new("setup", error))?;
        let state = &env.replica(env.replica_slot(replica)).state;
        let status = state.cloud.services.status();
        let reachable = state.services_enabled() && status.connected;
        let now = env.clock().now().unix_timestamp();
        let counted = self.counted(env, tenant);
        let limit = match stored {
            Some(Allowance::Hosted(hosted)) if hosted.valid_at(now) && hosted.admits(counted) => {
                hosted.allowed_devices
            }
            Some(Allowance::Unlimited) | None if !status.hosted => None,
            _ => match self.fake.server_key().filter(|_| reachable) {
                Some(key) => {
                    env.cover("allowance-refreshed-live");
                    match self.fake.cloud().allowance(&key, id.as_str(), now) {
                        Allowance::Unlimited => None,
                        Allowance::Hosted(fresh) => fresh.allowed_devices,
                    }
                }
                None => match stored {
                    Some(Allowance::Hosted(hosted)) if hosted.valid_at(now) => {
                        hosted.allowed_devices
                    }
                    Some(Allowance::Hosted(hosted)) => {
                        env.cover("allowance-expired-offline");
                        Some(hosted.free_devices)
                    }
                    Some(Allowance::Unlimited) | None => Some(0),
                },
            },
        };
        Ok(limit.is_some_and(|limit| counted >= limit))
    }

    /// The `POST /tenants` body an actor sends with a grant from `creator`,
    /// and who the server must record as the creator when it trusts the
    /// grant. `None` when Cloud Services grants nothing: it's down, or its
    /// rule doesn't let the actor create tenants on this server.
    pub(crate) fn creation(
        &mut self,
        env: &mut Env,
        saml: &SamlWorld,
        actor: Actor,
        replica: usize,
        creator: Creator,
        id: &TenantId,
    ) -> Result<Option<(Value, Option<CreatedBy>)>, Failure> {
        let mut body = match creator {
            Creator::Secret => {
                json!({ "tenant_id": id, "name": TENANT_NAME, "setup_secret": OPERATOR_SECRET })
            }
            Creator::WrongSecret => {
                json!({ "tenant_id": id, "name": TENANT_NAME, "setup_secret": WRONG_SECRET })
            }
            Creator::Services => match self.services_grant(env, actor, replica, id.as_str())? {
                Some((grant, true)) => {
                    json!({ "tenant_id": id, "name": TENANT_NAME, "grant": grant })
                }
                Some((grant, false)) => {
                    let body = json!({ "tenant_id": id, "name": TENANT_NAME, "grant": grant });
                    return Ok(Some((body, None)));
                }
                None => return Ok(None),
            },
        };
        let trusted = self.trusted_creator(env, actor, replica, creator);
        if creator != Creator::Services || env.config().provider == Provider::Tenant {
            let access = BTreeMap::from([(actor, Role::Administrator)]);
            body["config"] = saml.config_with(env, id, &access, None, false, &Extras::default());
        }
        Ok(Some((body, trusted)))
    }

    /// Who the server records as the creator of a grant from `creator` sent to
    /// `replica` on `actor`'s behalf, or `None` when it mustn't trust it.
    pub(crate) fn trusted_creator(
        &self,
        env: &Env,
        actor: Actor,
        replica: usize,
        creator: Creator,
    ) -> Option<CreatedBy> {
        let services = env.config().services;
        match creator {
            Creator::Secret => {
                crate::creators::trusts_secret(services).then_some(CreatedBy::Secret)
            }
            Creator::Services => self
                .services_allows(env, actor, replica)
                .then_some(CreatedBy::Account(actor)),
            Creator::WrongSecret => None,
        }
    }

    /// The status and code the server refuses a creation with, when it must
    /// refuse the grant: `tenant-creation-off` on a replica with Cloud Services off
    /// under Mattrax Cloud, `creator-not-allowed` for a services grant its rule
    /// refuses, and `invalid-grant` otherwise.
    pub(crate) fn refusal_of(
        &self,
        env: &Env,
        creator: Creator,
        replica: usize,
    ) -> (u16, &'static str) {
        if env.config().services == ServicesMode::Cloud && !self.services_on(env, replica) {
            (403, "tenant-creation-off")
        } else if creator == Creator::Services && self.services_on(env, replica) {
            (403, "creator-not-allowed")
        } else {
            (401, "invalid-grant")
        }
    }
}

/// A check of the Cloud Services allowance.
pub(crate) struct AllowanceCheck {
    at: i64,
    /// Each live tenant's devices, and whether Cloud Services had answered it as hosted.
    tenants: BTreeMap<String, (u32, bool)>,
}
