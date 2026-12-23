//! Cloud Services, in process: a Rust implementation of the part 06 contract.
//!
//! [`ServicesFake`] answers the server's signed calls on the Cloud Services
//! host (`complete`, the heartbeat, APNs signing and unlinking) and, in Mattrax
//! SSO worlds, the SSO endpoints through the world's IdP with the
//! organisation claim. It also holds what mattrax.app holds: accounts,
//! organisations and their roles, subscriptions as Stripe and the Worker each
//! see them, link drafts and links. People act on it directly, as a browser on
//! mattrax.app would: approving a link, Checkout, the dashboard revoke and
//! membership changes. The properties compare it with the server's links.
#![expect(
    clippy::disallowed_types,
    reason = "the lock guards plain data and is never held across an await"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use mttx_depot::{TenantServiceLink, TenantServiceLinkStatus};
use mttx_domain::{Clock, Entropy, Sha256, TenantId};
use mttx_egress::{Egress, Policy, Request, Response, SendFuture};
use mttx_services_sdk::SigningKey;
use mttx_services_sdk::attestation::{AttestedFields, attestation_message};
use mttx_services_sdk::signing::{API_PREFIX, body_sha256, canonical_request, verify_ml_dsa_65};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::actions::{Action, Actor, Extras, Role};
use crate::idp::SimIdp;
use crate::trial::Prng;
use crate::world::{
    Auth, Ctx, Failure, Outcome, PUBLIC_URL, Reply, SERVICES_HOST, SERVICES_URL, ServerProvider,
    ServicesMode, TENANT_NAME, TenantModel, World, expect, expect_denied, platform_key,
};

/// The claim Mattrax SSO lists a person's organisation roles in.
const ORGANISATION_CLAIM: &str = "https://mattrax.app/orgs";
/// The callback the server serves for a link approval.
const CALLBACK_PATH: &str = "/services/link/callback";
/// How long a draft approval lasts, as in the Worker.
const APPROVAL_TTL_SECONDS: i64 = 30 * 60;
/// How far a signed request's timestamp may be from Cloud Services' clock.
const SIGNATURE_WINDOW_SECONDS: i64 = 5 * 60;
/// A self-hosted link that never sent a heartbeat this long after completion is revoked.
const SELF_HOSTED_HEARTBEAT_GRACE: i64 = 72 * 3600;
/// Hosted links seen within this window count toward billable devices.
const BILLABLE_HEARTBEAT_WINDOW: i64 = 35 * 24 * 3600;
/// Devices on each hosted tenant that are free.
const FREE_DEVICES_PER_SERVER: u64 = 5;
/// The account that is an admin of the shared organisations but no actor.
const CAROL: &str = "carol@example.test";
const SIGNATURE_PREFIX: &str = "Mattrax-Signature ml-dsa-65=";

/// An organisation on mattrax.app. Each actor owns a personal one; `Acme` and
/// `Evil` are shared. No organisation has more than one actor as owner or
/// admin, so the organisation grants in a genesis configuration never give an
/// actor more than the subject grant the oracle already models.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Org {
    Alice,
    Bob,
    Mallory,
    Acme,
    Evil,
}

impl Org {
    const ALL: [Org; 5] = [Org::Alice, Org::Bob, Org::Mallory, Org::Acme, Org::Evil];

    pub(crate) fn id(self) -> &'static str {
        match self {
            Org::Alice => "org_alice",
            Org::Bob => "org_bob",
            Org::Mallory => "org_mallory",
            Org::Acme => "org_acme",
            Org::Evil => "org_evil",
        }
    }

    fn from_id(id: &str) -> Option<Org> {
        Org::ALL.into_iter().find(|org| org.id() == id)
    }

    fn personal(actor: Actor) -> Org {
        match actor {
            Actor::Alice => Org::Alice,
            Actor::Bob => Org::Bob,
            Actor::Mallory => Org::Mallory,
        }
    }

    fn billing_url(self) -> String {
        format!("{SERVICES_URL}/services/o/{}/billing", self.id())
    }
}

/// A role in an organisation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum OrgRole {
    Owner,
    Admin,
    Member,
}

impl OrgRole {
    fn name(self) -> &'static str {
        match self {
            OrgRole::Owner => "owner",
            OrgRole::Admin => "admin",
            OrgRole::Member => "member",
        }
    }

    fn manages(self) -> bool {
        matches!(self, OrgRole::Owner | OrgRole::Admin)
    }
}

/// Someone who can be removed from a shared organisation and invited back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Member {
    Bob,
    Carol,
}

impl Member {
    fn user(self) -> String {
        match self {
            Member::Bob => Actor::Bob.email(),
            Member::Carol => CAROL.to_owned(),
        }
    }

    fn role(self) -> OrgRole {
        match self {
            Member::Bob => OrgRole::Member,
            Member::Carol => OrgRole::Admin,
        }
    }
}

/// A Stripe subscription status.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubscriptionStatus {
    Trialing,
    Active,
    PastDue,
    Canceled,
    Unpaid,
    Paused,
}

impl SubscriptionStatus {
    const ALL: [SubscriptionStatus; 6] = [
        SubscriptionStatus::Trialing,
        SubscriptionStatus::Active,
        SubscriptionStatus::PastDue,
        SubscriptionStatus::Canceled,
        SubscriptionStatus::Unpaid,
        SubscriptionStatus::Paused,
    ];

    /// `active`, `trialing` and `past_due` keep billing going (part 07).
    pub(crate) fn live(self) -> bool {
        matches!(
            self,
            SubscriptionStatus::Trialing | SubscriptionStatus::Active | SubscriptionStatus::PastDue
        )
    }
}

/// What happens at Stripe Checkout when an approval needs a subscription.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Checkout {
    #[default]
    Succeed,
    Abandon,
}

/// What else happens around a link approval.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Twist {
    #[default]
    None,
    /// Nobody approves: the server keeps nothing.
    Abandon,
    /// The browser reaches the callback after the approval expired.
    Expire,
    /// The browser loads the callback again, as a refresh or back button does.
    RetryCallback,
    /// Two loads of the callback race on two replicas.
    ConcurrentCallback,
    /// The callback carries a code Cloud Services never issued.
    WrongCode,
    /// Another person starts creating the same tenant ID and finishes first.
    Rival(Actor),
}

/// How a link approval goes on mattrax.app.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    /// Who approves: the requester, or someone who got hold of `approve_url`.
    pub approver: Actor,
    /// The organisation the approver picks.
    pub org: Org,
    #[serde(default)]
    pub checkout: Checkout,
    #[serde(default)]
    pub twist: Twist,
}

impl Approval {
    /// The requester approves in their personal organisation and pays.
    fn plain(actor: Actor) -> Self {
        Self {
            approver: actor,
            org: Org::personal(actor),
            checkout: Checkout::Succeed,
            twist: Twist::None,
        }
    }
}

/// This module's actions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ServicesAction {
    /// Create a tenant through the link approval. An index past the last
    /// tenant creates a new one.
    Create {
        actor: Actor,
        replica: usize,
        tenant: usize,
        approval: Approval,
    },
    /// Link an existing tenant (`POST /tenants/:tenant/services/link`).
    Link {
        actor: Actor,
        replica: usize,
        tenant: usize,
        approval: Approval,
    },
    /// Unlink a tenant (`DELETE /tenants/:tenant/services`).
    Unlink {
        actor: Actor,
        replica: usize,
        tenant: usize,
    },
    /// Revoke the tenant's newest link on the mattrax.app dashboard.
    DashboardRevoke { actor: Actor, tenant: usize },
    /// Stripe changes an organisation's subscription and queues a webhook.
    SetSubscription {
        org: Org,
        status: SubscriptionStatus,
    },
    /// Deliver an organisation's queued webhooks, in order or reversed, and
    /// the last one twice when `duplicate`.
    DeliverWebhooks {
        org: Org,
        reversed: bool,
        duplicate: bool,
    },
    /// Cloud Services' daily cron, now.
    DailyCron,
    /// Remove someone from a shared organisation.
    RemoveMember { org: Org, member: Member },
    /// Someone accepts an invitation back to a shared organisation.
    AddMember { org: Org, member: Member },
    /// Cloud Services' API goes down or comes back.
    Outage { down: bool },
    /// One replica heartbeats every active link now.
    Heartbeat { replica: usize },
    /// Sign an APNs request through the server.
    SignApns {
        actor: Actor,
        replica: usize,
        tenant: usize,
    },
}

/// Labels a bounded run must reach.
pub(crate) const REQUIRED: &[&str] = &[
    "link-created",
    "link-refused-cleaned-up",
    "whoever-approves-pays",
    "webhook-out-of-order",
    "services-outage",
    "apns-signed",
    "billing-required",
    "heartbeat",
    "callback-retried",
    "concurrent-callback",
    "approval-expired",
    "approval-abandoned",
    "wrong-link-code",
    "checkout-abandoned",
    "tenant-id-taken-at-callback",
    "unlinked",
    "dashboard-revoke",
    "revoke-reached-server",
    "cron-revoked-stale",
    "relinked",
];

/// A subscription: what Stripe holds and what the Worker's row says, which
/// follows webhook bodies and so can be stale.
#[derive(Clone, Debug)]
pub(crate) struct Subscription {
    pub(crate) truth: SubscriptionStatus,
    pub(crate) row: SubscriptionStatus,
    /// Webhooks Stripe sent that haven't arrived, oldest first.
    pending: Vec<SubscriptionStatus>,
}

#[derive(Clone, Debug)]
pub(crate) struct Organisation {
    pub(crate) members: BTreeMap<String, OrgRole>,
    pub(crate) subscription: Option<Subscription>,
    pub(crate) trial_used: bool,
    /// The licensed self-hosted item's quantity at Stripe.
    pub(crate) quantity: usize,
}

/// A row of `tenant_links`.
#[derive(Clone, Debug)]
pub(crate) struct Link {
    pub(crate) id: String,
    pub(crate) org: Org,
    pub(crate) origin: String,
    pub(crate) tenant_id: String,
    pub(crate) public_key: Vec<u8>,
    pub(crate) hosted: bool,
    pub(crate) active: bool,
    pub(crate) approved_by: String,
    pub(crate) approved_at: i64,
    /// Who the server said asked for the link.
    pub(crate) requested_by: String,
    pub(crate) last_heartbeat_at: Option<i64>,
    pub(crate) active_devices: u64,
}

/// A row of `link_approvals`.
#[derive(Clone, Debug)]
pub(crate) struct Draft {
    id: String,
    user: String,
    org: Org,
    origin: String,
    tenant_id: String,
    requested_by: String,
    key_sha256: String,
    hosted: bool,
    state: String,
    code_hash: Option<String>,
    link: Option<String>,
    expires_at: i64,
}

#[derive(Debug, Default)]
pub(crate) struct State {
    pub(crate) orgs: BTreeMap<Org, Organisation>,
    pub(crate) links: Vec<Link>,
    pub(crate) drafts: Vec<Draft>,
    pub(crate) down: bool,
    pub(crate) signed: u64,
}

/// The query of an `approve_url`.
#[derive(Clone, Debug, Default)]
struct LinkQuery {
    origin: String,
    tenant_id: String,
    key_sha256: String,
    requested_by: String,
    state: String,
}

/// Why mattrax.app didn't approve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    NotAllowed,
    Invalid,
    Unavailable,
    Expired,
}

/// What the approve button leads to.
enum Approved {
    Redirect(String),
    Checkout(String),
}

/// A request that passed the signature's format checks.
struct Signed {
    key_id: String,
    canonical: String,
    signature: Vec<u8>,
}

type Answer = (StatusCode, Value);

fn error(status: StatusCode, code: &str, message: &str) -> Answer {
    (status, json!({ "code": code, "message": message }))
}

fn forbidden(message: &str) -> Answer {
    error(StatusCode::FORBIDDEN, "forbidden", message)
}

fn signature_invalid() -> Answer {
    error(
        StatusCode::UNAUTHORIZED,
        "signature_invalid",
        "The request signature is missing or invalid.",
    )
}

fn invalid(message: &str) -> Answer {
    error(StatusCode::BAD_REQUEST, "invalid_request", message)
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::from_bytes(bytes).as_hex().to_owned()
}

fn code_hash(code: &str) -> String {
    let normalised: String = code
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|character| character.to_ascii_uppercase())
        .collect();
    sha256_hex(format!("code:{normalised}").as_bytes())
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

/// How a code appears in a callback URL's query.
fn url_code(code: &str) -> String {
    url::form_urlencoded::byte_serialize(code.as_bytes()).collect()
}

/// Cloud Services and mattrax.app, in process.
pub(crate) struct ServicesFake {
    clock: Arc<dyn Clock>,
    entropy: Arc<dyn Entropy>,
    idp: Arc<SimIdp>,
    /// Whether the server signs in through Mattrax SSO, served here.
    sso: bool,
    /// The platform origin, its raw public key and its key ID, in Mattrax Cloud worlds.
    platform: Option<(String, Vec<u8>, String)>,
    state: Mutex<State>,
}

impl ServicesFake {
    fn new(ctx: &Ctx<'_>) -> Self {
        let platform = (ctx.config.services == ServicesMode::Cloud).then(|| {
            let key = platform_key(ctx.seed);
            (
                PUBLIC_URL.to_owned(),
                key.public_key_raw(),
                key.fingerprint(),
            )
        });
        let organisation = |members: &[(String, OrgRole)]| Organisation {
            members: members.iter().cloned().collect(),
            subscription: None,
            trial_used: false,
            quantity: 0,
        };
        let mut orgs = BTreeMap::new();
        for actor in Actor::ALL {
            orgs.insert(
                Org::personal(actor),
                organisation(&[(actor.email(), OrgRole::Owner)]),
            );
        }
        orgs.insert(
            Org::Acme,
            organisation(&[
                (Actor::Alice.email(), OrgRole::Owner),
                (CAROL.to_owned(), OrgRole::Admin),
                (Actor::Bob.email(), OrgRole::Member),
            ]),
        );
        orgs.insert(
            Org::Evil,
            organisation(&[
                (Actor::Mallory.email(), OrgRole::Owner),
                (CAROL.to_owned(), OrgRole::Admin),
                (Actor::Bob.email(), OrgRole::Member),
            ]),
        );
        Self {
            clock: Arc::clone(ctx.clock),
            entropy: Arc::clone(ctx.entropy),
            idp: Arc::clone(ctx.idp),
            sso: ctx.config.provider == ServerProvider::MattraxSso,
            platform,
            state: Mutex::new(State {
                orgs,
                ..State::default()
            }),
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

    fn platform_for(&self, origin: &str) -> Option<&(String, Vec<u8>, String)> {
        self.platform
            .as_ref()
            .filter(|(platform, _, _)| platform == origin)
    }

    fn role(state: &State, org: Org, user: &str) -> Option<OrgRole> {
        state.orgs.get(&org)?.members.get(user).copied()
    }

    fn live(state: &State, org: Org) -> bool {
        state
            .orgs
            .get(&org)
            .and_then(|organisation| organisation.subscription.as_ref())
            .is_some_and(|subscription| subscription.row.live())
    }

    pub(crate) fn active_self_hosted(state: &State, org: Org) -> usize {
        state
            .links
            .iter()
            .filter(|link| link.org == org && link.active && !link.hosted)
            .count()
    }

    /// `syncSelfHostedItem`: the licensed item follows the active self-hosted
    /// links while the Worker's row says the subscription is live.
    fn sync_quantity(state: &mut State, org: Org) {
        if !Self::live(state, org) {
            return;
        }
        let quantity = Self::active_self_hosted(state, org);
        if let Some(organisation) = state.orgs.get_mut(&org) {
            organisation.quantity = quantity;
        }
    }

    /// `setLinkStatus`, the one writer of a link's status.
    fn set_link_status(&self, state: &mut State, index: usize, active: bool) {
        state.links[index].active = active;
        let org = state.links[index].org;
        Self::sync_quantity(state, org);
        self.refresh_claims(state);
    }

    fn billable_devices(&self, state: &State, org: Org) -> u64 {
        let since = self.now() - BILLABLE_HEARTBEAT_WINDOW;
        state
            .links
            .iter()
            .filter(|link| link.org == org && link.hosted && link.active)
            .filter(|link| link.last_heartbeat_at.is_some_and(|at| at >= since))
            .map(|link| link.active_devices.saturating_sub(FREE_DEVICES_PER_SERVER))
            .sum()
    }

    /// `link_billing`: the status a heartbeat returns, and where to fix it.
    fn link_billing(&self, state: &State, link: &Link) -> (&'static str, Option<String>) {
        let live = Self::live(state, link.org);
        if link.hosted {
            if self.billable_devices(state, link.org) == 0 {
                ("free", None)
            } else if live {
                ("active", None)
            } else {
                ("none", Some(link.org.billing_url()))
            }
        } else if live {
            ("active", None)
        } else {
            ("lapsed", Some(link.org.billing_url()))
        }
    }

    /// Mattrax SSO's organisation claim for `user`: each of their roles in an
    /// organisation that owns a link, active or revoked, to the world's server.
    fn claim_for(state: &State, user: &str) -> Vec<String> {
        let linked: BTreeSet<Org> = state
            .links
            .iter()
            .filter(|link| link.origin == PUBLIC_URL)
            .map(|link| link.org)
            .collect();
        linked
            .into_iter()
            .filter_map(|org| {
                let role = Self::role(state, org, user)?;
                Some(format!("{}/{}", org.id(), role.name()))
            })
            .collect()
    }

    fn refresh_claims(&self, state: &State) {
        if !self.sso {
            return;
        }
        let mut users: BTreeSet<String> = Actor::ALL.iter().map(|actor| actor.email()).collect();
        users.insert(CAROL.to_owned());
        for user in users {
            let claim = Self::claim_for(state, &user);
            self.idp
                .set_extra_claims(&user, json!({ ORGANISATION_CLAIM: claim }));
        }
    }

    /// Answers one request to Cloud Services' host.
    fn answer(&self, request: &Request) -> Result<Answer, mttx_egress::Error> {
        if request.url.path().starts_with(API_PREFIX) {
            return Ok(self.api(request));
        }
        if self.sso {
            return self.idp.answer(request);
        }
        Ok(error(StatusCode::NOT_FOUND, "not_found", "Not found."))
    }

    fn api(&self, request: &Request) -> Answer {
        let mut state = self.state();
        if state.down {
            return error(
                StatusCode::SERVICE_UNAVAILABLE,
                "services_unavailable",
                "Mattrax Cloud Services is having an issue, try again.",
            );
        }
        let path = request
            .url
            .path()
            .strip_prefix(API_PREFIX)
            .unwrap_or_default()
            .to_owned();
        let signed = match self.read_signed(request) {
            Ok(signed) => signed,
            Err(answer) => return answer,
        };
        let body: Value = if request.body.is_empty() {
            Value::Null
        } else {
            match serde_json::from_slice(&request.body) {
                Ok(body) => body,
                Err(_) => return invalid("The body is not JSON."),
            }
        };
        match (&request.method, path.as_str()) {
            (&Method::POST, "/tenant-links/complete") => self.complete(&mut state, &signed, &body),
            (&Method::POST, "/tenant-links/me/heartbeat") => {
                self.heartbeat(&mut state, &signed, &body)
            }
            (&Method::POST, "/tenant-links/me/apns/sign") => {
                self.sign_apns(&mut state, &signed, &body)
            }
            (&Method::DELETE, "/tenant-links/me") => self.unlink(&mut state, &signed),
            _ => error(StatusCode::NOT_FOUND, "not_found", "Not found."),
        }
    }

    /// The Worker's `readSignedRequest`: the headers, a timestamp within five
    /// minutes and the canonical string the signature covers.
    fn read_signed(&self, request: &Request) -> Result<Signed, Answer> {
        let (Some(key_id), Some(request_id), Some(timestamp), Some(authorization)) = (
            header(request, "x-mattrax-key-id"),
            header(request, "x-mattrax-request-id"),
            header(request, "x-mattrax-timestamp"),
            header(request, "authorization"),
        ) else {
            return Err(signature_invalid());
        };
        let id_like = |value: &str, colon: bool| {
            (1..=128).contains(&value.len())
                && value.chars().all(|character| {
                    character.is_ascii_alphanumeric()
                        || character == '_'
                        || character == '-'
                        || (colon && character == ':')
                })
        };
        if !id_like(key_id, true)
            || !id_like(request_id, false)
            || timestamp.is_empty()
            || timestamp.len() > 12
            || !timestamp
                .chars()
                .all(|character| character.is_ascii_digit())
        {
            return Err(signature_invalid());
        }
        let sent: i64 = timestamp.parse().map_err(|_| signature_invalid())?;
        if (self.now() - sent).abs() > SIGNATURE_WINDOW_SECONDS {
            return Err(signature_invalid());
        }
        let signature = authorization
            .strip_prefix(SIGNATURE_PREFIX)
            .and_then(|value| URL_SAFE_NO_PAD.decode(value.trim()).ok())
            .filter(|signature| signature.len() == mttx_services_sdk::signing::SIGNATURE_BYTES)
            .ok_or_else(signature_invalid)?;
        let target = match request.url.query() {
            Some(query) => format!("{}?{query}", request.url.path()),
            None => request.url.path().to_owned(),
        };
        let canonical = canonical_request(
            request.method.as_str(),
            &target,
            timestamp,
            request_id,
            &body_sha256(&request.body),
            key_id,
        );
        Ok(Signed {
            key_id: key_id.to_owned(),
            canonical,
            signature,
        })
    }

    fn verify(public_key: &[u8], signed: &Signed) -> bool {
        verify_ml_dsa_65(public_key, signed.canonical.as_bytes(), &signed.signature).is_ok()
    }

    /// The Worker's `authenticateLink`: signed by a `tl_` link's key. Revoked
    /// links are returned, so the caller decides.
    fn authenticate_link(state: &State, signed: &Signed) -> Result<usize, Answer> {
        if !signed.key_id.starts_with("tl_") {
            return Err(forbidden("This key cannot call tenant endpoints."));
        }
        let index = state
            .links
            .iter()
            .position(|link| link.id == signed.key_id)
            .ok_or_else(|| forbidden("This link does not exist."))?;
        if !Self::verify(&state.links[index].public_key, signed) {
            return Err(signature_invalid());
        }
        Ok(index)
    }

    fn completed(link: &Link) -> Answer {
        (
            StatusCode::OK,
            json!({
                "link_id": link.id,
                "organization_id": link.org.id(),
                "hosted": link.hosted,
                "approver": { "user_id": link.approved_by, "email": link.approved_by },
            }),
        )
    }

    fn attested(&self, draft: &Draft, body: &Value, fields: AttestedFields<'_>) -> bool {
        let Some((_, platform_key, key_id)) = self.platform_for(&draft.origin) else {
            return false;
        };
        let Some(attestation) = body.get("attestation") else {
            return false;
        };
        let message = attestation_message(fields);
        attestation.get("key_id").and_then(Value::as_str) == Some(key_id.as_str())
            && attestation
                .get("signature")
                .and_then(Value::as_str)
                .and_then(|signature| URL_SAFE_NO_PAD.decode(signature).ok())
                .is_some_and(|signature| {
                    verify_ml_dsa_65(platform_key, message.as_bytes(), &signature).is_ok()
                })
    }

    /// `POST tenant-links/complete`: signed by the new key, matching the
    /// approved draft, idempotent for the same code and key.
    fn complete(&self, state: &mut State, signed: &Signed, body: &Value) -> Answer {
        let field = |name: &str| body.get(name).and_then(Value::as_str).unwrap_or_default();
        let (code, public_key_b64, origin, tenant_id) = (
            field("code"),
            field("public_key"),
            field("origin"),
            field("tenant_id"),
        );
        let Some(public_key) = STANDARD
            .decode(public_key_b64)
            .ok()
            .filter(|key| key.len() == mttx_services_sdk::signing::PUBLIC_KEY_BYTES)
        else {
            return invalid("The public key is not a raw ML-DSA-65 key.");
        };
        if !signed.key_id.starts_with("sha256:") {
            return forbidden("This endpoint must be signed by the new key.");
        }
        let key_sha256 = sha256_hex(&public_key);
        if signed.key_id != format!("sha256:{key_sha256}") || !Self::verify(&public_key, signed) {
            return signature_invalid();
        }
        let hash = code_hash(code);
        let Some(draft) = state
            .drafts
            .iter()
            .find(|draft| draft.code_hash.as_deref() == Some(hash.as_str()))
            .cloned()
        else {
            return forbidden("That code is wrong, expired or already used.");
        };
        if key_sha256 != draft.key_sha256 || origin != draft.origin || tenant_id != draft.tenant_id
        {
            return forbidden("The link request does not match the approval.");
        }
        if let Some(link_id) = &draft.link {
            return match state.links.iter().find(|link| &link.id == link_id) {
                Some(link) if link.public_key == public_key => Self::completed(link),
                _ => error(
                    StatusCode::CONFLICT,
                    "approval_completed",
                    "This approval already created a different server link.",
                ),
            };
        }
        let now = self.now();
        if draft.expires_at <= now {
            return forbidden("That code is wrong, expired or already used.");
        }
        let fields = AttestedFields {
            code,
            origin,
            tenant_id,
            public_key: public_key_b64,
        };
        if draft.hosted && !self.attested(&draft, body, fields) {
            return error(
                StatusCode::UNAUTHORIZED,
                "attestation_invalid",
                "The platform attestation is missing or invalid.",
            );
        }
        if state.links.iter().any(|link| link.public_key == public_key) {
            return error(
                StatusCode::CONFLICT,
                "link_key_in_use",
                "This server key is already linked.",
            );
        }
        let link = Link {
            id: self.random_id("tl"),
            org: draft.org,
            origin: draft.origin.clone(),
            tenant_id: draft.tenant_id.clone(),
            public_key,
            hosted: draft.hosted,
            active: true,
            approved_by: draft.user.clone(),
            approved_at: now,
            requested_by: draft.requested_by.clone(),
            last_heartbeat_at: None,
            active_devices: 0,
        };
        if let Some(stored) = state.drafts.iter_mut().find(|stored| stored.id == draft.id) {
            stored.link = Some(link.id.clone());
        }
        state.links.push(link.clone());
        Self::sync_quantity(state, link.org);
        self.refresh_claims(state);
        Self::completed(&link)
    }

    fn heartbeat(&self, state: &mut State, signed: &Signed, body: &Value) -> Answer {
        let index = match Self::authenticate_link(state, signed) {
            Ok(index) => index,
            Err(answer) => return answer,
        };
        if !state.links[index].active {
            return error(
                StatusCode::FORBIDDEN,
                "link_revoked",
                "This server's link was revoked.",
            );
        }
        let Some(origin) = body
            .get("origin")
            .and_then(Value::as_str)
            .and_then(server_origin)
        else {
            return invalid("The reported origin is not a server origin.");
        };
        let link = &state.links[index];
        if link.hosted && origin != link.origin {
            return invalid("A Mattrax Cloud link can't change its origin.");
        }
        if !link.hosted && self.platform_for(&origin).is_some() {
            return invalid("A self-hosted link can't report a platform origin.");
        }
        let Some(devices) = body
            .get("active_devices")
            .and_then(Value::as_f64)
            .filter(|devices| devices.fract() == 0.0 && (0.0..=1e7).contains(devices))
        else {
            return invalid("active_devices is not a valid count.");
        };
        let now = self.now();
        let link = &mut state.links[index];
        link.origin = origin;
        link.active_devices = devices as u64;
        link.last_heartbeat_at = Some(now);
        let link = state.links[index].clone();
        let (status, url) = self.link_billing(state, &link);
        let mut answer = json!({ "billing_status": status });
        if let Some(url) = url {
            answer["billing_url"] = json!(url);
        }
        (StatusCode::OK, answer)
    }

    fn sign_apns(&self, state: &mut State, signed: &Signed, body: &Value) -> Answer {
        let index = match Self::authenticate_link(state, signed) {
            Ok(index) => index,
            Err(answer) => return answer,
        };
        let link = state.links[index].clone();
        if !link.active {
            return error(
                StatusCode::FORBIDDEN,
                "link_revoked",
                "This server's link was revoked.",
            );
        }
        if body
            .get("csr")
            .and_then(Value::as_str)
            .and_then(|csr| STANDARD.decode(csr).ok())
            .is_none()
        {
            return invalid("The CSR is not valid base64.");
        }
        if !link.hosted {
            let (status, url) = self.link_billing(state, &link);
            if status == "lapsed" {
                return (
                    StatusCode::PAYMENT_REQUIRED,
                    json!({
                        "code": "billing_required",
                        "message": "Billing for this organisation is not active.",
                        "billing_url": url,
                    }),
                );
            }
        }
        state.signed += 1;
        (
            StatusCode::OK,
            json!({ "plist": format!("<plist><dict><key>link</key><string>{}</string></dict></plist>", link.id) }),
        )
    }

    fn unlink(&self, state: &mut State, signed: &Signed) -> Answer {
        let index = match Self::authenticate_link(state, signed) {
            Ok(index) => index,
            Err(answer) => return answer,
        };
        self.set_link_status(state, index, false);
        (StatusCode::NO_CONTENT, Value::Null)
    }

    /// The approve button on `/services/link`: a draft, then either the
    /// callback redirect or Checkout.
    fn approve(&self, user: &str, org: Org, query: &LinkQuery) -> Result<Approved, Refusal> {
        let mut state = self.state();
        if state.down {
            return Err(Refusal::Unavailable);
        }
        if !Self::role(&state, org, user).is_some_and(OrgRole::manages) {
            return Err(Refusal::NotAllowed);
        }
        let origin = server_origin(&query.origin).ok_or(Refusal::Invalid)?;
        let key_hex = query.key_sha256.len() == 64
            && query
                .key_sha256
                .chars()
                .all(|character| character.is_ascii_digit() || ('a'..='f').contains(&character));
        if !key_hex || query.state.is_empty() || query.tenant_id.is_empty() {
            return Err(Refusal::Invalid);
        }
        let hosted = self.platform_for(&origin).is_some();
        let draft = Draft {
            id: self.random_id("la"),
            user: user.to_owned(),
            org,
            origin,
            tenant_id: query.tenant_id.clone(),
            requested_by: query.requested_by.clone(),
            key_sha256: query.key_sha256.clone(),
            hosted,
            state: query.state.clone(),
            code_hash: None,
            link: None,
            expires_at: self.now() + APPROVAL_TTL_SECONDS,
        };
        let id = draft.id.clone();
        state.drafts.push(draft);
        if !hosted && !Self::live(&state, org) {
            return Ok(Approved::Checkout(id));
        }
        drop(state);
        self.issue_code(user, &id).map(Approved::Redirect)
    }

    /// `issueCode`: the code's hash goes on the draft, and the browser goes to
    /// the server's callback with the code.
    fn issue_code(&self, user: &str, draft_id: &str) -> Result<String, Refusal> {
        let mut state = self.state();
        let now = self.now();
        let Some(index) = state
            .drafts
            .iter()
            .position(|draft| draft.id == draft_id && draft.user == user)
        else {
            return Err(Refusal::Invalid);
        };
        let draft = state.drafts[index].clone();
        if draft.link.is_some() || draft.code_hash.is_some() {
            return Err(Refusal::Invalid);
        }
        if draft.expires_at <= now {
            return Err(Refusal::Expired);
        }
        if !draft.hosted && !Self::live(&state, draft.org) {
            return Err(Refusal::NotAllowed);
        }
        let code = self.new_code();
        state.drafts[index].code_hash = Some(code_hash(&code));
        let mut url = url::Url::parse(&format!("{}{CALLBACK_PATH}", draft.origin))
            .map_err(|_| Refusal::Invalid)?;
        url.query_pairs_mut()
            .append_pair("code", &code)
            .append_pair("state", &draft.state);
        Ok(url.to_string())
    }

    /// Checkout succeeded: the plugin's success URL reads the subscription
    /// from Stripe, so the row is current, and Stripe also queues a webhook.
    fn checkout_success(&self, org: Org) {
        let mut state = self.state();
        let Some(organisation) = state.orgs.get_mut(&org) else {
            return;
        };
        let status = if organisation.trial_used {
            SubscriptionStatus::Active
        } else {
            SubscriptionStatus::Trialing
        };
        organisation.trial_used = true;
        organisation.subscription = Some(Subscription {
            truth: status,
            row: status,
            pending: vec![status],
        });
        Self::sync_quantity(&mut state, org);
    }

    /// The dashboard's revoke: owners and admins, self-hosted links only.
    fn dashboard_revoke(&self, user: &str, link_id: &str) -> Result<(), Refusal> {
        let mut state = self.state();
        if state.down {
            return Err(Refusal::Unavailable);
        }
        let index = state
            .links
            .iter()
            .position(|link| link.id == link_id)
            .ok_or(Refusal::Invalid)?;
        let org = state.links[index].org;
        if !Self::role(&state, org, user).is_some_and(OrgRole::manages) || state.links[index].hosted
        {
            return Err(Refusal::NotAllowed);
        }
        self.set_link_status(&mut state, index, false);
        Ok(())
    }

    /// The daily cron: subscriptions resynced from Stripe, quantities
    /// recomputed, stale self-hosted links revoked and expired drafts dropped.
    /// Returns how many links it revoked.
    fn daily_cron(&self) -> usize {
        let mut state = self.state();
        let now = self.now();
        for organisation in state.orgs.values_mut() {
            if let Some(subscription) = &mut organisation.subscription {
                subscription.row = subscription.truth;
            }
        }
        for org in Org::ALL {
            Self::sync_quantity(&mut state, org);
        }
        let stale: Vec<usize> = state
            .links
            .iter()
            .enumerate()
            .filter(|(_, link)| {
                !link.hosted
                    && link.active
                    && link.last_heartbeat_at.is_none()
                    && link.approved_at < now - SELF_HOSTED_HEARTBEAT_GRACE
            })
            .map(|(index, _)| index)
            .collect();
        for index in &stale {
            self.set_link_status(&mut state, *index, false);
        }
        state
            .drafts
            .retain(|draft| draft.expires_at >= now || draft.link.is_some());
        stale.len()
    }

    /// Changes the subscription at Stripe, which queues a webhook. Returns
    /// whether the organisation has a subscription to change.
    fn set_subscription(&self, org: Org, status: SubscriptionStatus) -> bool {
        let mut state = self.state();
        let Some(subscription) = state
            .orgs
            .get_mut(&org)
            .and_then(|organisation| organisation.subscription.as_mut())
        else {
            return false;
        };
        subscription.truth = status;
        subscription.pending.push(status);
        true
    }

    /// Delivers the queued webhooks. The plugin trusts each body, so the row
    /// takes the status of the last one delivered; each delivery syncs the
    /// licensed item. Returns whether they arrived out of order, or `None`
    /// when nothing was queued.
    fn deliver_webhooks(&self, org: Org, reversed: bool, duplicate: bool) -> Option<bool> {
        let mut state = self.state();
        let subscription = state
            .orgs
            .get_mut(&org)
            .and_then(|organisation| organisation.subscription.as_mut())?;
        let mut events = std::mem::take(&mut subscription.pending);
        if events.is_empty() {
            return None;
        }
        let out_of_order = reversed && events.windows(2).any(|pair| pair[0] != pair[1]);
        if reversed {
            events.reverse();
        }
        if duplicate && let Some(last) = events.last().copied() {
            events.push(last);
        }
        for status in events {
            if let Some(subscription) = state
                .orgs
                .get_mut(&org)
                .and_then(|organisation| organisation.subscription.as_mut())
            {
                subscription.row = status;
            }
            Self::sync_quantity(&mut state, org);
        }
        Some(out_of_order)
    }

    fn set_member(&self, org: Org, member: Member, present: bool) -> bool {
        let mut state = self.state();
        let Some(organisation) = state.orgs.get_mut(&org) else {
            return false;
        };
        let changed = if present {
            organisation
                .members
                .insert(member.user(), member.role())
                .is_none()
        } else {
            organisation.members.remove(&member.user()).is_some()
        };
        self.refresh_claims(&state);
        changed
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
            let body = if body.is_null() {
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
    /// Link IDs the server has held. Once it lets one go, Cloud Services must
    /// never hold it as active.
    pub(crate) held: BTreeSet<String>,
    /// Links whose server key was checked against Cloud Services' key.
    pub(crate) keys_checked: BTreeSet<String>,
}

impl ServicesWorld {
    pub(crate) fn new(ctx: &Ctx<'_>) -> Self {
        let fake = Arc::new(ServicesFake::new(ctx));
        if ctx.config.services != ServicesMode::Off
            || ctx.config.provider == ServerProvider::MattraxSso
        {
            ctx.net
                .register(SERVICES_HOST, Arc::clone(&fake) as Arc<dyn Egress>);
        }
        fake.refresh_claims(&fake.state());
        Self {
            fake,
            held: BTreeSet::new(),
            keys_checked: BTreeSet::new(),
        }
    }

    /// Whether Cloud Services' API is down, so a `503 services-unavailable`
    /// from the server has a cause.
    pub(crate) fn is_down(&self) -> bool {
        self.fake.is_down()
    }
}

/// Picks one of this module's actions, or `None` when none applies now.
pub(crate) fn generate(prng: &mut Prng, world: &World) -> Option<Action> {
    if world.config().services == ServicesMode::Off {
        return None;
    }
    let actor = prng.pick(&Actor::ALL);
    let replica = prng.below(world.replicas());
    let tenants = world.tenants.len();
    let (managed, subscribed, queued) = {
        let state = world.services.fake.state();
        let managed = |approver: Actor| -> Vec<Org> {
            Org::ALL
                .into_iter()
                .filter(|org| {
                    ServicesFake::role(&state, *org, &approver.email())
                        .is_some_and(OrgRole::manages)
                })
                .collect()
        };
        let managed: BTreeMap<Actor, Vec<Org>> = Actor::ALL
            .into_iter()
            .map(|actor| (actor, managed(actor)))
            .collect();
        let subscription = |org: &Org| {
            state
                .orgs
                .get(org)
                .and_then(|organisation| organisation.subscription.as_ref())
        };
        let subscribed: Vec<Org> = Org::ALL
            .into_iter()
            .filter(|org| subscription(org).is_some())
            .collect();
        let queued: Vec<Org> = Org::ALL
            .into_iter()
            .filter(|org| {
                subscription(org).is_some_and(|subscription| !subscription.pending.is_empty())
            })
            .collect();
        (managed, subscribed, queued)
    };
    let approval = |prng: &mut Prng, requester: Actor, create: bool| {
        let approver = if prng.chance(75) {
            requester
        } else {
            prng.pick(&Actor::ALL)
        };
        let orgs = managed.get(&approver).cloned().unwrap_or_default();
        let org = if orgs.is_empty() || prng.chance(10) {
            prng.pick(&Org::ALL)
        } else {
            prng.pick(&orgs)
        };
        let twist = match prng.below(100) {
            0..=49 => Twist::None,
            50..=56 => Twist::Abandon,
            57..=63 => Twist::Expire,
            64..=75 => Twist::RetryCallback,
            76..=85 => Twist::ConcurrentCallback,
            86..=92 => Twist::WrongCode,
            _ if create => Twist::Rival(prng.pick(&Actor::ALL)),
            _ => Twist::None,
        };
        let checkout = if prng.chance(85) {
            Checkout::Succeed
        } else {
            Checkout::Abandon
        };
        Approval {
            approver,
            org,
            checkout,
            twist,
        }
    };
    let creator_or = |prng: &mut Prng, tenant: usize| {
        if prng.chance(70) {
            world.tenants[tenant].creator
        } else {
            actor
        }
    };
    let action = match prng.below(100) {
        0..=24 => {
            let tenant = if tenants > 0 && prng.chance(20) {
                prng.below(tenants)
            } else {
                tenants
            };
            ServicesAction::Create {
                actor,
                replica,
                tenant,
                approval: approval(prng, actor, true),
            }
        }
        25..=34 if tenants > 0 => {
            let tenant = prng.below(tenants);
            let actor = creator_or(prng, tenant);
            ServicesAction::Link {
                actor,
                replica,
                tenant,
                approval: approval(prng, actor, false),
            }
        }
        35..=42 if tenants > 0 => {
            let tenant = prng.below(tenants);
            ServicesAction::Unlink {
                actor: creator_or(prng, tenant),
                replica,
                tenant,
            }
        }
        43..=48 if tenants > 0 => {
            let tenant = prng.below(tenants);
            ServicesAction::DashboardRevoke {
                actor: creator_or(prng, tenant),
                tenant,
            }
        }
        49..=56 if !subscribed.is_empty() => ServicesAction::SetSubscription {
            org: prng.pick(&subscribed),
            status: prng.pick(&SubscriptionStatus::ALL),
        },
        57..=63 if !queued.is_empty() => ServicesAction::DeliverWebhooks {
            org: prng.pick(&queued),
            reversed: prng.chance(50),
            duplicate: prng.chance(25),
        },
        64..=67 => ServicesAction::DailyCron,
        68..=72 => {
            let org = prng.pick(&[Org::Acme, Org::Evil]);
            let member = prng.pick(&[Member::Bob, Member::Carol]);
            if prng.chance(50) {
                ServicesAction::RemoveMember { org, member }
            } else {
                ServicesAction::AddMember { org, member }
            }
        }
        73..=77 => ServicesAction::Outage {
            down: !world.services.is_down() && prng.chance(60),
        },
        78..=91 => ServicesAction::Heartbeat { replica },
        92..=99 if tenants > 0 => {
            let tenant = prng.below(tenants);
            ServicesAction::SignApns {
                actor: world.tenants[tenant].creator,
                replica,
                tenant,
            }
        }
        _ => return None,
    };
    Some(Action::Services(action))
}

/// The next action toward a refused link that Cloud Services cleans up or,
/// with `webhooks`, toward an organisation's webhooks arriving out of order.
pub(crate) fn directed(prng: &mut Prng, world: &World, webhooks: bool) -> Option<Action> {
    if world.config().services == ServicesMode::Off {
        return None;
    }
    let replica = prng.below(world.replicas());
    let tenants = world.tenants.len();
    let create = |approval: Approval| ServicesAction::Create {
        actor: Actor::Alice,
        replica,
        tenant: tenants,
        approval,
    };
    let paid = Approval {
        approver: Actor::Alice,
        org: Org::Alice,
        checkout: Checkout::Succeed,
        twist: Twist::None,
    };
    if webhooks {
        let (ready, subscribed) = {
            let state = world.services.fake.state();
            let pending = |org: &Org| {
                state
                    .orgs
                    .get(org)
                    .and_then(|organisation| organisation.subscription.as_ref())
                    .map(|subscription| subscription.pending.len())
            };
            (
                Org::ALL
                    .into_iter()
                    .find(|org| pending(org).is_some_and(|count| count >= 2)),
                Org::ALL.into_iter().find(|org| pending(org).is_some()),
            )
        };
        return Some(Action::Services(match (ready, subscribed) {
            (Some(org), _) => ServicesAction::DeliverWebhooks {
                org,
                reversed: true,
                duplicate: false,
            },
            (None, Some(org)) => ServicesAction::SetSubscription {
                org,
                status: prng.pick(&SubscriptionStatus::ALL),
            },
            (None, None) => create(paid),
        }));
    }
    let approval = if world.config().provider == ServerProvider::MattraxSso {
        Approval {
            approver: Actor::Bob,
            org: Org::personal(Actor::Bob),
            ..paid
        }
    } else {
        Approval {
            twist: Twist::Rival(Actor::Bob),
            ..paid
        }
    };
    Some(Action::Services(create(approval)))
}

/// Why a link is being made, as the server's `state` says.
#[derive(Clone, Debug)]
enum Purpose {
    /// A new tenant with this ID.
    Create { id: String },
    /// The existing tenant at this index.
    Link,
}

/// How a callback ended, as the browser sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Callback {
    Linked,
    Refused(String),
    /// `400`: the approval expired or its `state` is invalid.
    Rejected,
}

fn read_callback(reply: &Reply) -> Result<Callback, Failure> {
    match reply.status {
        303 => {
            let location = reply.header("location").unwrap_or_default();
            let url = url::Url::parse(&format!("{PUBLIC_URL}{location}")).map_err(|_| {
                Failure::new("link-flow", format!("the callback went to {location}"))
            })?;
            let refused = url
                .query_pairs()
                .find_map(|(key, value)| (key == "link_error").then(|| value.into_owned()));
            Ok(match refused {
                Some(reason) => Callback::Refused(reason),
                None => Callback::Linked,
            })
        }
        400 => Ok(Callback::Rejected),
        status => Err(Failure::new(
            "link-flow",
            format!("the link callback returned {status} {}", reply.body),
        )),
    }
}

/// What the world expects of one callback.
struct Expectation {
    requester: Actor,
    approver: Actor,
    purpose: Purpose,
    key_sha256: String,
    tenant_id: String,
    expired: bool,
    wrong_code: bool,
    /// Someone else created the tenant ID first.
    taken: bool,
}

fn parse_link_query(url: &str) -> Option<LinkQuery> {
    let url = url::Url::parse(url).ok()?;
    if url.host_str() != Some(SERVICES_HOST) || url.path() != "/services/link" {
        return None;
    }
    let mut query = LinkQuery::default();
    for (key, value) in url.query_pairs() {
        let value = value.into_owned();
        match key.as_ref() {
            "origin" => query.origin = value,
            "tenant_id" => query.tenant_id = value,
            "key_sha256" => query.key_sha256 = value,
            "requested_by" => query.requested_by = value,
            "state" => query.state = value,
            _ => {}
        }
    }
    Some(query)
}

fn depot_error(error: impl std::fmt::Display) -> Failure {
    Failure::new("setup", error.to_string())
}

fn tenant_id(tenant: &str) -> Result<TenantId, Failure> {
    TenantId::parse(tenant).map_err(|error| Failure::new("setup", format!("{error:?}")))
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
            ServicesAction::Create {
                actor,
                replica,
                tenant,
                approval,
            } => {
                self.services_create(*actor, *replica, *tenant, *approval)
                    .await
            }
            ServicesAction::Link {
                actor,
                replica,
                tenant,
                approval,
            } => {
                self.services_link(*actor, *replica, *tenant, *approval)
                    .await
            }
            ServicesAction::Unlink {
                actor,
                replica,
                tenant,
            } => self.services_unlink(*actor, *replica, *tenant).await,
            ServicesAction::DashboardRevoke { actor, tenant } => {
                self.dashboard_revoke(*actor, *tenant)
            }
            ServicesAction::SetSubscription { org, status } => {
                if !self.services.fake.set_subscription(*org, *status) {
                    return Ok(Outcome::Skipped);
                }
                self.coverage.insert("subscription-changed");
                Ok(Outcome::Applied)
            }
            ServicesAction::DeliverWebhooks {
                org,
                reversed,
                duplicate,
            } => {
                let Some(out_of_order) = self
                    .services
                    .fake
                    .deliver_webhooks(*org, *reversed, *duplicate)
                else {
                    return Ok(Outcome::Skipped);
                };
                self.coverage.insert("webhook-delivered");
                if out_of_order {
                    self.coverage.insert("webhook-out-of-order");
                }
                if *duplicate {
                    self.coverage.insert("webhook-duplicate");
                }
                Ok(Outcome::Applied)
            }
            ServicesAction::DailyCron => {
                self.services_daily_cron();
                Ok(Outcome::Applied)
            }
            ServicesAction::RemoveMember { org, member } => {
                if !self.services.fake.set_member(*org, *member, false) {
                    return Ok(Outcome::Skipped);
                }
                self.coverage.insert("member-removed");
                Ok(Outcome::Applied)
            }
            ServicesAction::AddMember { org, member } => {
                if !self.services.fake.set_member(*org, *member, true) {
                    return Ok(Outcome::Skipped);
                }
                Ok(Outcome::Applied)
            }
            ServicesAction::Outage { down } => {
                self.services.fake.set_down(*down);
                if *down {
                    self.coverage.insert("services-outage");
                }
                Ok(Outcome::Applied)
            }
            ServicesAction::Heartbeat { replica } => self.services_heartbeat(*replica).await,
            ServicesAction::SignApns {
                actor,
                replica,
                tenant,
            } => self.services_sign_apns(*actor, *replica, *tenant).await,
        }
    }
}

/// Creates a tenant through a replica with Cloud Services on: the link
/// approval, the callback and the tenant it creates.
impl World {
    pub(crate) async fn services_create_tenant(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
    ) -> Result<Outcome, Failure> {
        self.services_create(actor, replica, tenant, Approval::plain(actor))
            .await
    }

    pub(crate) fn services_on(&self, replica: usize) -> bool {
        self.replicas[self.replica(replica)]
            .state
            .services_enabled()
    }

    async fn server_link(&self, tenant: &str) -> Result<Option<TenantServiceLink>, Failure> {
        self.shared
            .depot
            .tenant_service_link_get(&tenant_id(tenant)?)
            .await
            .map_err(depot_error)
    }

    async fn tenant_creator(&self, tenant: &str) -> Result<Option<String>, Failure> {
        Ok(self
            .shared
            .depot
            .tenant_created_by(&tenant_id(tenant)?)
            .await
            .map_err(depot_error)?
            .map(|actor| actor.subject))
    }

    /// Whether the tenant exists and isn't deleted.
    async fn tenant_live(&self, tenant: &str) -> Result<bool, Failure> {
        Ok(self
            .shared
            .depot
            .tenant_get(&tenant_id(tenant)?)
            .await
            .map_err(depot_error)?
            .is_some())
    }

    /// Whether the tenant exists, deleted or not.
    pub(crate) async fn tenant_exists(&self, tenant: &str) -> Result<bool, Failure> {
        Ok(self
            .shared
            .depot
            .tenant_get_any(&tenant_id(tenant)?)
            .await
            .map_err(depot_error)?
            .is_some())
    }

    async fn services_create(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        approval: Approval,
    ) -> Result<Outcome, Failure> {
        if !self.services_on(replica) {
            return Ok(Outcome::Skipped);
        }
        let existing = self.tenant(tenant);
        let id = match existing {
            Some(index) => self.tenants[index].id.clone(),
            None => self.replicas[0]
                .state
                .new_id::<TenantId>()
                .as_str()
                .to_owned(),
        };
        let existing = existing.filter(|index| !self.tenants[*index].purged);
        if existing.is_some() && !self.tenant_exists(&id).await? {
            return Ok(Outcome::Skipped);
        }
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(Outcome::Skipped);
        };
        let reply = self
            .call(
                replica,
                Method::POST,
                "/api/v1/tenants",
                Auth::Bearer(&credential),
                Some(json!({ "tenant_id": id, "name": TENANT_NAME })),
            )
            .await?;
        let status = reply
            .body
            .get("status")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let approve_url = reply
            .body
            .get("approve_url")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if let Some(index) = existing {
            if self.tenants[index].creator != actor {
                if reply.status != 409
                    || reply.body.get("code").and_then(Value::as_str) != Some("tenant-id-taken")
                {
                    return Err(Failure::new(
                        "tenant-id-taken",
                        format!(
                            "creating another person's tenant ID returned {} {}",
                            reply.status, reply.body
                        ),
                    ));
                }
                self.coverage.insert("tenant-id-taken");
                return Ok(Outcome::Applied);
            }
            expect(&reply, "tenant-create", |status| {
                (200..300).contains(&status)
            })?;
            let active = self
                .server_link(&id)
                .await?
                .is_some_and(|link| link.status == TenantServiceLinkStatus::Active);
            return match (status.as_deref(), approve_url) {
                (Some("created"), _) if active => {
                    self.coverage.insert("tenant-retry");
                    Ok(Outcome::Applied)
                }
                (Some("awaiting_approval"), Some(url)) if !active => {
                    self.run_approval(actor, replica, &url, Purpose::Link, &id, approval, false)
                        .await
                }
                _ => Err(Failure::new(
                    "link-flow",
                    format!(
                        "retrying the creation of a tenant whose link is {} returned {}",
                        if active { "active" } else { "not active" },
                        reply.body
                    ),
                )),
            };
        }
        expect(&reply, "tenant-create", |status| {
            (200..300).contains(&status)
        })?;
        let Some(url) = approve_url.filter(|_| status.as_deref() == Some("awaiting_approval"))
        else {
            return Err(Failure::new(
                "link-flow",
                format!(
                    "creating a tenant with Cloud Services on returned {}",
                    reply.body
                ),
            ));
        };
        let mut taken = false;
        if let Twist::Rival(rival) = approval.twist
            && rival != actor
            && let Some(rival_credential) = self.first_credential(rival).cloned()
        {
            let raced = self
                .call(
                    replica + 1,
                    Method::POST,
                    "/api/v1/tenants",
                    Auth::Bearer(&rival_credential),
                    Some(json!({ "tenant_id": id, "name": TENANT_NAME })),
                )
                .await?;
            expect(&raced, "tenant-create", |status| {
                (200..300).contains(&status)
            })?;
            if let Some(rival_url) = raced.body.get("approve_url").and_then(Value::as_str) {
                let rival_url = rival_url.to_owned();
                let purpose = Purpose::Create { id: id.clone() };
                self.run_approval(
                    rival,
                    replica + 1,
                    &rival_url,
                    purpose,
                    &id,
                    Approval::plain(rival),
                    false,
                )
                .await?;
            }
            taken = self.tenant_creator(&id).await? == Some(rival.email());
        }
        let purpose = Purpose::Create { id: id.clone() };
        self.run_approval(actor, replica, &url, purpose, &id, approval, taken)
            .await
    }

    async fn services_link(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        approval: Approval,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        if !self.services_on(replica) {
            return Ok(Outcome::Skipped);
        }
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(Outcome::Skipped);
        };
        let id = self.tenants[tenant].id.clone();
        if !self.tenant_exists(&id).await? {
            return Ok(Outcome::Skipped);
        }
        let allowed = self.tenant_live(&id).await?
            && self.role_of(actor, tenant) == Some(Role::Administrator);
        let active = self
            .server_link(&id)
            .await?
            .is_some_and(|link| link.status == TenantServiceLinkStatus::Active);
        let reply = self
            .call(
                replica,
                Method::POST,
                &format!("/api/v1/tenants/{id}/services/link"),
                Auth::Bearer(&credential),
                Some(json!({})),
            )
            .await?;
        if !allowed {
            expect_denied(&reply, "effective-access")?;
            return Ok(Outcome::Applied);
        }
        if active {
            if reply.status != 409
                || reply.body.get("code").and_then(Value::as_str) != Some("services-link-active")
            {
                return Err(Failure::new(
                    "link-flow",
                    format!(
                        "starting a link for an already linked tenant returned {} {}",
                        reply.status, reply.body
                    ),
                ));
            }
            self.coverage.insert("link-already-active");
            return Ok(Outcome::Applied);
        }
        expect(&reply, "link-flow", |status| status == 200)?;
        let url = reply
            .body
            .get("approve_url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        self.run_approval(actor, replica, &url, Purpose::Link, &id, approval, false)
            .await
    }

    /// The browser's side of a link: approval on mattrax.app, Checkout if
    /// needed, then the callback on a replica, judged against the model.
    #[expect(
        clippy::too_many_arguments,
        reason = "each argument is a separate choice of the flow being judged"
    )]
    async fn run_approval(
        &mut self,
        requester: Actor,
        replica: usize,
        url: &str,
        purpose: Purpose,
        tenant_id: &str,
        approval: Approval,
        taken: bool,
    ) -> Result<Outcome, Failure> {
        let Some(query) = parse_link_query(url) else {
            return Err(Failure::new(
                "link-flow",
                format!("the server's approve_url is {url}"),
            ));
        };
        if query.origin != PUBLIC_URL
            || query.tenant_id != tenant_id
            || query.requested_by != requester.email()
        {
            return Err(Failure::new(
                "link-flow",
                format!("the approve_url {url} doesn't name this server, tenant and requester"),
            ));
        }
        if approval.twist == Twist::Abandon {
            self.coverage.insert("approval-abandoned");
            return self.expect_not_created(&purpose, tenant_id, taken).await;
        }
        let fake = Arc::clone(&self.services.fake);
        let approver = approval.approver.email();
        let redirect = match fake.approve(&approver, approval.org, &query) {
            Ok(Approved::Redirect(redirect)) => redirect,
            Ok(Approved::Checkout(draft)) => {
                if approval.checkout == Checkout::Abandon {
                    self.coverage.insert("checkout-abandoned");
                    return self.expect_not_created(&purpose, tenant_id, taken).await;
                }
                fake.checkout_success(approval.org);
                self.coverage.insert("checkout-succeeded");
                fake.issue_code(&approver, &draft).map_err(|refusal| {
                    Failure::new(
                        "billing",
                        format!("finishing an approval after Checkout was refused: {refusal:?}"),
                    )
                })?
            }
            Err(Refusal::NotAllowed) => {
                self.coverage.insert("approval-not-org-admin");
                return self.expect_not_created(&purpose, tenant_id, taken).await;
            }
            Err(Refusal::Unavailable) => {
                self.coverage.insert("services-outage");
                return self.expect_not_created(&purpose, tenant_id, taken).await;
            }
            Err(refusal) => {
                return Err(Failure::new(
                    "link-flow",
                    format!("mattrax.app refused a well-formed approval: {refusal:?}"),
                ));
            }
        };
        let Some(path) = redirect.strip_prefix(PUBLIC_URL).map(str::to_owned) else {
            return Err(Failure::new(
                "link-flow",
                format!("the approval redirected to {redirect}"),
            ));
        };
        let code = url::Url::parse(&redirect)
            .ok()
            .and_then(|url| {
                url.query_pairs()
                    .find_map(|(key, value)| (key == "code").then(|| value.into_owned()))
            })
            .unwrap_or_default();
        self.secrets.push(code.clone());
        let path = if approval.twist == Twist::WrongCode {
            let wrong = fake.new_code();
            self.secrets.push(wrong.clone());
            path.replace(&url_code(&code), &url_code(&wrong))
        } else {
            path
        };
        if approval.twist == Twist::Expire {
            tokio::time::advance(Duration::from_secs(
                u64::try_from(APPROVAL_TTL_SECONDS).unwrap_or_default() + 60,
            ))
            .await;
        }
        let expectation = Expectation {
            requester,
            approver: approval.approver,
            purpose: purpose.clone(),
            key_sha256: query.key_sha256.clone(),
            tenant_id: tenant_id.to_owned(),
            expired: approval.twist == Twist::Expire,
            wrong_code: approval.twist == Twist::WrongCode,
            taken,
        };
        let other = replica + 1;
        let first = if approval.twist == Twist::ConcurrentCallback {
            let (one, two) = tokio::join!(
                self.browser(replica, Method::GET, &path, &[], None),
                self.browser(other, Method::GET, &path, &[], None),
            );
            let (one, two) = (read_callback(&one?)?, read_callback(&two?)?);
            if one != two {
                return Err(Failure::new(
                    "link-flow",
                    format!("two loads of one callback ended as {one:?} and {two:?}"),
                ));
            }
            self.coverage.insert("concurrent-callback");
            one
        } else {
            read_callback(&self.browser(replica, Method::GET, &path, &[], None).await?)?
        };
        let linked = self
            .judge_callback(&first, &expectation, approval.org)
            .await?;
        if approval.twist == Twist::RetryCallback {
            let again = read_callback(&self.browser(other, Method::GET, &path, &[], None).await?)?;
            if again != first {
                return Err(Failure::new(
                    "link-flow",
                    format!("a retried callback ended as {again:?}, the first as {first:?}"),
                ));
            }
            self.coverage.insert("callback-retried");
        }
        if linked && let Purpose::Create { id } = &purpose {
            let model = TenantModel::genesis(id.clone(), requester);
            match self.tenants.iter().position(|tenant| &tenant.id == id) {
                Some(index) => self.tenants[index] = model,
                None => self.tenants.push(model),
            }
            self.check_genesis(requester, replica, id, &expectation, approval.org)
                .await?;
        }
        Ok(Outcome::Applied)
    }

    /// Nothing was created for an approval that never reached the callback.
    async fn expect_not_created(
        &self,
        purpose: &Purpose,
        tenant_id: &str,
        taken: bool,
    ) -> Result<Outcome, Failure> {
        if matches!(purpose, Purpose::Create { .. })
            && !taken
            && self.tenant_exists(tenant_id).await?
        {
            return Err(Failure::new(
                "link-flow",
                format!("tenant {tenant_id} exists though its approval never completed"),
            ));
        }
        Ok(Outcome::Applied)
    }

    /// Judges one callback against the model and Cloud Services' state.
    /// Returns whether the link (and for a creation, the tenant) now exists.
    async fn judge_callback(
        &mut self,
        callback: &Callback,
        expectation: &Expectation,
        org: Org,
    ) -> Result<bool, Failure> {
        let (link, link_active) = {
            let state = self.services.fake.state();
            let link = state
                .drafts
                .iter()
                .find(|draft| draft.key_sha256 == expectation.key_sha256)
                .and_then(|draft| draft.link.clone());
            let active = link.as_ref().and_then(|id| {
                state
                    .links
                    .iter()
                    .find(|stored| &stored.id == id)
                    .map(|stored| stored.active)
            });
            (link, active)
        };
        let sso = self.config().provider == ServerProvider::MattraxSso;
        let mismatch = sso && expectation.approver != expectation.requester;
        let row = self.server_link(&expectation.tenant_id).await?;
        let held = row
            .as_ref()
            .filter(|row| Some(&row.link_id) == link.as_ref())
            .map(|row| row.status == TenantServiceLinkStatus::Active);
        match callback {
            Callback::Linked => {
                let Some(link_id) = &link else {
                    return Err(Failure::new(
                        "links-agree",
                        "the callback succeeded but Cloud Services completed no link",
                    ));
                };
                if mismatch {
                    return Err(Failure::new(
                        "only-requester-org",
                        format!(
                            "{:?} approved {:?}'s link on a Mattrax SSO server and it was accepted",
                            expectation.approver, expectation.requester
                        ),
                    ));
                }
                if expectation.expired || expectation.wrong_code || expectation.taken {
                    return Err(Failure::new(
                        "link-flow",
                        "a callback that should have been refused linked",
                    ));
                }
                if link_active != Some(true) || held != Some(true) {
                    return Err(Failure::new(
                        "links-agree",
                        format!(
                            "after a successful callback, Cloud Services holds {link_id} as active: {link_active:?}; the server: {held:?}"
                        ),
                    ));
                }
                if let Purpose::Create { id } = &expectation.purpose
                    && self.tenant_creator(id).await? != Some(expectation.requester.email())
                {
                    return Err(Failure::new(
                        "link-flow",
                        format!("tenant {id} isn't created by its requester"),
                    ));
                }
                if let Purpose::Link = expectation.purpose {
                    self.coverage.insert("relinked");
                }
                self.coverage.insert("link-created");
                if expectation.approver != expectation.requester {
                    self.coverage.insert("whoever-approves-pays");
                }
                if org != Org::personal(expectation.approver) {
                    self.coverage.insert("link-shared-org");
                }
                Ok(true)
            }
            Callback::Refused(reason) => {
                if held == Some(true) {
                    return Err(Failure::new(
                        "links-agree",
                        format!(
                            "the callback was refused ({reason}) but the server holds the link as active"
                        ),
                    ));
                }
                if link.is_some() {
                    let expected = (mismatch && reason == "approver_mismatch")
                        || (expectation.taken && reason == "tenant_id_taken");
                    if !expected {
                        return Err(Failure::new(
                            "link-flow",
                            format!("a completed link was refused: {reason}"),
                        ));
                    }
                    if link_active == Some(false) {
                        self.coverage.insert("link-refused-cleaned-up");
                    }
                } else {
                    let expected = reason == "services_unavailable"
                        || (expectation.wrong_code && reason == "forbidden")
                        || (expectation.taken && reason == "tenant_id_taken");
                    if !expected {
                        return Err(Failure::new(
                            "link-flow",
                            format!(
                                "the callback was refused ({reason}) without completing at Cloud Services"
                            ),
                        ));
                    }
                    if expectation.wrong_code {
                        self.coverage.insert("wrong-link-code");
                    }
                    if expectation.taken {
                        self.coverage.insert("tenant-id-taken-at-callback");
                    }
                }
                if let Purpose::Create { id } = &expectation.purpose
                    && !expectation.taken
                    && self.tenant_exists(id).await?
                {
                    return Err(Failure::new(
                        "link-flow",
                        format!("tenant {id} exists though its callback was refused ({reason})"),
                    ));
                }
                Ok(false)
            }
            Callback::Rejected => {
                if !expectation.expired {
                    return Err(Failure::new(
                        "link-flow",
                        "a callback with a valid state was rejected",
                    ));
                }
                if link.is_some() {
                    return Err(Failure::new(
                        "link-flow",
                        "an expired approval completed a link at Cloud Services",
                    ));
                }
                self.coverage.insert("approval-expired");
                Ok(false)
            }
        }
    }

    /// Genesis grants the requester, and on Mattrax SSO the organisation they
    /// approved with when they approved it themselves. Never another one.
    async fn check_genesis(
        &mut self,
        requester: Actor,
        replica: usize,
        tenant: &str,
        expectation: &Expectation,
        org: Org,
    ) -> Result<(), Failure> {
        let Some(credential) = self.first_credential(requester).cloned() else {
            return Ok(());
        };
        let reply = self
            .call(
                replica,
                Method::GET,
                &format!("/api/v1/tenants/{tenant}/deployments/1/config"),
                Auth::Bearer(&credential),
                None,
            )
            .await?;
        expect(&reply, "only-requester-org", |status| status == 200)?;
        let granted: BTreeSet<String> = reply
            .body
            .pointer("/tenant/access")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.get("claims"))
            .filter_map(|claims| claims.get(ORGANISATION_CLAIM))
            .flat_map(|value| match value {
                Value::Array(values) => values.clone(),
                other => vec![other.clone()],
            })
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect();
        let sso = self.config().provider == ServerProvider::MattraxSso;
        let expected: BTreeSet<String> = if sso && expectation.approver == requester {
            ["owner", "admin"]
                .iter()
                .map(|role| format!("{}/{role}", org.id()))
                .collect()
        } else {
            BTreeSet::new()
        };
        if granted != expected {
            return Err(Failure::new(
                "only-requester-org",
                format!("genesis of {tenant} grants {granted:?}, expected {expected:?}"),
            ));
        }
        let outsider = {
            let state = self.services.fake.state();
            granted
                .iter()
                .find(|grant| {
                    grant
                        .split_once('/')
                        .and_then(|(id, _)| Org::from_id(id))
                        .and_then(|org| ServicesFake::role(&state, org, &requester.email()))
                        .is_none()
                })
                .cloned()
        };
        if let Some(grant) = outsider {
            return Err(Failure::new(
                "only-requester-org",
                format!(
                    "genesis of {tenant} grants {grant}, an organisation {requester:?} isn't in"
                ),
            ));
        }
        if !granted.is_empty() {
            self.coverage.insert("genesis-org-grant");
        }
        Ok(())
    }

    async fn services_unlink(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        if !self.services_on(replica) {
            return Ok(Outcome::Skipped);
        }
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(Outcome::Skipped);
        };
        let id = self.tenants[tenant].id.clone();
        if !self.tenant_exists(&id).await? {
            return Ok(Outcome::Skipped);
        }
        let allowed = self.tenant_live(&id).await?
            && self.role_of(actor, tenant) == Some(Role::Administrator);
        let before = self.server_link(&id).await?;
        let down = self.services.fake.is_down();
        let reply = self
            .call(
                replica,
                Method::DELETE,
                &format!("/api/v1/tenants/{id}/services"),
                Auth::Bearer(&credential),
                None,
            )
            .await?;
        if !allowed {
            expect_denied(&reply, "effective-access")?;
            return Ok(Outcome::Applied);
        }
        let code = reply.body.get("code").and_then(Value::as_str);
        if self.config().services == ServicesMode::Cloud {
            if reply.status != 409 || code != Some("cloud-tenant-always-linked") {
                return Err(Failure::new(
                    "links-agree",
                    format!(
                        "unlinking a Cloud tenant returned {} {}",
                        reply.status, reply.body
                    ),
                ));
            }
            self.coverage.insert("cloud-unlink-refused");
            return Ok(Outcome::Applied);
        }
        let after = self.server_link(&id).await?;
        let Some(before) = before else {
            if reply.status != 404 || code != Some("services-not-linked") {
                return Err(Failure::new(
                    "link-flow",
                    format!(
                        "unlinking an unlinked tenant returned {} {}",
                        reply.status, reply.body
                    ),
                ));
            }
            return Ok(Outcome::Applied);
        };
        if before.status == TenantServiceLinkStatus::Active && down {
            if reply.status != 503 || code != Some("services-unavailable") || after.is_none() {
                return Err(Failure::new(
                    "services-outage",
                    format!(
                        "unlinking during an outage returned {} {} and left {:?}",
                        reply.status,
                        reply.body,
                        after.map(|link| link.status)
                    ),
                ));
            }
            self.coverage.insert("services-outage");
            return Ok(Outcome::Applied);
        }
        if reply.status == 503 && after.is_some() {
            return Ok(Outcome::Applied);
        }
        expect(&reply, "link-flow", |status| status == 200)?;
        if after.is_some() {
            return Err(Failure::new(
                "links-agree",
                "the server kept the link row after unlinking",
            ));
        }
        let active_at_services = self
            .services
            .fake
            .state()
            .links
            .iter()
            .any(|link| link.id == before.link_id && link.active);
        if active_at_services {
            return Err(Failure::new(
                "links-agree",
                format!("unlinking left {} active at Cloud Services", before.link_id),
            ));
        }
        self.coverage.insert("unlinked");
        Ok(Outcome::Applied)
    }

    fn dashboard_revoke(&mut self, actor: Actor, tenant: usize) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let id = self.tenants[tenant].id.clone();
        let fake = Arc::clone(&self.services.fake);
        let found = {
            let state = fake.state();
            state
                .links
                .iter()
                .rev()
                .find(|link| link.tenant_id == id && link.active)
                .map(|link| {
                    let manages = ServicesFake::role(&state, link.org, &actor.email())
                        .is_some_and(OrgRole::manages);
                    (link.id.clone(), manages && !link.hosted && !state.down)
                })
        };
        let Some((link, allowed)) = found else {
            return Ok(Outcome::Skipped);
        };
        match fake.dashboard_revoke(&actor.email(), &link) {
            Ok(()) if allowed => {
                self.coverage.insert("dashboard-revoke");
            }
            Err(_) if !allowed => {
                self.coverage.insert("dashboard-revoke-refused");
            }
            result => {
                return Err(Failure::new(
                    "link-flow",
                    format!(
                        "the dashboard revoke of {link} by {actor:?} gave {result:?}, expected allowed: {allowed}"
                    ),
                ));
            }
        }
        Ok(Outcome::Applied)
    }

    /// Every server row for a tenant the world knows of.
    pub(crate) async fn server_links(&self) -> Result<Vec<TenantServiceLink>, Failure> {
        let mut tenants: BTreeSet<String> = self
            .tenants
            .iter()
            .map(|tenant| tenant.id.clone())
            .collect();
        {
            let state = self.services.fake.state();
            tenants.extend(state.links.iter().map(|link| link.tenant_id.clone()));
            tenants.extend(state.drafts.iter().map(|draft| draft.tenant_id.clone()));
        }
        let mut rows = Vec::new();
        for tenant in tenants {
            if TenantId::parse(&tenant).is_err() {
                continue;
            }
            if let Some(row) = self.server_link(&tenant).await? {
                rows.push(row);
            }
        }
        Ok(rows)
    }

    async fn services_heartbeat(&mut self, replica: usize) -> Result<Outcome, Failure> {
        if !self.services_on(replica) {
            return Ok(Outcome::Skipped);
        }
        let before: Vec<TenantServiceLink> = self
            .server_links()
            .await?
            .into_iter()
            .filter(|row| row.status == TenantServiceLinkStatus::Active)
            .collect();
        if before.is_empty() {
            return Ok(Outcome::Skipped);
        }
        let down = self.services.fake.is_down();
        let state = Arc::clone(&self.replicas[self.replica(replica)].state);
        mttx_api_backend::services::heartbeat_all(&state).await;
        for row in before {
            let Some(after) = self.server_link(row.tenant_id.as_str()).await? else {
                continue;
            };
            if after.link_id != row.link_id {
                continue;
            }
            let last_error = after
                .last_error
                .as_deref()
                .and_then(|error| serde_json::from_str::<Value>(error).ok())
                .and_then(|error| error.get("code").and_then(Value::as_str).map(str::to_owned));
            if last_error.as_deref() == Some("signature_invalid") {
                return Err(Failure::new(
                    "links-agree",
                    format!(
                        "Cloud Services refused the signature of link {}",
                        row.link_id
                    ),
                ));
            }
            if down || last_error.as_deref() == Some("network_error") {
                continue;
            }
            let expected = {
                let state = self.services.fake.state();
                state
                    .links
                    .iter()
                    .find(|link| link.id == row.link_id)
                    .cloned()
                    .map(|link| {
                        (
                            link.active,
                            self.services.fake.link_billing(&state, &link).0,
                        )
                    })
            };
            match expected {
                Some((true, billing)) => {
                    if after.status != TenantServiceLinkStatus::Active
                        || after.billing_status.as_deref() != Some(billing)
                    {
                        return Err(Failure::new(
                            "billing",
                            format!(
                                "after a heartbeat the server holds {} as {:?} with billing {:?}, Cloud Services says {billing}",
                                row.link_id, after.status, after.billing_status
                            ),
                        ));
                    }
                    self.coverage.insert("heartbeat");
                    if billing == "lapsed" {
                        self.coverage.insert("billing-lapsed");
                    }
                }
                Some((false, _)) => {
                    if after.status != TenantServiceLinkStatus::Revoked {
                        return Err(Failure::new(
                            "links-agree",
                            format!(
                                "a heartbeat of revoked link {} left it {:?} on the server",
                                row.link_id, after.status
                            ),
                        ));
                    }
                    self.coverage.insert("revoke-reached-server");
                }
                None => {
                    return Err(Failure::new(
                        "links-agree",
                        format!(
                            "the server holds {}, which Cloud Services never created",
                            row.link_id
                        ),
                    ));
                }
            }
        }
        Ok(Outcome::Applied)
    }

    async fn services_sign_apns(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        if !self.services_on(replica) {
            return Ok(Outcome::Skipped);
        }
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(Outcome::Skipped);
        };
        let id = self.tenants[tenant].id.clone();
        if !self.tenant_live(&id).await? {
            return Ok(Outcome::Skipped);
        }
        let allowed = self.role_of(actor, tenant) == Some(Role::Administrator);
        let row = self.server_link(&id).await?;
        let (down, allows, signed_before) = {
            let state = self.services.fake.state();
            let link = row
                .as_ref()
                .and_then(|row| state.links.iter().find(|link| link.id == row.link_id))
                .cloned();
            let allows = link.map(|link| {
                let billing = self.services.fake.link_billing(&state, &link).0;
                (link.active, link.hosted || billing != "lapsed")
            });
            (state.down, allows, state.signed)
        };
        let reply = self
            .call(
                replica,
                Method::POST,
                &format!("/api/v1/tenants/{id}/apple/apns/requests"),
                Auth::Bearer(&credential),
                Some(json!({ "apple_id": "admin@example.test" })),
            )
            .await?;
        if !allowed {
            expect_denied(&reply, "effective-access")?;
            return Ok(Outcome::Applied);
        }
        let signed = self.services.fake.state().signed > signed_before;
        let code = reply.body.get("code").and_then(Value::as_str);
        let server_active = row
            .as_ref()
            .is_some_and(|row| row.status == TenantServiceLinkStatus::Active);
        let failure = |what: &str| {
            Failure::new(
                "billing",
                format!(
                    "signing APNs with a link that {what} returned {} {} (signed at Cloud Services: {signed})",
                    reply.status, reply.body
                ),
            )
        };
        if !server_active {
            if reply.status != 409 || code != Some("services-not-linked") || signed {
                return Err(failure("the server doesn't hold as active"));
            }
            return Ok(Outcome::Applied);
        }
        if down {
            if reply.status != 503 || code != Some("services-unavailable") || signed {
                return Err(failure("can't reach Cloud Services"));
            }
            self.coverage.insert("services-outage");
            return Ok(Outcome::Applied);
        }
        match allows {
            Some((true, true)) => {
                if !(200..300).contains(&reply.status) || !signed {
                    return Err(failure("billing allows"));
                }
                self.coverage.insert("apns-signed");
            }
            Some((true, false)) => {
                if reply.status != 402
                    || code != Some("billing-required")
                    || reply.body.get("billing_url").is_none()
                    || signed
                {
                    return Err(failure("billing doesn't allow"));
                }
                self.coverage.insert("billing-required");
            }
            Some((false, _)) => {
                if (200..300).contains(&reply.status) || signed {
                    return Err(failure("Cloud Services revoked"));
                }
                self.coverage.insert("apns-revoked-link");
            }
            None => return Err(failure("Cloud Services never created")),
        }
        Ok(Outcome::Applied)
    }

    /// The raw public key of the server's link key, decrypted as the server does.
    pub(crate) fn server_public_key(&self, row: &TenantServiceLink) -> Result<Vec<u8>, Failure> {
        let encoded = std::str::from_utf8(&row.encrypted_private_key)
            .map_err(|_| Failure::new("links-agree", "the link key isn't UTF-8"))?;
        let purpose = format!(
            "mattrax tenant service link {} {}",
            row.tenant_id, row.link_id
        );
        let der = self.replicas[0]
            .state
            .crypto
            .decrypt_bytes(&purpose, encoded)
            .map_err(|error| {
                Failure::new("links-agree", format!("decrypting the link key: {error}"))
            })?;
        let key = SigningKey::from_pkcs8_der(&der)
            .map_err(|error| Failure::new("links-agree", error.to_string()))?;
        Ok(key.public_key_raw())
    }
}

/// Adds this module's part of a generated configuration.
pub(crate) fn extend_config(_world: &World, _tenant: &str, _extras: &Extras, _config: &mut Value) {}

impl World {
    /// Cloud Services' daily cron: revokes self-hosted links that never sent a
    /// heartbeat within 72 hours of completion. Healing runs it once a day.
    pub(crate) fn services_daily_cron(&mut self) {
        let revoked = self.services.fake.daily_cron();
        self.coverage.insert("services-cron");
        if revoked > 0 {
            self.coverage.insert("cron-revoked-stale");
        }
    }
}
