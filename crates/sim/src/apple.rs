//! Apple devices at the protocol level: the profile download, the Profile
//! Service, SCEP and MDM check-ins, driven by a fake device that signs every
//! request with the identity certificate SCEP issued it. The server wakes
//! devices through a fake APNs that records every push per device token.

#![expect(
    clippy::disallowed_types,
    reason = "the APNs fake's lock guards plain data and is never held across an await"
)]

use crate::state::tenant::AppleDevice;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock};

use apple_certs::{Certificate, PrivateKey};
use base64::Engine as _;
use bytes::Bytes;
use http::{HeaderMap, Method, StatusCode};
use mttx_api_backend::state::ApiState;
use mttx_depot::{CommandState, DeviceListFilter, DevicePlatform};
use mttx_domain::{ApnsId, Clock, DeviceActionKind, DeviceState, EntropyRng, Timestamp};
use mttx_egress::{Egress, Policy, Request, Response, SendFuture};
use mttx_testkit::{Credential, TestRequest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::base::config::PUBLIC_URL;
use crate::base::failure::{Auth, Failure, expect, expect_code};
use crate::base::people::{Actor, Role};
use crate::base::seams::Prng;
use crate::base::seams::SimEntropy;
use crate::base::util::lock;
use crate::ctx::Ctx;
use crate::env::Env;
use crate::saml::SamlWorld;
use crate::services::ServicesWorld;
use crate::state::grants::Extras;
use crate::state::judge::id_of;
use crate::state::tenant::{ActionModel, DeploymentModel, DeviceModel, Platform, ServerDevice};
use crate::trace::Action;

/// The topic in the APNs certificate every tenant gets.
const APPLE_TOPIC: &str = "com.apple.mgmt.sim";
/// The host of `Settings::apns_url`.
const APNS_HOST: &str = "api.push.apple.com";
const MDM_PATH: &str = "/mdm/apple/mdm";
const CHECKIN_CONTENT_TYPE: &str = "application/x-apple-aspen-mdm-checkin";
const RESULT_CONTENT_TYPE: &str = "application/xml";
/// 2025-12-31T00:00:00Z: a day before every world's clock starts.
const MAKER_VALID_FROM: i64 = 1_767_139_200;
/// Twenty years: longer than any trial runs, healing included.
const LONG_LIFETIME: i64 = 20 * 365 * 86_400;
/// The sweep re-pushes a device with a due command every 15 minutes, and runs
/// every minute.
pub(crate) const REPUSH_SECONDS: i64 = 16 * 60;
/// The most commands one check-in answers before the device stops.
const SESSION_LIMIT: usize = 12;

fn unix(at: Timestamp) -> i64 {
    at.to_offset_date_time().unix_timestamp()
}

/// What every simulated device's maker built in, and the APNs key every
/// tenant's certificate uses. Generated once from a fixed seed, so every
/// process builds the same keys.
struct Maker {
    /// Stands in for Apple's iPhone Device CA. Every replica trusts it.
    ca: Certificate,
    ca_key: PrivateKey,
    /// The key behind every device's built-in identity certificate.
    identity_key: PrivateKey,
    apns_key: PrivateKey,
}

fn maker() -> &'static Maker {
    static MAKER: OnceLock<Maker> = OnceLock::new();
    MAKER.get_or_init(|| {
        let entropy = SimEntropy::new(0xA991_E000_D371_CE00);
        let mut rng = EntropyRng::new(&entropy);
        let ca_key = PrivateKey::generate_rsa_2048(&mut rng).expect("the maker CA key generates");
        let ca = Certificate::self_signed_ca(
            &mut rng,
            &ca_key,
            "Simulated Apple iPhone Device CA",
            MAKER_VALID_FROM,
            MAKER_VALID_FROM + LONG_LIFETIME,
        )
        .expect("the maker CA certificate builds");
        let identity_key =
            PrivateKey::generate_rsa_2048(&mut rng).expect("the device identity key generates");
        let apns_key = PrivateKey::generate_rsa_2048(&mut rng).expect("the APNs key generates");
        Maker {
            ca,
            ca_key,
            identity_key,
            apns_key,
        }
    })
}

/// Makes `state` trust the simulated device maker's CA, as a real server
/// trusts Apple's. Every replica is built through this.
pub(crate) fn trust_device_ca(state: &mut Arc<ApiState>) -> Result<(), Failure> {
    ApiState::trust_apple_device_identity_ca(state, maker().ca.clone())
        .map_err(|error| Failure::new("setup", error))
}

/// The fake APNs: accepts every push and records when each device token got one.
pub(crate) struct Apns {
    clock: Arc<dyn Clock>,
    pushes: Mutex<BTreeMap<String, Vec<i64>>>,
}

impl Apns {
    /// When the device with `token` was pushed, oldest first.
    pub(crate) fn pushes(&self, token: &[u8]) -> Vec<i64> {
        lock(&self.pushes)
            .get(&hex::encode(token))
            .cloned()
            .unwrap_or_default()
    }

    pub(crate) fn total(&self) -> usize {
        lock(&self.pushes).values().map(Vec::len).sum()
    }
}

impl Egress for Apns {
    fn send(&self, _policy: Policy, request: Request) -> SendFuture<'_> {
        let token = request
            .url
            .path()
            .strip_prefix("/3/device/")
            .map(str::to_owned);
        let status = match token {
            Some(token) if request.method == Method::POST => {
                let now = unix(self.clock.now());
                lock(&self.pushes).entry(token).or_default().push(now);
                StatusCode::OK
            }
            _ => StatusCode::NOT_FOUND,
        };
        Box::pin(async move {
            Ok(Response {
                status,
                headers: HeaderMap::new(),
                body: Bytes::new(),
            })
        })
    }
}

/// This module's part of a world.
pub(crate) struct AppleWorld {
    pub(crate) apns: Arc<Apns>,
    /// Tenants, by index, holding an APNs certificate.
    certified: BTreeSet<usize>,
}

impl AppleWorld {
    pub(crate) fn new(ctx: &Ctx<'_>) -> Self {
        let apns = Arc::new(Apns {
            clock: Arc::clone(ctx.clock),
            pushes: Mutex::new(BTreeMap::new()),
        });
        ctx.net
            .register(APNS_HOST, Arc::clone(&apns) as Arc<dyn Egress>);
        Self {
            apns,
            certified: BTreeSet::new(),
        }
    }
}

/// The device actions the simulated Apple devices are sent, in the order a
/// generated action picks them.
const SIMULATED: [DeviceActionKind; 6] = [
    DeviceActionKind::Sync,
    DeviceActionKind::Lock,
    DeviceActionKind::Restart,
    DeviceActionKind::Shutdown,
    DeviceActionKind::Wipe,
    DeviceActionKind::Unenroll,
];

/// The MDM `RequestType` a device action is sent as, or `None` for a sync,
/// which is only a push, and for actions these devices are never asked for.
fn request_type(kind: DeviceActionKind) -> Option<&'static str> {
    match kind {
        DeviceActionKind::Lock => Some("DeviceLock"),
        DeviceActionKind::Restart => Some("RestartDevice"),
        DeviceActionKind::Shutdown => Some("ShutDownDevice"),
        DeviceActionKind::Wipe => Some("EraseDevice"),
        DeviceActionKind::Unenroll => Some("RemoveProfile"),
        _ => None,
    }
}

/// Whether acknowledging it removes the device from management.
fn terminating(kind: DeviceActionKind) -> bool {
    matches!(kind, DeviceActionKind::Wipe | DeviceActionKind::Unenroll)
}

impl DeviceModel {
    /// Moves the server's row to `state`, if the server holds one.
    fn set_state(&mut self, state: DeviceState) {
        if let Some(server) = self.server.as_mut() {
            server.state = state;
        }
    }

    /// Whether the device has a pending action of `kind`.
    fn pending(&self, kind: DeviceActionKind) -> bool {
        self.actions
            .iter()
            .any(|action| action.kind == kind && action.pending())
    }

    /// Whether the server should be pushing it: a push token, and a pending
    /// action or an unenroll in flight.
    pub(crate) fn due(&self) -> bool {
        let Platform::Apple(apple) = &self.platform else {
            return false;
        };
        apple.registered_push
            && matches!(
                self.state(),
                Some(DeviceState::Enrolling | DeviceState::Enrolled | DeviceState::Unenrolling)
            )
            && (self.state() == Some(DeviceState::Unenrolling)
                || self.actions.iter().any(ActionModel::pending))
    }

    /// Whether the certificate SCEP issued has expired. Nothing renews it, so
    /// the server refuses the device from then on.
    pub(crate) fn expired(&self, now: i64) -> bool {
        self.server.is_some()
            && matches!(&self.platform, Platform::Apple(apple) if apple.certificate.not_after() <= now)
    }

    /// Whether the server can still reach the device: it has a row, it hasn't
    /// left management, and its agent still works.
    pub(crate) fn reachable(&self, now: i64) -> bool {
        self.server.is_some()
            && !self.unenrolled()
            && !self.expired(now)
            && !matches!(&self.platform, Platform::Android(android) if android.abandoned)
    }

    /// The actions the server should accept for it now. The device reports
    /// itself as an iPhone.
    fn available(&self, kind: DeviceActionKind) -> bool {
        match self.state() {
            Some(DeviceState::Enrolling) => kind == DeviceActionKind::Unenroll,
            Some(DeviceState::Enrolled) => match kind {
                DeviceActionKind::Sync
                | DeviceActionKind::Lock
                | DeviceActionKind::Wipe
                | DeviceActionKind::Unenroll => true,
                DeviceActionKind::Restart | DeviceActionKind::Shutdown => {
                    self.apple().supervised == Some(true)
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// The state an unenroll that errored or was cancelled returns to.
    fn before_unenroll(&self) -> DeviceState {
        if self.apple().registered_push {
            DeviceState::Enrolled
        } else {
            DeviceState::Enrolling
        }
    }
}

/// What happens around an enrollment's SCEP request.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScepTwist {
    #[default]
    None,
    /// A request with a made-up challenge first, which must fail.
    WrongChallenge,
    /// The challenge is sent again after it was used, which must fail.
    Replay,
    /// Two requests with the same challenge race on two replicas: one wins.
    Concurrent,
}

/// How far an enrollment goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Stop with the SCEP certificate, before Authenticate.
    Certificate,
    /// Stop after Authenticate, before TokenUpdate.
    Authenticated,
    /// TokenUpdate, then the first check-in, as a woken device does.
    #[default]
    Enrolled,
}

/// The device's answer to the first command of a check-in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    #[default]
    Acknowledged,
    Error,
    NotNow,
    Lost,
}

impl Answer {
    fn status(self) -> &'static str {
        match self {
            Self::Acknowledged => "Acknowledged",
            Self::Error => "Error",
            Self::NotNow => "NotNow",
            Self::Lost => "Lost",
        }
    }
}

/// This module's actions. Devices are named by their index among the tenant's
/// simulated Apple devices, modulo their count.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AppleAction {
    /// The tenant's creator deploys and approves its active configuration with
    /// Apple enrollment turned on.
    EnableApple { replica: usize, tenant: usize },
    /// The tenant gets an APNs certificate.
    InstallApns { tenant: usize },
    /// A device enrolls: `actor` downloads the profile, the device answers the
    /// Profile Service, asks SCEP for a certificate and checks in. With
    /// `device`, an existing device enrolls again.
    Enroll {
        actor: Actor,
        replica: usize,
        tenant: usize,
        shared: bool,
        #[serde(default)]
        device: Option<usize>,
        #[serde(default)]
        scep: ScepTwist,
        #[serde(default)]
        stage: Stage,
    },
    /// The device sends TokenUpdate.
    TokenUpdate {
        replica: usize,
        tenant: usize,
        device: usize,
    },
    /// The device checks in with `Idle` and answers what it gets.
    CheckIn {
        replica: usize,
        tenant: usize,
        device: usize,
        answer: Answer,
    },
    /// `actor` queues an action for the device through the tenant API.
    QueueAction {
        actor: Actor,
        replica: usize,
        tenant: usize,
        device: usize,
        action: DeviceActionKind,
    },
    /// `actor` cancels the device's oldest pending action.
    CancelAction {
        actor: Actor,
        replica: usize,
        tenant: usize,
        device: usize,
    },
    /// The device removes its MDM profile and sends CheckOut.
    CheckOut {
        replica: usize,
        tenant: usize,
        device: usize,
    },
}

/// Labels a bounded run must reach. The directed trace
/// `regressions/apple-lifecycle.json` reaches every one.
pub(crate) const REQUIRED: &[&str] = &[
    "apple-missing-apns",
    "apple-enrolled",
    "apple-enrolled-shared",
    "apple-pushed",
    "apple-command-acknowledged",
    "apple-command-error",
    "apple-not-now",
    "apple-reply-lost",
    "apple-delivered-cancelled",
    "apple-action-queued",
    "apple-action-refused",
    "apple-unenrolled",
    "apple-checked-out",
    "apple-checked-out-refused",
    "apple-max-devices-reached",
    "apple-reenrolled",
    "scep-wrong-challenge-refused",
    "scep-challenge-reused-refused",
    "scep-concurrent",
];

/// Turns Apple enrollment on in some generated configurations, and keeps it on
/// in most once it is. Validation refuses it without an APNs certificate, so
/// only tenants holding one get it.
pub(crate) fn generate_extras(
    prng: &mut Prng,
    env: &Env,
    apple: &AppleWorld,
    tenant: usize,
    extras: &mut Extras,
) {
    if !apple.certified.contains(&tenant) {
        return;
    }
    let model = &env.tenant(tenant);
    let on = model
        .active
        .and_then(|version| model.deployment(version))
        .is_some_and(|deployment| deployment.extras.apple);
    extras.apple = prng.chance(if on { 85 } else { 15 });
}

/// Picks one of this module's actions, or `None` when none applies now.
pub(crate) fn generate(prng: &mut Prng, env: &Env, apple: &AppleWorld) -> Option<Action> {
    let live: Vec<usize> = (0..env.tenant_count())
        .filter(|&tenant| env.tenant(tenant).live())
        .collect();
    if live.is_empty() {
        return None;
    }
    let tenant = prng.pick(&live);
    let replica = prng.below(env.replica_count());
    let model = &env.tenant(tenant);
    let creator = model.creator;
    let apple_on = model
        .active
        .and_then(|version| model.deployment(version))
        .is_some_and(|deployment| deployment.extras.apple);
    let actor = if prng.chance(60) {
        creator
    } else {
        prng.pick(&Actor::ALL)
    };
    let certified = apple.certified.contains(&tenant);
    let action = if !certified && prng.chance(if apple_on { 0 } else { 70 }) {
        if prng.chance(80) {
            AppleAction::InstallApns { tenant }
        } else {
            AppleAction::EnableApple { replica, tenant }
        }
    } else if !apple_on && prng.chance(70) {
        AppleAction::EnableApple { replica, tenant }
    } else {
        let devices = env.tenant(tenant).platform_count(DevicePlatform::Apple);
        let device = prng.below(devices.max(1));
        match prng.below(100) {
            _ if devices == 0 => enroll(prng, actor, replica, tenant, None),
            0..=29 => enroll(prng, actor, replica, tenant, None),
            30..=34 => enroll(prng, actor, replica, tenant, Some(device)),
            35..=59 => AppleAction::CheckIn {
                replica,
                tenant,
                device,
                answer: prng.pick(&[
                    Answer::Acknowledged,
                    Answer::Acknowledged,
                    Answer::Error,
                    Answer::NotNow,
                    Answer::Lost,
                ]),
            },
            60..=84 => AppleAction::QueueAction {
                actor: if prng.chance(80) { creator } else { actor },
                replica,
                tenant,
                device,
                action: prng.pick(&SIMULATED),
            },
            85..=89 => AppleAction::CancelAction {
                actor: if prng.chance(80) { creator } else { actor },
                replica,
                tenant,
                device,
            },
            90..=94 => AppleAction::TokenUpdate {
                replica,
                tenant,
                device,
            },
            _ => AppleAction::CheckOut {
                replica,
                tenant,
                device,
            },
        }
    };
    Some(Action::Apple(action))
}

fn enroll(
    prng: &mut Prng,
    actor: Actor,
    replica: usize,
    tenant: usize,
    device: Option<usize>,
) -> AppleAction {
    AppleAction::Enroll {
        actor,
        replica,
        tenant,
        shared: prng.chance(25),
        device,
        scep: prng.pick(&[
            ScepTwist::None,
            ScepTwist::None,
            ScepTwist::None,
            ScepTwist::WrongChallenge,
            ScepTwist::Replay,
            ScepTwist::Concurrent,
        ]),
        stage: prng.pick(&[
            Stage::Enrolled,
            Stage::Enrolled,
            Stage::Enrolled,
            Stage::Enrolled,
            Stage::Authenticated,
            Stage::Certificate,
        ]),
    }
}

/// A raw response from a device-facing route.
pub(crate) struct Raw {
    pub(crate) status: u16,
    pub(crate) body: Bytes,
}

impl Raw {
    pub(crate) fn code(&self) -> Option<String> {
        serde_json::from_slice::<Value>(&self.body)
            .ok()?
            .get("code")?
            .as_str()
            .map(str::to_owned)
    }

    pub(crate) fn describe(&self) -> String {
        format!("{} {}", self.status, String::from_utf8_lossy(&self.body))
    }
}

fn plist_xml(entries: Vec<(&str, plist::Value)>) -> Vec<u8> {
    let mut dict = plist::Dictionary::new();
    for (key, value) in entries {
        dict.insert(key.to_owned(), value);
    }
    let mut out = Vec::new();
    plist::to_writer_xml(&mut out, &plist::Value::Dictionary(dict))
        .expect("a dictionary of strings encodes as a plist");
    out
}

fn text(value: &str) -> plist::Value {
    plist::Value::String(value.to_owned())
}

fn der(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag, content.len() as u8];
    out.extend_from_slice(content);
    out
}

/// The content of a short DER value.
fn der_content(value: &[u8]) -> Option<&[u8]> {
    let len = *value.get(1)? as usize;
    if len & 0x80 != 0 {
        return None;
    }
    value.get(2..2 + len)
}

/// A signed profile's plist and the certificate that signed it.
fn open_profile(signed: &[u8]) -> Result<(plist::Dictionary, Certificate), Failure> {
    let parsed = apple_certs::cms_parse_signed_data(signed)
        .map_err(|error| Failure::new("apple-enrollment", format!("profile signature: {error}")))?;
    let content = parsed
        .content
        .ok_or_else(|| Failure::new("apple-enrollment", "the profile has no content"))?;
    let signer = parsed
        .signer_certificate
        .ok_or_else(|| Failure::new("apple-enrollment", "the profile has no signer"))?;
    let dict = plist::from_bytes::<plist::Value>(&content)
        .ok()
        .and_then(plist::Value::into_dictionary)
        .ok_or_else(|| Failure::new("apple-enrollment", "the profile is not a plist dictionary"))?;
    Ok((dict, signer))
}

fn string_in(dict: &plist::Dictionary, key: &str) -> Result<String, Failure> {
    dict.get(key)
        .and_then(plist::Value::as_string)
        .map(str::to_owned)
        .ok_or_else(|| Failure::new("apple-enrollment", format!("the profile has no {key}")))
}

/// The Profile Service URL (without the origin) and its challenge.
fn profile_service(signed: &[u8]) -> Result<(String, String), Failure> {
    let (dict, _) = open_profile(signed)?;
    let content = dict
        .get("PayloadContent")
        .and_then(plist::Value::as_dictionary)
        .ok_or_else(|| Failure::new("apple-enrollment", "the profile service has no content"))?;
    let url = string_in(content, "URL")?;
    let path = url.strip_prefix(PUBLIC_URL).unwrap_or(&url).to_owned();
    Ok((path, string_in(content, "Challenge")?))
}

/// What a device needs from an enrollment profile: the SCEP path and challenge,
/// and the CA that signed the profile, which SCEP requests are encrypted to.
struct EnrollmentProfile {
    scep_path: String,
    challenge: String,
    ca: Certificate,
}

fn enrollment_profile(signed: &[u8]) -> Result<EnrollmentProfile, Failure> {
    let (dict, ca) = open_profile(signed)?;
    let scep = dict
        .get("PayloadContent")
        .and_then(plist::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(plist::Value::as_dictionary)
        .find(|payload| {
            payload.get("PayloadType").and_then(plist::Value::as_string)
                == Some("com.apple.security.scep")
        })
        .ok_or_else(|| Failure::new("apple-enrollment", "the profile has no SCEP payload"))?;
    let url = string_in(scep, "URL")?;
    Ok(EnrollmentProfile {
        scep_path: url.strip_prefix(PUBLIC_URL).unwrap_or(&url).to_owned(),
        challenge: string_in(scep, "Challenge")?,
        ca,
    })
}

/// A command the server sent a device.
struct Command {
    uuid: String,
    request_type: String,
}

fn parse_command(body: &[u8]) -> Result<Command, Failure> {
    let dict = plist::from_bytes::<plist::Value>(body)
        .ok()
        .and_then(plist::Value::into_dictionary)
        .ok_or_else(|| {
            Failure::new(
                "apple-check-in",
                format!(
                    "a check-in reply isn't a command: {}",
                    String::from_utf8_lossy(body)
                ),
            )
        })?;
    let uuid = dict
        .get("CommandUUID")
        .and_then(plist::Value::as_string)
        .map(str::to_owned);
    let request_type = dict
        .get("Command")
        .and_then(plist::Value::as_dictionary)
        .and_then(|command| command.get("RequestType"))
        .and_then(plist::Value::as_string)
        .map(str::to_owned);
    match (uuid, request_type) {
        (Some(uuid), Some(request_type)) => Ok(Command { uuid, request_type }),
        _ => Err(Failure::new(
            "apple-check-in",
            "a command has no CommandUUID or RequestType",
        )),
    }
}

impl AppleWorld {
    fn apple_rng<'a>(&self, env: &'a Env) -> EntropyRng<'a> {
        EntropyRng::new(&**env.entropy())
    }

    fn apple_random(&self, env: &Env) -> u64 {
        let mut bytes = [0_u8; 8];
        env.entropy().fill_bytes(&mut bytes);
        u64::from_le_bytes(bytes)
    }

    /// Sends a device-facing request and judges it: no 5xx, and no secret the
    /// world issued echoed back.
    async fn apple_send(
        &self,
        env: &Env,
        replica: usize,
        method: Method,
        path: &str,
        headers: Vec<(&'static str, String)>,
        body: Option<Vec<u8>>,
    ) -> Result<Raw, Failure> {
        let replica = env.replica_slot(replica);
        let label = format!("{method} {path} on replica {replica}");
        let mut request: TestRequest<'_> =
            TestRequest::new(&*env.replica(replica).router, method, path);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        if let Some(body) = body {
            request = request.body(body);
        }
        let response = request.send().await;
        let status = response.status.as_u16();
        let lossy = String::from_utf8_lossy(&response.body).into_owned();
        if status >= 500 {
            return Err(Failure::new(
                "no-5xx",
                format!("{label} returned {status}: {lossy}"),
            ));
        }
        for secret in env.secrets() {
            if lossy.contains(secret.as_str()) {
                return Err(Failure::new(
                    "no-secret-echo",
                    format!("{label} echoed a secret"),
                ));
            }
        }
        Ok(Raw {
            status,
            body: response.body,
        })
    }

    /// A signed-in GET, with the DPoP proof the server checks.
    async fn apple_get_as(
        &self,
        env: &Env,
        replica: usize,
        path: &str,
        credential: &Credential,
    ) -> Result<Raw, Failure> {
        let url = format!("{PUBLIC_URL}{path}");
        let proof =
            credential
                .key
                .proof_at("GET", &url, Some(&credential.secret), env.iat(), &env.jti());
        self.apple_send(
            env,
            replica,
            Method::GET,
            path,
            vec![
                ("authorization", format!("DPoP {}", credential.secret)),
                ("dpop", proof),
            ],
            None,
        )
        .await
    }

    /// Posts `body` to the MDM endpoint, signed by the device's certificate.
    async fn apple_mdm(
        &self,
        env: &Env,
        replica: usize,
        device: &DeviceModel,
        content_type: &str,
        body: Vec<u8>,
    ) -> Result<Raw, Failure> {
        let apple = device.apple();
        let signature = apple_certs::cms_sign_with_attributes(
            &body,
            &apple.certificate,
            &apple.scep_key,
            &[],
            false,
        )
        .map_err(|error| Failure::new("setup", format!("signing an MDM request: {error}")))?;
        self.apple_send(
            env,
            replica,
            Method::POST,
            MDM_PATH,
            vec![
                ("content-type", content_type.to_owned()),
                (
                    "mdm-signature",
                    base64::engine::general_purpose::STANDARD.encode(signature),
                ),
            ],
            Some(body),
        )
        .await
    }

    /// Sends a check-in message from the device.
    async fn apple_checkin(
        &self,
        env: &Env,
        replica: usize,
        device: &DeviceModel,
        message_type: &str,
        fields: Vec<(&str, plist::Value)>,
    ) -> Result<Raw, Failure> {
        let mut entries = vec![
            ("MessageType", text(message_type)),
            ("UDID", text(&device.apple().udid)),
        ];
        entries.extend(fields);
        let reply = self
            .apple_mdm(
                env,
                replica,
                device,
                CHECKIN_CONTENT_TYPE,
                plist_xml(entries),
            )
            .await?;
        judge_unrecorded_checkin(device, message_type, &reply)?;
        Ok(reply)
    }

    /// The declarations a device is sent: every identifier is listed once, and
    /// the declaration fetched under each listed identifier is that identifier,
    /// with the server token the list gave.
    pub(crate) async fn declarations_agree(
        &self,
        env: &Env,
        replica: usize,
        device: &DeviceModel,
    ) -> Result<(), Failure> {
        let items = self
            .apple_checkin(
                env,
                replica,
                device,
                "DeclarativeManagement",
                vec![("Endpoint", text("declaration-items"))],
            )
            .await?;
        expect_raw(&items, "declarations-agree")?;
        let items: Value = serde_json::from_slice(&items.body).map_err(|error| {
            Failure::new(
                "declarations-agree",
                format!("declaration items are not JSON: {error}"),
            )
        })?;
        let lists = [
            ("Activations", "activation"),
            ("Assets", "asset"),
            ("Configurations", "configuration"),
            ("Management", "management"),
        ];
        let mut listed = BTreeSet::new();
        for (list, kind) in lists {
            for entry in items["Declarations"][list].as_array().into_iter().flatten() {
                let (Some(identifier), Some(token)) =
                    (entry["Identifier"].as_str(), entry["ServerToken"].as_str())
                else {
                    return Err(Failure::new(
                        "declarations-agree",
                        format!(
                            "a {kind} in the declaration items has no identifier or token: {entry}"
                        ),
                    ));
                };
                if !listed.insert(identifier.to_owned()) {
                    return Err(Failure::new(
                        "declarations-agree",
                        format!(
                            "the declaration items for {} list {identifier} twice",
                            device.apple().udid
                        ),
                    ));
                }
                let reply = self
                    .apple_checkin(
                        env,
                        replica,
                        device,
                        "DeclarativeManagement",
                        vec![(
                            "Endpoint",
                            text(&format!("declaration/{kind}/{identifier}")),
                        )],
                    )
                    .await?;
                expect_raw(&reply, "declarations-agree")?;
                let declaration: Value = serde_json::from_slice(&reply.body).map_err(|error| {
                    Failure::new(
                        "declarations-agree",
                        format!("{identifier} is not JSON: {error}"),
                    )
                })?;
                if declaration["Identifier"].as_str() != Some(identifier)
                    || declaration["ServerToken"].as_str() != Some(token)
                {
                    return Err(Failure::new(
                        "declarations-agree",
                        format!(
                            "{identifier} is listed with token {token} but fetched as {declaration}"
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Sends a SCEP PKCSReq for a CSR carrying `challenge`, and returns the
    /// certificate it was issued, or `None` when the server refused it.
    async fn apple_scep(
        &self,
        env: &Env,
        replica: usize,
        profile: &EnrollmentProfile,
        key: &PrivateKey,
        temporary: &Certificate,
        challenge: &str,
    ) -> Result<Option<Certificate>, Failure> {
        let csr = apple_certs::generate_csr_with_challenge(
            key,
            Some("Acme Device"),
            Some("Device"),
            Some(challenge),
        )
        .map_err(|error| Failure::new("setup", format!("building a CSR: {error}")))?;
        let encrypted =
            apple_certs::cms_enveloped_encrypt(&mut self.apple_rng(env), &csr, &profile.ca)
                .map_err(|error| Failure::new("setup", format!("encrypting a CSR: {error}")))?;
        let mut nonce = [0_u8; 16];
        env.entropy().fill_bytes(&mut nonce);
        let transaction = format!("tx-{:016x}", self.apple_random(env));
        let attributes = vec![
            (
                scep::OID_SCEP_TRANSACTION_ID.to_vec(),
                der(0x13, transaction.as_bytes()),
            ),
            (scep::OID_SCEP_MESSAGE_TYPE.to_vec(), der(0x13, b"19")),
            (scep::OID_SCEP_SENDER_NONCE.to_vec(), der(0x04, &nonce)),
        ];
        let message =
            apple_certs::cms_sign_with_attributes(&encrypted, temporary, key, &attributes, true)
                .map_err(|error| {
                    Failure::new("setup", format!("signing a SCEP request: {error}"))
                })?;
        let reply = self
            .apple_send(
                env,
                replica,
                Method::POST,
                &format!("{}?operation=PKIOperation", profile.scep_path),
                vec![("content-type", "application/x-pki-message".to_owned())],
                Some(message),
            )
            .await?;
        if reply.status != 200 {
            return Err(Failure::new(
                "apple-scep",
                format!("a PKIOperation returned {}", reply.describe()),
            ));
        }
        let parsed = apple_certs::cms_parse_signed_data(&reply.body)
            .map_err(|error| Failure::new("apple-scep", format!("CertRep: {error}")))?;
        let status = parsed
            .attributes
            .iter()
            .find(|(oid, _)| oid.as_slice() == scep::OID_SCEP_PKI_STATUS)
            .and_then(|(_, value)| der_content(value))
            .map(|content| String::from_utf8_lossy(content).into_owned());
        match status.as_deref() {
            Some("0") => {
                let content = parsed.content.ok_or_else(|| {
                    Failure::new("apple-scep", "a successful CertRep has no content")
                })?;
                let inner = apple_certs::cms_enveloped_decrypt(&content, temporary, key)
                    .map_err(|error| Failure::new("apple-scep", format!("CertRep: {error}")))?;
                let certificate = apple_certs::cms_parse_signed_data(&inner)
                    .map_err(|error| Failure::new("apple-scep", format!("CertRep: {error}")))?
                    .certificates
                    .first()
                    .cloned()
                    .ok_or_else(|| {
                        Failure::new("apple-scep", "a successful CertRep has no certificate")
                    })?;
                Ok(Some(certificate))
            }
            Some("2") => Ok(None),
            other => Err(Failure::new(
                "apple-scep",
                format!("a CertRep has pkiStatus {other:?}"),
            )),
        }
    }

    /// The tenant at `index`, if it exists and is live.
    fn apple_tenant(&self, env: &Env, index: usize) -> Option<usize> {
        env.tenant_slot(index)
            .filter(|&tenant| env.tenant(tenant).live())
    }

    /// The tenant's active deployment, if it has one.
    fn apple_active(&self, env: &Env, tenant: usize) -> Option<DeploymentModel> {
        let model = &env.tenant(tenant);
        model
            .active
            .and_then(|version| model.deployment(version))
            .cloned()
    }

    /// The Apple device at `device` modulo the tenant's count, if it has any.
    fn apple_device(&self, env: &Env, tenant: usize, device: usize) -> Option<usize> {
        env.tenant(tenant)
            .device_index(DevicePlatform::Apple, device)
    }

    pub(crate) async fn act_apple(
        &mut self,
        env: &mut Env,
        services: &mut ServicesWorld,
        saml: &SamlWorld,
        action: &AppleAction,
    ) -> Result<(), Failure> {
        match *action {
            AppleAction::EnableApple { replica, tenant } => {
                self.apple_enable(env, services, saml, replica, tenant)
                    .await
            }
            AppleAction::InstallApns { tenant } => self.apple_install_apns(env, tenant).await,
            AppleAction::Enroll {
                actor,
                replica,
                tenant,
                shared,
                device,
                scep,
                stage,
            } => {
                self.apple_enroll(
                    env, services, actor, replica, tenant, shared, device, scep, stage,
                )
                .await
            }
            AppleAction::TokenUpdate {
                replica,
                tenant,
                device,
            } => self.apple_token_update(env, replica, tenant, device).await,
            AppleAction::CheckIn {
                replica,
                tenant,
                device,
                answer,
            } => {
                let Some(tenant) = self.apple_tenant(env, tenant) else {
                    return Ok(());
                };
                let Some(index) = self.apple_device(env, tenant, device) else {
                    return Ok(());
                };
                if env.tenant(tenant).devices[index].server().is_none() {
                    return Ok(());
                }
                self.apple_session(env, replica, tenant, index, answer)
                    .await?;
                Ok(())
            }
            AppleAction::QueueAction {
                actor,
                replica,
                tenant,
                device,
                action,
            } => {
                self.apple_queue(env, services, actor, replica, tenant, device, action)
                    .await
            }
            AppleAction::CancelAction {
                actor,
                replica,
                tenant,
                device,
            } => {
                self.apple_cancel(env, services, actor, replica, tenant, device)
                    .await
            }
            AppleAction::CheckOut {
                replica,
                tenant,
                device,
            } => self.apple_check_out(env, replica, tenant, device).await,
        }
    }

    /// The creator redeploys the active configuration with Apple enrollment on,
    /// and approves it. Validation refuses it until the tenant has an APNs
    /// certificate.
    async fn apple_enable(
        &mut self,
        env: &mut Env,
        services: &mut ServicesWorld,
        saml: &SamlWorld,
        replica: usize,
        tenant: usize,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.apple_tenant(env, tenant) else {
            return Ok(());
        };
        let creator = env.tenant(tenant).creator;
        let Some(active) = self.apple_active(env, tenant) else {
            return Ok(());
        };
        if active.extras.apple || active.access.get(&creator) != Some(&Role::Administrator) {
            return Ok(());
        }
        let Some(credential) = env.first_credential(creator).cloned() else {
            return Ok(());
        };
        let id = env.tenant(tenant).id.clone();
        let mut extras = active.extras.clone();
        extras.apple = true;
        let config = saml.config_with(
            env,
            &id,
            &active.access,
            active.max_devices,
            active.android,
            &extras,
        );
        let reply = env
            .call(
                &services.fake,
                replica,
                Method::POST,
                &format!("/api/v1/tenants/{id}/deployments"),
                Auth::Bearer(&credential),
                Some(json!({ "config": config, "message": "turn on Apple enrollment" })),
            )
            .await?;
        let reply = env
            .commit_created(
                &services.fake,
                replica,
                &format!("/api/v1/tenants/{id}/deployments"),
                Auth::Bearer(&credential),
                reply,
            )
            .await?;
        if !self.certified.contains(&tenant) {
            expect_code(&reply, 422, "missing-apns", "apple-enrollment")?;
            env.cover("apple-missing-apns");
            return Ok(());
        }
        expect(&reply, "deploy", |status| (200..300).contains(&status))?;
        let id = id_of(&reply)?;
        env.tenant_mut(tenant).record_deployment(
            id.clone(),
            &DeploymentModel {
                version: 0,
                id: None,
                access: active.access.clone(),
                android: active.android,
                max_devices: active.max_devices,
                extras,
            },
        );
        let version = env
            .tenant(tenant)
            .deployment_by_id(&id)
            .map(|deployment| deployment.version)
            .ok_or_else(|| Failure::new("deploy", "the created deployment isn't recorded"))?;
        let approved = crate::race::send_once(
            env,
            saml,
            services,
            &Action::Approve {
                actor: creator,
                replica,
                tenant,
                version,
                force: true,
            },
        )
        .await?;
        expect(&approved, "approve", |status| (200..300).contains(&status))?;
        env.tenant_mut(tenant).active = Some(version);
        env.cover("apple-turned-on");
        Ok(())
    }

    /// Installs an APNs certificate for the tenant straight into the depot, as
    /// the testkit does: the import API checks the certificate against Apple's
    /// real roots, which a simulated certificate can't satisfy.
    async fn apple_install_apns(&mut self, env: &mut Env, tenant: usize) -> Result<(), Failure> {
        let Some(tenant) = self.apple_tenant(env, tenant) else {
            return Ok(());
        };
        if self.certified.contains(&tenant) {
            return Ok(());
        }
        let model = &env.tenant(tenant);
        let tenant_id = model.id.clone();
        let now = env.clock().now();
        let certificate = Certificate::self_signed_with_uid(
            &mut self.apple_rng(env),
            &maker().apns_key,
            "Simulated APNs",
            APPLE_TOPIC,
            unix(now) - 60,
            unix(now) + LONG_LIFETIME,
        )
        .map_err(|error| Failure::new("setup", format!("APNs certificate: {error}")))?;
        let key_pem = maker()
            .apns_key
            .to_pkcs8_pem()
            .map_err(|error| Failure::new("setup", format!("APNs key: {error}")))?;
        let id = ApnsId::from_label(&format!("aar_{}", env.jti()));
        let grant = mttx_testkit::tenant_grant::<mttx_authz::ApnsWrite>(&tenant_id);
        let actor = grant.principal().actor.clone();
        let encrypted_key = env
            .replica(0)
            .state
            .secrets
            .crypto
            .encrypt_bytes(
                &mttx_api_backend::jobs::apple_push::key_purpose(&tenant_id, id.as_str()),
                key_pem.as_bytes(),
            )
            .map_err(|error| Failure::new("setup", format!("APNs key: {error}")))?;
        env.depot()
            .apple_apns_import(
                &grant,
                mttx_depot::ApnsImportSource::OwnKey {
                    id: id.clone(),
                    apple_id: "it@example.test".to_owned(),
                    encrypted_key,
                    created_at: now,
                },
                mttx_depot::ApnsCertificate {
                    certificate_pem: certificate.to_pem(),
                    topic: APPLE_TOPIC.to_owned(),
                    fingerprint: certificate.fingerprint_sha256(),
                    not_before: now.add_seconds(-60),
                    not_after: now.add_seconds(LONG_LIFETIME),
                    imported_by: actor,
                    imported_at: now,
                },
            )
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?;
        self.certified.insert(tenant);
        Ok(())
    }

    /// A new simulated device: its UDID, push token and built-in identity.
    fn apple_new_device(&self, env: &Env) -> Result<DeviceModel, Failure> {
        let udid = format!("UDID-{:016X}", self.apple_random(env));
        let maker = maker();
        let csr = apple_certs::generate_csr(&maker.identity_key, Some(&udid), Some("iPhone"))
            .map_err(|error| Failure::new("setup", format!("identity CSR: {error}")))?;
        let identity = Certificate::sign_csr(
            &mut self.apple_rng(env),
            &csr,
            &maker.ca,
            &maker.ca_key,
            None,
            None,
            MAKER_VALID_FROM,
            MAKER_VALID_FROM + LONG_LIFETIME,
        )
        .map_err(|error| Failure::new("setup", format!("identity certificate: {error}")))?;
        let scep_key = PrivateKey::generate_rsa_2048(&mut self.apple_rng(env))
            .map_err(|error| Failure::new("setup", format!("SCEP key: {error}")))?;
        let token = self.apple_random(env).to_be_bytes().to_vec();
        Ok(DeviceModel {
            server: None,
            platform: Platform::Apple(AppleDevice {
                serial: format!("SER-{udid}"),
                udid,
                push_token: token,
                hardware_supervised: self.apple_random(env).is_multiple_of(2),
                identity,
                certificate: maker.ca.clone(),
                scep_key,
                registered_push: false,
                supervised: None,
                executions: BTreeMap::new(),
                checked_out: false,
            }),
            actions: Vec::new(),
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the fields of the action"
    )]
    async fn apple_enroll(
        &mut self,
        env: &mut Env,
        services: &mut ServicesWorld,
        actor: Actor,
        replica: usize,
        tenant: usize,
        shared: bool,
        device: Option<usize>,
        twist: ScepTwist,
        stage: Stage,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.apple_tenant(env, tenant) else {
            return Ok(());
        };
        let existing = match device {
            Some(device) => match self.apple_device(env, tenant, device) {
                Some(index) => Some(index),
                None => return Ok(()),
            },
            None => None,
        };
        let Some(credential) = env.first_credential(actor).cloned() else {
            return Ok(());
        };
        let tenant_id = env.tenant(tenant).id.clone();
        if env
            .depot()
            .tenant_record(&tenant_id)
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?
            .map(|record| record.tenant)
            .is_none()
        {
            return Ok(());
        }
        let token = tenant_id.to_string();
        let Some(active) = self.apple_active(env, tenant) else {
            return Ok(());
        };
        let role = active.access.get(&actor).copied();
        let path = format!(
            "/enroll/{token}/apple/profile{}",
            if shared { "?user=shared" } else { "" }
        );
        let downloaded = self.apple_get_as(env, replica, &path, &credential).await?;
        let refused = if !active.extras.apple {
            Some((403, "enrollment-disabled", "apple-enrollment-disabled"))
        } else if role.is_none() {
            Some((403, "not-granted", "apple-enroll-not-granted"))
        } else if shared && role != Some(Role::Administrator) {
            Some((403, "shared-needs-manage", "apple-enroll-not-granted"))
        } else {
            None
        };
        if let Some((status, code, label)) = refused {
            if downloaded.status != status || downloaded.code().as_deref() != Some(code) {
                return Err(Failure::new(
                    "apple-enrollment",
                    format!(
                        "{actor:?} ({role:?}) downloading a profile (shared: {shared}) expected {status} {code}, got {}",
                        downloaded.describe()
                    ),
                ));
            }
            env.cover(label);
            return Ok(());
        }
        if downloaded.status != 200 {
            return Err(Failure::new(
                "apple-enrollment",
                format!(
                    "{actor:?} ({role:?}) couldn't download a profile: {}",
                    downloaded.describe()
                ),
            ));
        }
        let (service, challenge) = profile_service(&downloaded.body)?;
        let mut fake = match existing {
            Some(index) => env.tenant(tenant).devices[index].clone(),
            None => self.apple_new_device(env)?,
        };
        let scep_key = fake.apple().scep_key.clone();
        let attributes = plist_xml(vec![
            ("UDID", text(&fake.apple().udid)),
            ("SERIAL", text(&fake.apple().serial)),
            ("PRODUCT", text("iPhone17,1")),
            ("VERSION", text("22A3354")),
            ("CHALLENGE", text(&challenge)),
        ]);
        let signed = apple_certs::cms_sign_with_attributes(
            &attributes,
            &fake.apple().identity,
            &maker().identity_key,
            &[],
            true,
        )
        .map_err(|error| Failure::new("setup", format!("signing attributes: {error}")))?;
        let answered = self
            .apple_send(
                env,
                replica,
                Method::POST,
                &service,
                vec![("content-type", "application/pkcs7-signature".to_owned())],
                Some(signed),
            )
            .await?;
        if answered.status != 200 {
            return Err(Failure::new(
                "apple-enrollment",
                format!(
                    "the Profile Service refused a device: {}",
                    answered.describe()
                ),
            ));
        }
        let profile = enrollment_profile(&answered.body)?;
        let now = unix(env.clock().now());
        let temporary = Certificate::self_signed_ca(
            &mut self.apple_rng(env),
            &scep_key,
            "scep-device",
            now - 60,
            now + 3600,
        )
        .map_err(|error| Failure::new("setup", format!("SCEP certificate: {error}")))?;
        let other = (replica + 1) % env.replica_count();
        if twist == ScepTwist::WrongChallenge {
            let wrong = format!("wrong-{:016x}", self.apple_random(env));
            let issued = self
                .apple_scep(env, replica, &profile, &scep_key, &temporary, &wrong)
                .await?;
            if issued.is_some() {
                return Err(Failure::new(
                    "single-use",
                    "SCEP issued a certificate for a made-up challenge",
                ));
            }
            env.cover("scep-wrong-challenge-refused");
        }
        let certificate = if twist == ScepTwist::Concurrent {
            let (one, two) = tokio::join!(
                self.apple_scep(
                    env,
                    replica,
                    &profile,
                    &scep_key,
                    &temporary,
                    &profile.challenge
                ),
                self.apple_scep(
                    env,
                    other,
                    &profile,
                    &scep_key,
                    &temporary,
                    &profile.challenge
                ),
            );
            let issued: Vec<Certificate> = [one?, two?].into_iter().flatten().collect();
            if issued.len() != 1 {
                return Err(Failure::new(
                    "single-use",
                    format!(
                        "two racing SCEP requests with one challenge got {} certificates",
                        issued.len()
                    ),
                ));
            }
            env.cover("scep-concurrent");
            issued.into_iter().next()
        } else {
            self.apple_scep(
                env,
                replica,
                &profile,
                &scep_key,
                &temporary,
                &profile.challenge,
            )
            .await?
        };
        let Some(certificate) = certificate else {
            return Err(Failure::new(
                "apple-scep",
                "SCEP refused the challenge the Profile Service just issued",
            ));
        };
        if twist == ScepTwist::Replay {
            let again = self
                .apple_scep(
                    env,
                    other,
                    &profile,
                    &scep_key,
                    &temporary,
                    &profile.challenge,
                )
                .await?;
            if again.is_some() {
                return Err(Failure::new(
                    "single-use",
                    "SCEP accepted a challenge that was already used",
                ));
            }
            env.cover("scep-challenge-reused-refused");
        }
        fake.apple_mut().certificate = certificate;
        let index = match existing {
            Some(index) => {
                env.tenant_mut(tenant).devices[index]
                    .apple_mut()
                    .certificate = fake.apple().certificate.clone();
                index
            }
            None => {
                env.tenant_mut(tenant).devices.push(fake);
                env.tenant(tenant).devices.len() - 1
            }
        };
        if stage == Stage::Certificate && existing.is_none() {
            env.cover("apple-certified");
            return Ok(());
        }
        let user = (!shared).then_some(actor);
        if !self
            .apple_authenticate(
                env,
                services,
                replica,
                tenant,
                index,
                user,
                active.max_devices,
            )
            .await?
        {
            return Ok(());
        }
        if stage != Stage::Enrolled {
            return Ok(());
        }
        self.apple_token_update_at(env, replica, tenant, index)
            .await?;
        self.apple_session(env, replica, tenant, index, Answer::Acknowledged)
            .await?;
        env.cover(if shared {
            "apple-enrolled-shared"
        } else {
            "apple-enrolled"
        });
        Ok(())
    }

    /// The device authenticates with its newest certificate. Returns whether
    /// the server took it; refusing is right only when the tenant is full.
    async fn apple_authenticate(
        &mut self,
        env: &mut Env,
        services: &mut ServicesWorld,
        replica: usize,
        tenant: usize,
        index: usize,
        user: Option<Actor>,
        max_devices: Option<u32>,
    ) -> Result<bool, Failure> {
        let device = env.tenant(tenant).devices[index].clone();
        let before = env
            .tenant(tenant)
            .devices
            .iter()
            .filter(|device| device.counted())
            .count();
        let full = !device.counted() && max_devices.is_some_and(|max| before >= max as usize);
        let limited = !device.counted()
            && !full
            && services.refused_by_allowance(env, tenant, replica).await?;
        let reply = self
            .apple_checkin(
                env,
                replica,
                &device,
                "Authenticate",
                vec![
                    ("DeviceName", text(&device.apple().udid)),
                    ("Model", text("iPhone17,1")),
                    ("ModelName", text("iPhone")),
                    ("OSVersion", text("18.0")),
                    ("BuildVersion", text("22A3354")),
                    ("ProductName", text("iPhone")),
                    ("SerialNumber", text(&device.apple().serial)),
                    ("Topic", text(APPLE_TOPIC)),
                ],
            )
            .await?;
        if full {
            if reply.status != 403 || reply.code().as_deref() != Some("device-limit-reached") {
                return Err(Failure::new(
                    "max-devices",
                    format!(
                        "an Apple device authenticated past max_devices ({before} counted, max {max_devices:?}): {}",
                        reply.describe()
                    ),
                ));
            }
            env.cover("apple-max-devices-reached");
            return Ok(false);
        }
        if limited {
            if reply.status != 403 || reply.code().as_deref() != Some("device-limit-reached") {
                return Err(Failure::new(
                    "free-devices",
                    format!(
                        "an Apple device authenticated past the Cloud Services allowance ({before} counted): {}",
                        reply.describe()
                    ),
                ));
            }
            env.cover("enrollment-limit-reached");
            return Ok(false);
        }
        if reply.status != 200 {
            return Err(Failure::new(
                "apple-enrollment",
                format!(
                    "Authenticate returned {} ({before} counted, max {max_devices:?})",
                    reply.describe()
                ),
            ));
        }
        let tenant_id = env.tenant(tenant).id.clone();
        let record = env
            .depot()
            .device_list_all(
                &tenant_id,
                DeviceListFilter {
                    platform: Some(DevicePlatform::Apple),
                    mode: None,
                    state: None,
                    search: Some(device.apple().udid.clone()),
                    limit: 100,
                    cursor: None,
                },
            )
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?
            .items
            .into_iter()
            .find(|stored| {
                stored
                    .apple()
                    .is_some_and(|apple| apple.udid == device.apple().udid)
            })
            .ok_or_else(|| {
                Failure::new("apple-enrollment", "an authenticated device has no row")
            })?;
        if let Some(previous) = device.server().map(|server| server.id.clone()) {
            if previous != record.id.to_string() {
                return Err(Failure::new(
                    "one-device-per-udid",
                    format!(
                        "UDID {} was {previous} and is now {}",
                        device.apple().udid,
                        record.id
                    ),
                ));
            }
            env.cover("apple-reenrolled");
        }
        let stored = &mut env.tenant_mut(tenant).devices[index];
        stored.server = Some(ServerDevice {
            id: record.id.to_string(),
            state: DeviceState::Enrolling,
            user,
            checked_in: true,
        });
        let apple = stored.apple_mut();
        apple.registered_push = false;
        apple.supervised = None;
        apple.checked_out = false;
        env.cover("apple-authenticated");
        Ok(true)
    }

    async fn apple_token_update(
        &mut self,
        env: &mut Env,
        replica: usize,
        tenant: usize,
        device: usize,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.apple_tenant(env, tenant) else {
            return Ok(());
        };
        let Some(index) = self.apple_device(env, tenant, device) else {
            return Ok(());
        };
        self.apple_token_update_at(env, replica, tenant, index)
            .await?;
        Ok(())
    }

    /// The device registers its push token. Only a device the server holds
    /// with a live certificate may.
    async fn apple_token_update_at(
        &mut self,
        env: &mut Env,
        replica: usize,
        tenant: usize,
        index: usize,
    ) -> Result<(), Failure> {
        let device = env.tenant(tenant).devices[index].clone();
        let reply = self
            .apple_checkin(
                env,
                replica,
                &device,
                "TokenUpdate",
                vec![
                    ("Topic", text(APPLE_TOPIC)),
                    (
                        "Token",
                        plist::Value::Data(device.apple().push_token.clone()),
                    ),
                    ("PushMagic", text(&format!("magic-{}", device.apple().udid))),
                ],
            )
            .await?;
        let accepted = !device.apple().checked_out
            && matches!(
                device.state(),
                Some(DeviceState::Enrolling | DeviceState::Enrolled | DeviceState::Unenrolling)
            );
        if !accepted {
            if (200..300).contains(&reply.status) {
                return Err(Failure::new(
                    "retired-device",
                    format!(
                        "a {:?} device (checked out: {}) registered a push token: {}",
                        device.state(),
                        device.apple().checked_out,
                        reply.describe()
                    ),
                ));
            }
            env.cover("apple-token-update-refused");
            return Ok(());
        }
        if reply.status != 200 {
            return Err(Failure::new(
                "apple-check-in",
                format!(
                    "TokenUpdate from a {:?} device returned {}",
                    device.state(),
                    reply.describe()
                ),
            ));
        }
        let stored = &mut env.tenant_mut(tenant).devices[index];
        stored.apple_mut().registered_push = true;
        if let Some(server) = stored.server_mut() {
            server.checked_in = true;
            if server.state == DeviceState::Enrolling {
                server.state = DeviceState::Enrolled;
            }
        }
        complete_syncs(stored);
        Ok(())
    }

    /// One check-in: the device sends `Idle` and answers each command it gets,
    /// the first with `answer` and the rest with `Acknowledged`, until the
    /// server has nothing more.
    async fn apple_session(
        &mut self,
        env: &mut Env,
        replica: usize,
        tenant: usize,
        index: usize,
        answer: Answer,
    ) -> Result<(), Failure> {
        let device = env.tenant(tenant).devices[index].clone();
        let idle = plist_xml(vec![
            ("Status", text("Idle")),
            ("UDID", text(&device.apple().udid)),
        ]);
        if device.unenrolled() {
            let reply = self
                .apple_mdm(env, replica, &device, RESULT_CONTENT_TYPE, idle)
                .await?;
            if device.apple().checked_out {
                if (200..300).contains(&reply.status) {
                    return Err(Failure::new(
                        "retired-device",
                        format!(
                            "a checked-out device's certificate still works: {}",
                            reply.describe()
                        ),
                    ));
                }
                env.cover("apple-checked-out-refused");
                return Ok(());
            }
            if reply.status == 200 && !reply.body.is_empty() {
                let command = parse_command(&reply.body)?;
                if device
                    .actions
                    .iter()
                    .any(|action| action.id == command.uuid)
                {
                    return Err(Failure::new(
                        "no-action-after-unenroll",
                        format!(
                            "a device that left management was sent {} ({})",
                            command.request_type, command.uuid
                        ),
                    ));
                }
            }
            env.cover("apple-zombie-check-in");
            return Ok(());
        }
        if device.expired(env.now_unix()) {
            let reply = self
                .apple_mdm(env, replica, &device, RESULT_CONTENT_TYPE, idle)
                .await?;
            if reply.status == 200 {
                return Err(Failure::new(
                    "apple-certificate-expired",
                    format!(
                        "a device whose certificate expired checked in: {}",
                        reply.describe()
                    ),
                ));
            }
            env.cover("apple-certificate-expired");
            return Ok(());
        }
        let mut message = idle;
        let mut answered_first = false;
        let mut first_reply = true;
        for _ in 0..SESSION_LIMIT {
            let device = env.tenant(tenant).devices[index].clone();
            let reply = self
                .apple_mdm(env, replica, &device, RESULT_CONTENT_TYPE, message)
                .await?;
            if reply.status != 200 {
                return Err(Failure::new(
                    "apple-check-in",
                    format!(
                        "a {:?} device's check-in returned {}",
                        device.state(),
                        reply.describe()
                    ),
                ));
            }
            if first_reply {
                first_reply = false;
                complete_syncs(&mut env.tenant_mut(tenant).devices[index]);
                env.cover("apple-check-in");
            }
            if reply.body.is_empty() {
                return Ok(());
            }
            let command = parse_command(&reply.body)?;
            let synthetic = command.request_type == "DeclarativeManagement";
            if !synthetic && !answered_first && answer == Answer::Lost {
                env.cover("apple-reply-lost");
                return Ok(());
            }
            let status = if synthetic || answered_first {
                Answer::Acknowledged
            } else {
                answered_first = true;
                answer
            };
            let action = device
                .actions
                .iter()
                .find(|action| action.id == command.uuid)
                .cloned();
            if let Some(action) = &action
                && request_type(action.kind) != Some(command.request_type.as_str())
            {
                return Err(Failure::new(
                    "apple-commands",
                    format!(
                        "action {} ({}) reached the device as {}",
                        action.id,
                        action.kind.as_str(),
                        command.request_type
                    ),
                ));
            }
            if action.is_none() && !synthetic && command.request_type != "DeviceInformation" {
                return Err(Failure::new(
                    "apple-commands",
                    format!(
                        "the device got {} ({}), which nobody asked for",
                        command.request_type, command.uuid
                    ),
                ));
            }
            let mut fields = vec![
                ("UDID", text(&device.apple().udid)),
                ("CommandUUID", text(&command.uuid)),
                ("Status", text(status.status())),
            ];
            if command.request_type == "DeviceInformation" && status == Answer::Acknowledged {
                let mut queries = plist::Dictionary::new();
                queries.insert(
                    "IsSupervised".to_owned(),
                    plist::Value::Boolean(device.apple().hardware_supervised),
                );
                fields.push(("QueryResponses", plist::Value::Dictionary(queries)));
            }
            if status == Answer::Error {
                let mut chain = plist::Dictionary::new();
                chain.insert("ErrorCode".to_owned(), plist::Value::Integer(12021.into()));
                chain.insert("ErrorDomain".to_owned(), text("MCMDMErrorDomain"));
                fields.push((
                    "ErrorChain",
                    plist::Value::Array(vec![plist::Value::Dictionary(chain)]),
                ));
            }
            message = plist_xml(fields);
            let stored = &mut env.tenant_mut(tenant).devices[index];
            match status {
                Answer::Acknowledged => {
                    let executed = stored
                        .apple_mut()
                        .executions
                        .entry(command.uuid.clone())
                        .or_default();
                    *executed += 1;
                    if *executed > 1 && !synthetic {
                        return Err(Failure::new(
                            "one-action-one-execution",
                            format!(
                                "the device was sent {} ({}) again after carrying it out",
                                command.request_type, command.uuid
                            ),
                        ));
                    }
                    if command.request_type == "DeviceInformation" {
                        stored.apple_mut().supervised = Some(device.apple().hardware_supervised);
                    }
                    if !synthetic {
                        env.cover("apple-command-acknowledged");
                    }
                }
                Answer::Error => {
                    env.cover("apple-command-error");
                }
                Answer::NotNow => {
                    env.cover("apple-not-now");
                }
                Answer::Lost => {}
            }
            let stored = &mut env.tenant_mut(tenant).devices[index];
            if let Some(action) = &action
                && status != Answer::NotNow
            {
                if let Some(model) = stored
                    .actions
                    .iter_mut()
                    .find(|model| model.id == action.id)
                    && model.pending()
                {
                    model.state = if status == Answer::Acknowledged {
                        CommandState::Completed
                    } else {
                        CommandState::Failed
                    };
                }
                if terminating(action.kind) {
                    if status == Answer::Acknowledged {
                        stored.set_state(DeviceState::Unenrolled);
                    } else if stored.state() == Some(DeviceState::Unenrolling) {
                        let resume = stored.before_unenroll();
                        stored.set_state(resume);
                    }
                }
            }
            if stored.unenrolled() {
                let device = stored.clone();
                let reply = self
                    .apple_mdm(env, replica, &device, RESULT_CONTENT_TYPE, message)
                    .await?;
                expect_raw(&reply, "apple-check-in")?;
                env.cover("apple-unenrolled");
                return Ok(());
            }
        }
        Ok(())
    }

    /// `actor` queues an action for the device. The model decides what the
    /// server must answer: who may, what the device supports in its state, and
    /// whether one of the same kind is pending.
    async fn apple_queue(
        &mut self,
        env: &mut Env,
        services: &mut ServicesWorld,
        actor: Actor,
        replica: usize,
        tenant: usize,
        device: usize,
        kind: DeviceActionKind,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.apple_tenant(env, tenant) else {
            return Ok(());
        };
        let Some(index) = self.apple_device(env, tenant, device) else {
            return Ok(());
        };
        let model = env.tenant(tenant).devices[index].clone();
        let Some(device_id) = model.server().map(|server| server.id.clone()) else {
            return Ok(());
        };
        let Some(credential) = env.first_credential(actor).cloned() else {
            return Ok(());
        };
        let allowed = env.role_of(actor, tenant) == Some(Role::Administrator);
        let id = env.tenant(tenant).id.clone();
        let reply = env
            .call(
                &services.fake,
                replica,
                Method::POST,
                &format!("/api/v1/tenants/{id}/devices/{device_id}/actions"),
                Auth::Bearer(&credential),
                Some(json!({ "type": kind.as_str() })),
            )
            .await?;
        if !allowed {
            crate::base::failure::expect_denied(&reply, "effective-access")?;
            return Ok(());
        }
        let code = reply.code();
        let expected = if model.pending(kind) {
            Some("action-pending")
        } else if !model.available(kind) {
            Some("action-unsupported")
        } else {
            None
        };
        if let Some(expected) = expected {
            if reply.status != 409 || code != Some(expected) {
                return Err(Failure::new(
                    "apple-actions",
                    format!(
                        "queueing {} on a {:?} device (supervised {:?}) expected 409 {expected}, got {} {}",
                        kind.as_str(),
                        model.state(),
                        model.apple().supervised,
                        reply.status,
                        reply.body
                    ),
                ));
            }
            env.cover("apple-action-refused");
            return Ok(());
        }
        if !(200..300).contains(&reply.status) {
            return Err(Failure::new(
                "apple-actions",
                format!(
                    "queueing {} on a {:?} device (supervised {:?}) returned {} {}",
                    kind.as_str(),
                    model.state(),
                    model.apple().supervised,
                    reply.status,
                    reply.body
                ),
            ));
        }
        let action_id = reply
            .body
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| {
                Failure::new("apple-actions", format!("no action ID in {}", reply.body))
            })?;
        let stored = &mut env.tenant_mut(tenant).devices[index];
        stored.actions.push(ActionModel {
            id: action_id,
            kind,
            state: CommandState::Queued,
        });
        if kind == DeviceActionKind::Unenroll {
            stored.set_state(DeviceState::Unenrolling);
        }
        env.cover("apple-action-queued");
        Ok(())
    }

    /// `actor` cancels the device's oldest pending action. Only one the
    /// server hasn't delivered may be cancelled; the server's own record says
    /// which, so an undelivered action is expected to cancel.
    async fn apple_cancel(
        &mut self,
        env: &mut Env,
        services: &mut ServicesWorld,
        actor: Actor,
        replica: usize,
        tenant: usize,
        device: usize,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.apple_tenant(env, tenant) else {
            return Ok(());
        };
        let Some(index) = self.apple_device(env, tenant, device) else {
            return Ok(());
        };
        let model = env.tenant(tenant).devices[index].clone();
        let (Some(device_id), Some(action)) = (
            model.server().map(|server| server.id.clone()),
            model
                .actions
                .iter()
                .find(|action| action.pending())
                .cloned(),
        ) else {
            return Ok(());
        };
        let Some(credential) = env.first_credential(actor).cloned() else {
            return Ok(());
        };
        let allowed = env.role_of(actor, tenant) == Some(Role::Administrator);
        let id = env.tenant(tenant).id.clone();
        let path = format!(
            "/api/v1/tenants/{id}/devices/{device_id}/actions/{}",
            action.id
        );
        let before = if allowed {
            let read = env
                .call(
                    &services.fake,
                    replica,
                    Method::GET,
                    &path,
                    Auth::Bearer(&credential),
                    None,
                )
                .await?;
            expect(&read, "apple-actions", |status| status == 200)?;
            Some(read.body)
        } else {
            None
        };
        let reply = env
            .call(
                &services.fake,
                replica,
                Method::DELETE,
                &path,
                Auth::Bearer(&credential),
                None,
            )
            .await?;
        let Some(before) = before else {
            crate::base::failure::expect_denied(&reply, "effective-access")?;
            return Ok(());
        };
        let finished = ["completed_at", "failed_at", "cancelled_at"]
            .iter()
            .any(|field| before.get(*field).is_some_and(|at| !at.is_null()));
        let delivered = before.get("delivered_at").is_some_and(|at| !at.is_null());
        if finished {
            if (200..300).contains(&reply.status) {
                return Err(Failure::new(
                    "apple-actions",
                    format!(
                        "a finished {} action was cancelled: {}",
                        action.kind.as_str(),
                        reply.body
                    ),
                ));
            }
            env.cover("apple-cancel-refused");
            return Ok(());
        }
        if !(200..300).contains(&reply.status) {
            return Err(Failure::new(
                "apple-actions",
                format!(
                    "cancelling an unfinished {} action returned {} {}",
                    action.kind.as_str(),
                    reply.status,
                    reply.body
                ),
            ));
        }
        let stored = &mut env.tenant_mut(tenant).devices[index];
        if let Some(model) = stored
            .actions
            .iter_mut()
            .find(|model| model.id == action.id)
        {
            model.state = CommandState::Cancelled;
        }
        if terminating(action.kind) && stored.state() == Some(DeviceState::Unenrolling) {
            let resume = stored.before_unenroll();
            stored.set_state(resume);
        }
        env.cover("apple-action-cancelled");
        if delivered {
            env.cover("apple-delivered-cancelled");
        }
        Ok(())
    }

    /// The device removes its profile and checks out. The server retires its
    /// certificate, so nothing it signs works again.
    async fn apple_check_out(
        &mut self,
        env: &mut Env,
        replica: usize,
        tenant: usize,
        device: usize,
    ) -> Result<(), Failure> {
        let Some(tenant) = self.apple_tenant(env, tenant) else {
            return Ok(());
        };
        let Some(index) = self.apple_device(env, tenant, device) else {
            return Ok(());
        };
        let device = env.tenant(tenant).devices[index].clone();
        if device.server().is_none() {
            return Ok(());
        }
        let reply = self
            .apple_checkin(
                env,
                replica,
                &device,
                "CheckOut",
                vec![("Topic", text(APPLE_TOPIC))],
            )
            .await?;
        if device.apple().checked_out {
            if (200..300).contains(&reply.status) {
                return Err(Failure::new(
                    "retired-device",
                    format!(
                        "a checked-out device checked out again: {}",
                        reply.describe()
                    ),
                ));
            }
            env.cover("apple-checked-out-refused");
            return Ok(());
        }
        expect_raw(&reply, "apple-check-in")?;
        let stored = &mut env.tenant_mut(tenant).devices[index];
        complete_syncs(stored);
        stored.set_state(DeviceState::Unenrolled);
        stored.apple_mut().checked_out = true;
        env.cover("apple-checked-out");
        Ok(())
    }
}

/// Any message from a device the server holds completes its pending syncs.
fn complete_syncs(device: &mut DeviceModel) {
    for action in &mut device.actions {
        if action.kind == DeviceActionKind::Sync && action.pending() {
            action.state = CommandState::Completed;
        }
    }
}

fn expect_raw(reply: &Raw, property: &'static str) -> Result<(), Failure> {
    if reply.status == 200 {
        Ok(())
    } else {
        Err(Failure::new(
            property,
            format!("status {}", reply.describe()),
        ))
    }
}

/// Adds this module's part of a generated configuration.
pub(crate) fn extend_config(enabled: bool, config: &mut Value) {
    if enabled {
        config["tenant"]["apple"] = json!({ "enrollment": {} });
    }
}

impl AppleWorld {
    /// Every 15 virtual minutes, including while healing: each Apple device the
    /// server holds in a live tenant checks in once and acknowledges whatever
    /// it receives, as a real device does when it's woken or on its own timer.
    pub(crate) async fn apple_tick(&mut self, env: &mut Env) -> Result<(), Failure> {
        let mut due = Vec::new();
        for (tenant, model) in (0..env.tenant_count()).map(|index| (index, env.tenant(index))) {
            if !model.live() {
                continue;
            }
            for (index, device) in model.devices.iter().enumerate() {
                if device.kind() == DevicePlatform::Apple
                    && matches!(
                        device.state(),
                        Some(
                            DeviceState::Enrolling
                                | DeviceState::Enrolled
                                | DeviceState::Unenrolling
                        )
                    )
                {
                    due.push((tenant, index));
                }
            }
        }
        for (turn, (tenant, index)) in due.into_iter().enumerate() {
            let replica = (env.steps() + turn) % env.replica_count();
            self.apple_session(env, replica, tenant, index, Answer::Acknowledged)
                .await?;
        }
        Ok(())
    }
}

/// A check-in from a device the server holds no record for is answered only
/// for Authenticate: any other message is refused as an unknown device.
pub(crate) fn judge_unrecorded_checkin(
    device: &DeviceModel,
    message_type: &str,
    reply: &Raw,
) -> Result<(), Failure> {
    if device.server().is_some() || message_type == "Authenticate" {
        return Ok(());
    }
    if reply.status != 400 || reply.code().as_deref() != Some("unknown-device") {
        return Err(Failure::new(
            "unknown-device",
            format!(
                "a device with no record sent {message_type}, answered {}",
                reply.describe()
            ),
        ));
    }
    Ok(())
}
