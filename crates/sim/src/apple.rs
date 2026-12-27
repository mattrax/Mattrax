//! Apple devices at the protocol level: the profile download, the Profile
//! Service, SCEP and MDM check-ins, driven by a fake device that signs every
//! request with the identity certificate SCEP issued it. The server wakes
//! devices through a fake APNs that records every push per device token.
#![expect(
    clippy::disallowed_types,
    reason = "the APNs fake's lock guards plain data and is never held across an await"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use apple_certs::{Certificate, PrivateKey};
use base64::Engine as _;
use bytes::Bytes;
use http::{HeaderMap, Method, StatusCode};
use mttx_api_backend::state::ApiState;
use mttx_depot::{DeviceListFilter, DevicePlatform};
use mttx_domain::{Clock, EntropyRng, TenantId, Timestamp};
use mttx_egress::{Egress, Policy, Request, Response, SendFuture};
use mttx_testkit::{Credential, TestRequest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::actions::{Action, Actor, Extras, Role};
use crate::properties::judge_unrecorded_checkin;
use crate::seams::SimEntropy;
use crate::trial::Prng;
use crate::world::{Auth, Ctx, DeploymentModel, Failure, Outcome, PUBLIC_URL, World, expect};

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

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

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

/// Where a simulated device is in its life, as the server should hold it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DeviceState {
    /// Holds an identity certificate but hasn't authenticated: no server row.
    Certified,
    Enrolling,
    Enrolled,
    Unenrolling,
    Unenrolled,
}

impl DeviceState {
    /// The state's name in the devices API, or `None` without a server row.
    pub(crate) fn wire(self) -> Option<&'static str> {
        match self {
            Self::Certified => None,
            Self::Enrolling => Some("enrolling"),
            Self::Enrolled => Some("enrolled"),
            Self::Unenrolling => Some("unenrolling"),
            Self::Unenrolled => Some("unenrolled"),
        }
    }

    /// Whether the device counts toward `max_devices`.
    fn counted(self) -> bool {
        matches!(self, Self::Enrolling | Self::Enrolled)
    }
}

/// A device action the model expects the server to hold.
#[derive(Clone, Debug)]
pub(crate) struct ActionModel {
    pub(crate) id: String,
    pub(crate) kind: AppleActionKind,
    /// Neither completed, failed nor cancelled.
    pub(crate) pending: bool,
}

/// One simulated Apple device and the model of its server row.
#[derive(Clone)]
pub(crate) struct AppleDevice {
    pub(crate) udid: String,
    pub(crate) serial: String,
    pub(crate) push_token: Vec<u8>,
    /// What the device answers to `IsSupervised`.
    pub(crate) hardware_supervised: bool,
    /// The identity its maker built in, which signs Profile Service attributes.
    pub(crate) identity: Certificate,
    pub(crate) scep_key: PrivateKey,
    /// The certificate SCEP issued, which signs every MDM request.
    pub(crate) certificate: Certificate,
    /// The server's device ID, once it authenticated.
    pub(crate) id: Option<String>,
    pub(crate) state: DeviceState,
    /// Whether the server holds the device's push token: a TokenUpdate since
    /// it last authenticated.
    pub(crate) registered_push: bool,
    /// The person it's recorded against, or `None` for a shared device.
    pub(crate) user: Option<Actor>,
    /// The supervision the server learned from DeviceInformation.
    pub(crate) supervised: Option<bool>,
    pub(crate) actions: Vec<ActionModel>,
    /// How many times the device carried out each command, by command UUID.
    pub(crate) executions: BTreeMap<String, u32>,
    /// The MDM profile is gone: the device acknowledged an unenroll or wipe,
    /// or checked out. It executes nothing more.
    pub(crate) removed: bool,
    /// It sent CheckOut, so the server revoked its certificate.
    pub(crate) checked_out: bool,
}

impl AppleDevice {
    /// Whether the certificate SCEP issued has expired. Nothing renews it, so
    /// the server refuses the device from then on.
    pub(crate) fn expired(&self, now: i64) -> bool {
        self.id.is_some() && self.certificate.not_after() <= now
    }

    fn pending(&self, kind: AppleActionKind) -> bool {
        self.actions
            .iter()
            .any(|action| action.kind == kind && action.pending)
    }

    /// Whether the server should be pushing it: a push token, and a pending
    /// action or an unenroll in flight.
    pub(crate) fn due(&self) -> bool {
        self.registered_push
            && matches!(
                self.state,
                DeviceState::Enrolling | DeviceState::Enrolled | DeviceState::Unenrolling
            )
            && (self.state == DeviceState::Unenrolling
                || self.actions.iter().any(|action| action.pending))
    }

    /// The actions the server should accept for it now. The device reports
    /// itself as an iPhone.
    fn available(&self, kind: AppleActionKind) -> bool {
        match self.state {
            DeviceState::Enrolling => kind == AppleActionKind::Unenroll,
            DeviceState::Enrolled => match kind {
                AppleActionKind::Sync
                | AppleActionKind::Lock
                | AppleActionKind::Wipe
                | AppleActionKind::Unenroll => true,
                AppleActionKind::Restart | AppleActionKind::Shutdown => {
                    self.supervised == Some(true)
                }
            },
            DeviceState::Certified | DeviceState::Unenrolling | DeviceState::Unenrolled => false,
        }
    }

    /// The state an unenroll that errored or was cancelled returns to.
    fn before_unenroll(&self) -> DeviceState {
        if self.registered_push {
            DeviceState::Enrolled
        } else {
            DeviceState::Enrolling
        }
    }
}

/// This module's part of a world.
pub(crate) struct AppleWorld {
    pub(crate) apns: Arc<Apns>,
    /// Tenants, by index, holding an APNs certificate.
    certified: BTreeSet<usize>,
    /// Each tenant's simulated devices, by tenant index.
    pub(crate) devices: BTreeMap<usize, Vec<AppleDevice>>,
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
            devices: BTreeMap::new(),
        }
    }

    fn devices(&self, tenant: usize) -> &[AppleDevice] {
        self.devices.get(&tenant).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The tenant's Apple devices that count toward `max_devices`.
    fn counted(&self, tenant: usize) -> usize {
        self.devices(tenant)
            .iter()
            .filter(|device| device.state.counted())
            .count()
    }
}

impl World {
    /// The tenant's Apple devices that count toward `max_devices`.
    pub(crate) fn apple_counted(&self, tenant: usize) -> usize {
        self.apple.counted(tenant)
    }
}

/// A device action an administrator queues for an Apple device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppleActionKind {
    Sync,
    Lock,
    Restart,
    Shutdown,
    Wipe,
    Unenroll,
}

impl AppleActionKind {
    const ALL: [AppleActionKind; 6] = [
        Self::Sync,
        Self::Lock,
        Self::Restart,
        Self::Shutdown,
        Self::Wipe,
        Self::Unenroll,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Sync => "sync",
            Self::Lock => "lock",
            Self::Restart => "restart",
            Self::Shutdown => "shutdown",
            Self::Wipe => "wipe",
            Self::Unenroll => "unenroll",
        }
    }

    /// The MDM `RequestType` the device receives, or `None` for a sync, which
    /// is only a push.
    fn request_type(self) -> Option<&'static str> {
        match self {
            Self::Sync => None,
            Self::Lock => Some("DeviceLock"),
            Self::Restart => Some("RestartDevice"),
            Self::Shutdown => Some("ShutDownDevice"),
            Self::Wipe => Some("EraseDevice"),
            Self::Unenroll => Some("RemoveProfile"),
        }
    }

    /// Whether acknowledging it removes the device from management.
    fn terminating(self) -> bool {
        matches!(self, Self::Wipe | Self::Unenroll)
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
        action: AppleActionKind,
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
pub(crate) fn generate_extras(prng: &mut Prng, world: &World, tenant: usize, extras: &mut Extras) {
    if !world.apple.certified.contains(&tenant) {
        return;
    }
    let model = &world.tenants[tenant];
    let on = model
        .active
        .and_then(|version| model.deployment(version))
        .is_some_and(|deployment| deployment.extras.apple);
    extras.apple = prng.chance(if on { 85 } else { 15 });
}

/// Picks one of this module's actions, or `None` when none applies now.
pub(crate) fn generate(prng: &mut Prng, world: &World) -> Option<Action> {
    let live: Vec<usize> = (0..world.tenants.len())
        .filter(|&tenant| world.tenants[tenant].live())
        .collect();
    if live.is_empty() {
        return None;
    }
    let tenant = prng.pick(&live);
    let replica = prng.below(world.replicas());
    let model = &world.tenants[tenant];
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
    let certified = world.apple.certified.contains(&tenant);
    let action = if !certified && prng.chance(if apple_on { 0 } else { 70 }) {
        if prng.chance(80) {
            AppleAction::InstallApns { tenant }
        } else {
            AppleAction::EnableApple { replica, tenant }
        }
    } else if !apple_on && prng.chance(70) {
        AppleAction::EnableApple { replica, tenant }
    } else {
        let devices = world.apple.devices(tenant).len();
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
                action: prng.pick(&AppleActionKind::ALL),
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

pub(crate) fn failure(property: &'static str, detail: impl std::fmt::Display) -> Failure {
    Failure::new(property, detail.to_string())
}

/// A signed profile's plist and the certificate that signed it.
fn open_profile(signed: &[u8]) -> Result<(plist::Dictionary, Certificate), Failure> {
    let parsed = apple_certs::cms_parse_signed_data(signed)
        .map_err(|error| failure("apple-enrollment", format!("profile signature: {error}")))?;
    let content = parsed
        .content
        .ok_or_else(|| failure("apple-enrollment", "the profile has no content"))?;
    let signer = parsed
        .signer_certificate
        .ok_or_else(|| failure("apple-enrollment", "the profile has no signer"))?;
    let dict = plist::from_bytes::<plist::Value>(&content)
        .ok()
        .and_then(plist::Value::into_dictionary)
        .ok_or_else(|| failure("apple-enrollment", "the profile is not a plist dictionary"))?;
    Ok((dict, signer))
}

fn string_in(dict: &plist::Dictionary, key: &str) -> Result<String, Failure> {
    dict.get(key)
        .and_then(plist::Value::as_string)
        .map(str::to_owned)
        .ok_or_else(|| failure("apple-enrollment", format!("the profile has no {key}")))
}

/// The Profile Service URL (without the origin) and its challenge.
fn profile_service(signed: &[u8]) -> Result<(String, String), Failure> {
    let (dict, _) = open_profile(signed)?;
    let content = dict
        .get("PayloadContent")
        .and_then(plist::Value::as_dictionary)
        .ok_or_else(|| failure("apple-enrollment", "the profile service has no content"))?;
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
        .ok_or_else(|| failure("apple-enrollment", "the profile has no SCEP payload"))?;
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
            failure(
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
        _ => Err(failure(
            "apple-check-in",
            "a command has no CommandUUID or RequestType",
        )),
    }
}

impl World {
    fn apple_rng(&self) -> EntropyRng<'_> {
        EntropyRng::new(&*self.shared.entropy)
    }

    fn apple_random(&self) -> u64 {
        let mut bytes = [0_u8; 8];
        self.shared.entropy.fill_bytes(&mut bytes);
        u64::from_le_bytes(bytes)
    }

    /// Sends a device-facing request and judges it: no 5xx, and no secret the
    /// world issued echoed back.
    async fn apple_send(
        &self,
        replica: usize,
        method: Method,
        path: &str,
        headers: Vec<(&'static str, String)>,
        body: Option<Vec<u8>>,
    ) -> Result<Raw, Failure> {
        let replica = self.replica(replica);
        let label = format!("{method} {path} on replica {replica}");
        let mut request: TestRequest<'_> =
            TestRequest::new(&*self.replicas[replica].router, method, path);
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
        for secret in &self.secrets {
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
        replica: usize,
        path: &str,
        credential: &Credential,
    ) -> Result<Raw, Failure> {
        let url = format!("{PUBLIC_URL}{path}");
        let proof = credential.key.proof_at(
            "GET",
            &url,
            Some(&credential.secret),
            self.iat(),
            &self.jti(),
        );
        self.apple_send(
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
        replica: usize,
        device: &AppleDevice,
        content_type: &str,
        body: Vec<u8>,
    ) -> Result<Raw, Failure> {
        let signature = apple_certs::cms_sign_with_attributes(
            &body,
            &device.certificate,
            &device.scep_key,
            &[],
            false,
        )
        .map_err(|error| failure("setup", format!("signing an MDM request: {error}")))?;
        self.apple_send(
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
        replica: usize,
        device: &AppleDevice,
        message_type: &str,
        fields: Vec<(&str, plist::Value)>,
    ) -> Result<Raw, Failure> {
        let mut entries = vec![
            ("MessageType", text(message_type)),
            ("UDID", text(&device.udid)),
        ];
        entries.extend(fields);
        let reply = self
            .apple_mdm(replica, device, CHECKIN_CONTENT_TYPE, plist_xml(entries))
            .await?;
        judge_unrecorded_checkin(device, message_type, &reply)?;
        Ok(reply)
    }

    /// The declarations a device is sent: every identifier is listed once, and
    /// the declaration fetched under each listed identifier is that identifier,
    /// with the server token the list gave.
    pub(crate) async fn declarations_agree(
        &self,
        replica: usize,
        device: &AppleDevice,
    ) -> Result<(), Failure> {
        let items = self
            .apple_checkin(
                replica,
                device,
                "DeclarativeManagement",
                vec![("Endpoint", text("declaration-items"))],
            )
            .await?;
        expect_raw(&items, "declarations-agree")?;
        let items: Value = serde_json::from_slice(&items.body).map_err(|error| {
            failure(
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
                    return Err(failure(
                        "declarations-agree",
                        format!(
                            "a {kind} in the declaration items has no identifier or token: {entry}"
                        ),
                    ));
                };
                if !listed.insert(identifier.to_owned()) {
                    return Err(failure(
                        "declarations-agree",
                        format!(
                            "the declaration items for {} list {identifier} twice",
                            device.udid
                        ),
                    ));
                }
                let reply = self
                    .apple_checkin(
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
                    failure(
                        "declarations-agree",
                        format!("{identifier} is not JSON: {error}"),
                    )
                })?;
                if declaration["Identifier"].as_str() != Some(identifier)
                    || declaration["ServerToken"].as_str() != Some(token)
                {
                    return Err(failure(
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
        .map_err(|error| failure("setup", format!("building a CSR: {error}")))?;
        let encrypted =
            apple_certs::cms_enveloped_encrypt(&mut self.apple_rng(), &csr, &profile.ca)
                .map_err(|error| failure("setup", format!("encrypting a CSR: {error}")))?;
        let mut nonce = [0_u8; 16];
        self.shared.entropy.fill_bytes(&mut nonce);
        let transaction = format!("tx-{:016x}", self.apple_random());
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
                .map_err(|error| failure("setup", format!("signing a SCEP request: {error}")))?;
        let reply = self
            .apple_send(
                replica,
                Method::POST,
                &format!("{}?operation=PKIOperation", profile.scep_path),
                vec![("content-type", "application/x-pki-message".to_owned())],
                Some(message),
            )
            .await?;
        if reply.status != 200 {
            return Err(failure(
                "apple-scep",
                format!("a PKIOperation returned {}", reply.describe()),
            ));
        }
        let parsed = apple_certs::cms_parse_signed_data(&reply.body)
            .map_err(|error| failure("apple-scep", format!("CertRep: {error}")))?;
        let status = parsed
            .attributes
            .iter()
            .find(|(oid, _)| oid.as_slice() == scep::OID_SCEP_PKI_STATUS)
            .and_then(|(_, value)| der_content(value))
            .map(|content| String::from_utf8_lossy(content).into_owned());
        match status.as_deref() {
            Some("0") => {
                let content = parsed
                    .content
                    .ok_or_else(|| failure("apple-scep", "a successful CertRep has no content"))?;
                let inner = apple_certs::cms_enveloped_decrypt(&content, temporary, key)
                    .map_err(|error| failure("apple-scep", format!("CertRep: {error}")))?;
                let certificate = apple_certs::cms_parse_signed_data(&inner)
                    .map_err(|error| failure("apple-scep", format!("CertRep: {error}")))?
                    .certificates
                    .first()
                    .cloned()
                    .ok_or_else(|| {
                        failure("apple-scep", "a successful CertRep has no certificate")
                    })?;
                Ok(Some(certificate))
            }
            Some("2") => Ok(None),
            other => Err(failure(
                "apple-scep",
                format!("a CertRep has pkiStatus {other:?}"),
            )),
        }
    }

    /// The tenant at `index`, if it exists and is live.
    fn apple_tenant(&self, index: usize) -> Option<usize> {
        self.tenant(index)
            .filter(|&tenant| self.tenants[tenant].live())
    }

    /// The tenant's active deployment, if it has one.
    fn apple_active(&self, tenant: usize) -> Option<DeploymentModel> {
        let model = &self.tenants[tenant];
        model
            .active
            .and_then(|version| model.deployment(version))
            .cloned()
    }

    /// The device at `device` modulo the tenant's count, if it has any.
    fn apple_device(&self, tenant: usize, device: usize) -> Option<usize> {
        let count = self.apple.devices(tenant).len();
        (count > 0).then(|| device % count)
    }

    pub(crate) fn apple_device_mut(&mut self, tenant: usize, index: usize) -> &mut AppleDevice {
        &mut self
            .apple
            .devices
            .get_mut(&tenant)
            .expect("the device index was checked")[index]
    }

    pub(crate) async fn act_apple(&mut self, action: &AppleAction) -> Result<Outcome, Failure> {
        match *action {
            AppleAction::EnableApple { replica, tenant } => {
                self.apple_enable(replica, tenant).await
            }
            AppleAction::InstallApns { tenant } => self.apple_install_apns(tenant).await,
            AppleAction::Enroll {
                actor,
                replica,
                tenant,
                shared,
                device,
                scep,
                stage,
            } => {
                self.apple_enroll(actor, replica, tenant, shared, device, scep, stage)
                    .await
            }
            AppleAction::TokenUpdate {
                replica,
                tenant,
                device,
            } => self.apple_token_update(replica, tenant, device).await,
            AppleAction::CheckIn {
                replica,
                tenant,
                device,
                answer,
            } => {
                let Some(tenant) = self.apple_tenant(tenant) else {
                    return Ok(Outcome::Skipped);
                };
                let Some(index) = self.apple_device(tenant, device) else {
                    return Ok(Outcome::Skipped);
                };
                if self.apple.devices(tenant)[index].id.is_none() {
                    return Ok(Outcome::Skipped);
                }
                self.apple_session(replica, tenant, index, answer).await?;
                Ok(Outcome::Applied)
            }
            AppleAction::QueueAction {
                actor,
                replica,
                tenant,
                device,
                action,
            } => {
                self.apple_queue(actor, replica, tenant, device, action)
                    .await
            }
            AppleAction::CancelAction {
                actor,
                replica,
                tenant,
                device,
            } => self.apple_cancel(actor, replica, tenant, device).await,
            AppleAction::CheckOut {
                replica,
                tenant,
                device,
            } => self.apple_check_out(replica, tenant, device).await,
        }
    }

    /// The creator redeploys the active configuration with Apple enrollment on,
    /// and approves it. Validation refuses it until the tenant has an APNs
    /// certificate.
    async fn apple_enable(&mut self, replica: usize, tenant: usize) -> Result<Outcome, Failure> {
        let Some(tenant) = self.apple_tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let creator = self.tenants[tenant].creator;
        let Some(active) = self.apple_active(tenant) else {
            return Ok(Outcome::Skipped);
        };
        if active.extras.apple || active.access.get(&creator) != Some(&Role::Administrator) {
            return Ok(Outcome::Skipped);
        }
        let Some(credential) = self.first_credential(creator).cloned() else {
            return Ok(Outcome::Skipped);
        };
        let id = self.tenants[tenant].id.clone();
        let mut extras = active.extras.clone();
        extras.apple = true;
        let config = self.config_with(
            &id,
            &active.access,
            active.max_devices,
            active.android,
            &extras,
        );
        let reply = self
            .call(
                replica,
                Method::POST,
                &format!("/api/v1/tenants/{id}/deployments"),
                Auth::Bearer(&credential),
                Some(json!({ "config": config, "message": "turn on Apple enrollment" })),
            )
            .await?;
        if !self.apple.certified.contains(&tenant) {
            if reply.status != 422
                || reply.body.get("code").and_then(Value::as_str) != Some("missing-apns")
            {
                return Err(failure(
                    "apple-enrollment",
                    format!(
                        "turning Apple on without an APNs certificate returned {} {}",
                        reply.status, reply.body
                    ),
                ));
            }
            self.coverage.insert("apple-missing-apns");
            return Ok(Outcome::Applied);
        }
        expect(&reply, "deploy", |status| (200..300).contains(&status))?;
        let version = reply
            .body
            .get("version")
            .and_then(Value::as_u64)
            .and_then(|version| u32::try_from(version).ok())
            .ok_or_else(|| failure("deploy", format!("no version in {}", reply.body)))?;
        self.tenants[tenant].deployments.push(DeploymentModel {
            version,
            access: active.access.clone(),
            android: active.android,
            max_devices: active.max_devices,
            extras,
        });
        let approved = self
            .approve_request(replica, tenant, version, creator, true)
            .await?;
        expect(&approved, "approve", |status| (200..300).contains(&status))?;
        self.tenants[tenant].active = Some(version);
        self.coverage.insert("apple-turned-on");
        Ok(Outcome::Applied)
    }

    /// Installs an APNs certificate for the tenant straight into the depot, as
    /// the testkit does: the import API checks the certificate against Apple's
    /// real roots, which a simulated certificate can't satisfy.
    async fn apple_install_apns(&mut self, tenant: usize) -> Result<Outcome, Failure> {
        let Some(tenant) = self.apple_tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        if self.apple.certified.contains(&tenant) {
            return Ok(Outcome::Skipped);
        }
        let model = &self.tenants[tenant];
        let tenant_id =
            TenantId::parse(&model.id).map_err(|error| failure("setup", format!("{error:?}")))?;
        let owner = mttx_domain::Email::parse(model.creator.email())
            .map_err(|error| failure("setup", format!("{error:?}")))?;
        let now = self.shared.clock.now();
        let certificate = Certificate::self_signed_with_uid(
            &mut self.apple_rng(),
            &maker().apns_key,
            "Simulated APNs",
            APPLE_TOPIC,
            unix(now) - 60,
            unix(now) + LONG_LIFETIME,
        )
        .map_err(|error| failure("setup", format!("APNs certificate: {error}")))?;
        let key_pem = maker()
            .apns_key
            .to_pkcs8_pem()
            .map_err(|error| failure("setup", format!("APNs key: {error}")))?;
        let id = format!("aar_{}", self.jti());
        let actor = mttx_domain::Actor {
            provider: self.people_identity(),
            subject: owner.as_str().to_owned(),
            email: Some(owner),
        };
        let encrypted_key = self.replicas[0]
            .state
            .crypto
            .encrypt_bytes(
                &mttx_api_backend::apple_push::key_purpose(&tenant_id, &id),
                key_pem.as_bytes(),
            )
            .map_err(|error| failure("setup", format!("APNs key: {error}")))?;
        self.shared
            .depot
            .apple_apns_import(
                &tenant_id,
                mttx_depot::ApnsImportSource::OwnKey {
                    id: id.clone(),
                    apple_id: "it@example.test".to_owned(),
                    encrypted_key,
                    created_by: actor.clone(),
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
            .map_err(|error| failure("setup", error.to_string()))?;
        self.apple.certified.insert(tenant);
        Ok(Outcome::Applied)
    }

    /// A new simulated device: its UDID, push token and built-in identity.
    fn apple_new_device(&self) -> Result<AppleDevice, Failure> {
        let udid = format!("UDID-{:016X}", self.apple_random());
        let maker = maker();
        let csr = apple_certs::generate_csr(&maker.identity_key, Some(&udid), Some("iPhone"))
            .map_err(|error| failure("setup", format!("identity CSR: {error}")))?;
        let identity = Certificate::sign_csr(
            &mut self.apple_rng(),
            &csr,
            &maker.ca,
            &maker.ca_key,
            None,
            None,
            MAKER_VALID_FROM,
            MAKER_VALID_FROM + LONG_LIFETIME,
        )
        .map_err(|error| failure("setup", format!("identity certificate: {error}")))?;
        let scep_key = PrivateKey::generate_rsa_2048(&mut self.apple_rng())
            .map_err(|error| failure("setup", format!("SCEP key: {error}")))?;
        let token = self.apple_random().to_be_bytes().to_vec();
        Ok(AppleDevice {
            serial: format!("SER-{udid}"),
            udid,
            push_token: token,
            hardware_supervised: self.apple_random().is_multiple_of(2),
            identity,
            certificate: maker.ca.clone(),
            scep_key,
            id: None,
            state: DeviceState::Certified,
            registered_push: false,
            user: None,
            supervised: None,
            actions: Vec::new(),
            executions: BTreeMap::new(),
            removed: false,
            checked_out: false,
        })
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the fields of the action"
    )]
    async fn apple_enroll(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        shared: bool,
        device: Option<usize>,
        twist: ScepTwist,
        stage: Stage,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.apple_tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let existing = match device {
            Some(device) => match self.apple_device(tenant, device) {
                Some(index) => Some(index),
                None => return Ok(Outcome::Skipped),
            },
            None => None,
        };
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(Outcome::Skipped);
        };
        let id = self.tenants[tenant].id.clone();
        let tenant_id =
            TenantId::parse(&id).map_err(|error| failure("setup", format!("{error:?}")))?;
        if self
            .shared
            .depot
            .tenant_record(&tenant_id)
            .await
            .map_err(|error| failure("setup", error.to_string()))?
            .map(|record| record.tenant)
            .is_none()
        {
            return Ok(Outcome::Skipped);
        }
        let token = tenant_id.to_string();
        let Some(active) = self.apple_active(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let role = active.access.get(&actor).copied();
        let path = format!(
            "/enroll/{token}/apple/profile{}",
            if shared { "?user=shared" } else { "" }
        );
        let downloaded = self.apple_get_as(replica, &path, &credential).await?;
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
                return Err(failure(
                    "apple-enrollment",
                    format!(
                        "{actor:?} ({role:?}) downloading a profile (shared: {shared}) expected {status} {code}, got {}",
                        downloaded.describe()
                    ),
                ));
            }
            self.coverage.insert(label);
            return Ok(Outcome::Applied);
        }
        if downloaded.status != 200 {
            return Err(failure(
                "apple-enrollment",
                format!(
                    "{actor:?} ({role:?}) couldn't download a profile: {}",
                    downloaded.describe()
                ),
            ));
        }
        let (service, challenge) = profile_service(&downloaded.body)?;
        let mut fake = match existing {
            Some(index) => self.apple.devices(tenant)[index].clone(),
            None => self.apple_new_device()?,
        };
        let attributes = plist_xml(vec![
            ("UDID", text(&fake.udid)),
            ("SERIAL", text(&fake.serial)),
            ("PRODUCT", text("iPhone17,1")),
            ("VERSION", text("22A3354")),
            ("CHALLENGE", text(&challenge)),
        ]);
        let signed = apple_certs::cms_sign_with_attributes(
            &attributes,
            &fake.identity,
            &maker().identity_key,
            &[],
            true,
        )
        .map_err(|error| failure("setup", format!("signing attributes: {error}")))?;
        let answered = self
            .apple_send(
                replica,
                Method::POST,
                &service,
                vec![("content-type", "application/pkcs7-signature".to_owned())],
                Some(signed),
            )
            .await?;
        if answered.status != 200 {
            return Err(failure(
                "apple-enrollment",
                format!(
                    "the Profile Service refused a device: {}",
                    answered.describe()
                ),
            ));
        }
        let profile = enrollment_profile(&answered.body)?;
        let now = unix(self.shared.clock.now());
        let temporary = Certificate::self_signed_ca(
            &mut self.apple_rng(),
            &fake.scep_key,
            "scep-device",
            now - 60,
            now + 3600,
        )
        .map_err(|error| failure("setup", format!("SCEP certificate: {error}")))?;
        let other = (replica + 1) % self.replicas();
        if twist == ScepTwist::WrongChallenge {
            let wrong = format!("wrong-{:016x}", self.apple_random());
            let issued = self
                .apple_scep(replica, &profile, &fake.scep_key, &temporary, &wrong)
                .await?;
            if issued.is_some() {
                return Err(failure(
                    "single-use",
                    "SCEP issued a certificate for a made-up challenge",
                ));
            }
            self.coverage.insert("scep-wrong-challenge-refused");
        }
        let certificate = if twist == ScepTwist::Concurrent {
            let (one, two) = tokio::join!(
                self.apple_scep(
                    replica,
                    &profile,
                    &fake.scep_key,
                    &temporary,
                    &profile.challenge
                ),
                self.apple_scep(
                    other,
                    &profile,
                    &fake.scep_key,
                    &temporary,
                    &profile.challenge
                ),
            );
            let issued: Vec<Certificate> = [one?, two?].into_iter().flatten().collect();
            if issued.len() != 1 {
                return Err(failure(
                    "single-use",
                    format!(
                        "two racing SCEP requests with one challenge got {} certificates",
                        issued.len()
                    ),
                ));
            }
            self.coverage.insert("scep-concurrent");
            issued.into_iter().next()
        } else {
            self.apple_scep(
                replica,
                &profile,
                &fake.scep_key,
                &temporary,
                &profile.challenge,
            )
            .await?
        };
        let Some(certificate) = certificate else {
            return Err(failure(
                "apple-scep",
                "SCEP refused the challenge the Profile Service just issued",
            ));
        };
        if twist == ScepTwist::Replay {
            let again = self
                .apple_scep(
                    other,
                    &profile,
                    &fake.scep_key,
                    &temporary,
                    &profile.challenge,
                )
                .await?;
            if again.is_some() {
                return Err(failure(
                    "single-use",
                    "SCEP accepted a challenge that was already used",
                ));
            }
            self.coverage.insert("scep-challenge-reused-refused");
        }
        fake.certificate = certificate;
        let index = match existing {
            Some(index) => {
                self.apple.devices.entry(tenant).or_default()[index].certificate =
                    fake.certificate.clone();
                index
            }
            None => {
                let devices = self.apple.devices.entry(tenant).or_default();
                devices.push(fake);
                devices.len() - 1
            }
        };
        if stage == Stage::Certificate && existing.is_none() {
            self.coverage.insert("apple-certified");
            return Ok(Outcome::Applied);
        }
        let user = (!shared).then_some(actor);
        if !self
            .apple_authenticate(replica, tenant, index, user, active.max_devices)
            .await?
        {
            return Ok(Outcome::Applied);
        }
        if stage != Stage::Enrolled {
            return Ok(Outcome::Applied);
        }
        self.apple_token_update_at(replica, tenant, index).await?;
        self.apple_session(replica, tenant, index, Answer::Acknowledged)
            .await?;
        self.coverage.insert(if shared {
            "apple-enrolled-shared"
        } else {
            "apple-enrolled"
        });
        Ok(Outcome::Applied)
    }

    /// The device authenticates with its newest certificate. Returns whether
    /// the server took it; refusing is right only when the tenant is full.
    async fn apple_authenticate(
        &mut self,
        replica: usize,
        tenant: usize,
        index: usize,
        user: Option<Actor>,
        max_devices: Option<u32>,
    ) -> Result<bool, Failure> {
        let device = self.apple.devices(tenant)[index].clone();
        let before = self.tenants[tenant]
            .devices
            .iter()
            .filter(|device| !device.unenrolled)
            .count()
            + self.apple.counted(tenant);
        let full = !device.state.counted() && max_devices.is_some_and(|max| before >= max as usize);
        let limited =
            !device.state.counted() && !full && self.refused_by_allowance(tenant, replica).await?;
        let reply = self
            .apple_checkin(
                replica,
                &device,
                "Authenticate",
                vec![
                    ("DeviceName", text(&device.udid)),
                    ("Model", text("iPhone17,1")),
                    ("ModelName", text("iPhone")),
                    ("OSVersion", text("18.0")),
                    ("BuildVersion", text("22A3354")),
                    ("ProductName", text("iPhone")),
                    ("SerialNumber", text(&device.serial)),
                    ("Topic", text(APPLE_TOPIC)),
                ],
            )
            .await?;
        if full {
            if reply.status != 403 || reply.code().as_deref() != Some("device-limit-reached") {
                return Err(failure(
                    "max-devices",
                    format!(
                        "an Apple device authenticated past max_devices ({before} counted, max {max_devices:?}): {}",
                        reply.describe()
                    ),
                ));
            }
            self.coverage.insert("apple-max-devices-reached");
            return Ok(false);
        }
        if limited {
            if reply.status != 403 || reply.code().as_deref() != Some("device-limit-reached") {
                return Err(failure(
                    "free-devices",
                    format!(
                        "an Apple device authenticated past the Cloud Services allowance ({before} counted): {}",
                        reply.describe()
                    ),
                ));
            }
            self.coverage.insert("enrollment-limit-reached");
            return Ok(false);
        }
        if reply.status != 200 {
            return Err(failure(
                "apple-enrollment",
                format!(
                    "Authenticate returned {} ({before} counted, max {max_devices:?})",
                    reply.describe()
                ),
            ));
        }
        let tenant_id = TenantId::parse(&self.tenants[tenant].id)
            .map_err(|error| failure("setup", format!("{error:?}")))?;
        let record = self
            .shared
            .depot
            .device_list_all(
                &tenant_id,
                DeviceListFilter {
                    platform: Some(DevicePlatform::Apple),
                    mode: None,
                    state: None,
                    search: Some(device.udid.clone()),
                    limit: 100,
                    cursor: None,
                },
            )
            .await
            .map_err(|error| failure("setup", error.to_string()))?
            .items
            .into_iter()
            .find(|stored| {
                stored
                    .apple()
                    .is_some_and(|apple| apple.udid == device.udid)
            })
            .ok_or_else(|| failure("apple-enrollment", "an authenticated device has no row"))?;
        if let Some(previous) = &device.id {
            if *previous != record.id.to_string() {
                return Err(failure(
                    "one-device-per-udid",
                    format!(
                        "UDID {} was {previous} and is now {}",
                        device.udid, record.id
                    ),
                ));
            }
            self.coverage.insert("apple-reenrolled");
        }
        let stored = self.apple_device_mut(tenant, index);
        stored.id = Some(record.id.to_string());
        stored.state = DeviceState::Enrolling;
        stored.registered_push = false;
        stored.supervised = None;
        stored.user = user;
        stored.removed = false;
        stored.checked_out = false;
        self.coverage.insert("apple-authenticated");
        Ok(true)
    }

    async fn apple_token_update(
        &mut self,
        replica: usize,
        tenant: usize,
        device: usize,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.apple_tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let Some(index) = self.apple_device(tenant, device) else {
            return Ok(Outcome::Skipped);
        };
        self.apple_token_update_at(replica, tenant, index).await?;
        Ok(Outcome::Applied)
    }

    /// The device registers its push token. Only a device the server holds
    /// with a live certificate may.
    async fn apple_token_update_at(
        &mut self,
        replica: usize,
        tenant: usize,
        index: usize,
    ) -> Result<(), Failure> {
        let device = self.apple.devices(tenant)[index].clone();
        let reply = self
            .apple_checkin(
                replica,
                &device,
                "TokenUpdate",
                vec![
                    ("Topic", text(APPLE_TOPIC)),
                    ("Token", plist::Value::Data(device.push_token.clone())),
                    ("PushMagic", text(&format!("magic-{}", device.udid))),
                ],
            )
            .await?;
        let accepted = !device.checked_out
            && matches!(
                device.state,
                DeviceState::Enrolling | DeviceState::Enrolled | DeviceState::Unenrolling
            );
        if !accepted {
            if (200..300).contains(&reply.status) {
                return Err(failure(
                    "retired-device",
                    format!(
                        "a {:?} device (checked out: {}) registered a push token: {}",
                        device.state,
                        device.checked_out,
                        reply.describe()
                    ),
                ));
            }
            self.coverage.insert("apple-token-update-refused");
            return Ok(());
        }
        if reply.status != 200 {
            return Err(failure(
                "apple-check-in",
                format!(
                    "TokenUpdate from a {:?} device returned {}",
                    device.state,
                    reply.describe()
                ),
            ));
        }
        let stored = self.apple_device_mut(tenant, index);
        stored.registered_push = true;
        if stored.state == DeviceState::Enrolling {
            stored.state = DeviceState::Enrolled;
        }
        complete_syncs(stored);
        Ok(())
    }

    /// One check-in: the device sends `Idle` and answers each command it gets,
    /// the first with `answer` and the rest with `Acknowledged`, until the
    /// server has nothing more.
    async fn apple_session(
        &mut self,
        replica: usize,
        tenant: usize,
        index: usize,
        answer: Answer,
    ) -> Result<(), Failure> {
        let device = self.apple.devices(tenant)[index].clone();
        let idle = plist_xml(vec![("Status", text("Idle")), ("UDID", text(&device.udid))]);
        if device.removed {
            let reply = self
                .apple_mdm(replica, &device, RESULT_CONTENT_TYPE, idle)
                .await?;
            if device.checked_out {
                if (200..300).contains(&reply.status) {
                    return Err(failure(
                        "retired-device",
                        format!(
                            "a checked-out device's certificate still works: {}",
                            reply.describe()
                        ),
                    ));
                }
                self.coverage.insert("apple-checked-out-refused");
                return Ok(());
            }
            if reply.status == 200 && !reply.body.is_empty() {
                let command = parse_command(&reply.body)?;
                if device
                    .actions
                    .iter()
                    .any(|action| action.id == command.uuid)
                {
                    return Err(failure(
                        "no-action-after-unenroll",
                        format!(
                            "a device that left management was sent {} ({})",
                            command.request_type, command.uuid
                        ),
                    ));
                }
            }
            self.coverage.insert("apple-zombie-check-in");
            return Ok(());
        }
        if device.expired(self.now_unix()) {
            let reply = self
                .apple_mdm(replica, &device, RESULT_CONTENT_TYPE, idle)
                .await?;
            if reply.status == 200 {
                return Err(failure(
                    "apple-certificate-expired",
                    format!(
                        "a device whose certificate expired checked in: {}",
                        reply.describe()
                    ),
                ));
            }
            self.coverage.insert("apple-certificate-expired");
            return Ok(());
        }
        let mut message = idle;
        let mut answered_first = false;
        let mut first_reply = true;
        for _ in 0..SESSION_LIMIT {
            let device = self.apple.devices(tenant)[index].clone();
            let reply = self
                .apple_mdm(replica, &device, RESULT_CONTENT_TYPE, message)
                .await?;
            if reply.status != 200 {
                return Err(failure(
                    "apple-check-in",
                    format!(
                        "a {:?} device's check-in returned {}",
                        device.state,
                        reply.describe()
                    ),
                ));
            }
            if first_reply {
                first_reply = false;
                complete_syncs(self.apple_device_mut(tenant, index));
                self.coverage.insert("apple-check-in");
            }
            if reply.body.is_empty() {
                return Ok(());
            }
            let command = parse_command(&reply.body)?;
            let synthetic = command.request_type == "DeclarativeManagement";
            if !synthetic && !answered_first && answer == Answer::Lost {
                self.coverage.insert("apple-reply-lost");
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
                && action.kind.request_type() != Some(command.request_type.as_str())
            {
                return Err(failure(
                    "apple-commands",
                    format!(
                        "action {} ({}) reached the device as {}",
                        action.id,
                        action.kind.name(),
                        command.request_type
                    ),
                ));
            }
            if action.is_none() && !synthetic && command.request_type != "DeviceInformation" {
                return Err(failure(
                    "apple-commands",
                    format!(
                        "the device got {} ({}), which nobody asked for",
                        command.request_type, command.uuid
                    ),
                ));
            }
            let mut fields = vec![
                ("UDID", text(&device.udid)),
                ("CommandUUID", text(&command.uuid)),
                ("Status", text(status.status())),
            ];
            if command.request_type == "DeviceInformation" && status == Answer::Acknowledged {
                let mut queries = plist::Dictionary::new();
                queries.insert(
                    "IsSupervised".to_owned(),
                    plist::Value::Boolean(device.hardware_supervised),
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
            let stored = self.apple_device_mut(tenant, index);
            match status {
                Answer::Acknowledged => {
                    let executed = stored.executions.entry(command.uuid.clone()).or_default();
                    *executed += 1;
                    if *executed > 1 && !synthetic {
                        return Err(failure(
                            "one-action-one-execution",
                            format!(
                                "the device was sent {} ({}) again after carrying it out",
                                command.request_type, command.uuid
                            ),
                        ));
                    }
                    if command.request_type == "DeviceInformation" {
                        stored.supervised = Some(stored.hardware_supervised);
                    }
                    if !synthetic {
                        self.coverage.insert("apple-command-acknowledged");
                    }
                }
                Answer::Error => {
                    self.coverage.insert("apple-command-error");
                }
                Answer::NotNow => {
                    self.coverage.insert("apple-not-now");
                }
                Answer::Lost => {}
            }
            let stored = self.apple_device_mut(tenant, index);
            if let Some(action) = &action
                && status != Answer::NotNow
            {
                if let Some(model) = stored
                    .actions
                    .iter_mut()
                    .find(|model| model.id == action.id)
                {
                    model.pending = false;
                }
                if action.kind.terminating() {
                    if status == Answer::Acknowledged {
                        stored.state = DeviceState::Unenrolled;
                        stored.removed = true;
                    } else if stored.state == DeviceState::Unenrolling {
                        stored.state = stored.before_unenroll();
                    }
                }
            }
            if stored.removed {
                let device = stored.clone();
                let reply = self
                    .apple_mdm(replica, &device, RESULT_CONTENT_TYPE, message)
                    .await?;
                expect_raw(&reply, "apple-check-in")?;
                self.coverage.insert("apple-unenrolled");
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
        actor: Actor,
        replica: usize,
        tenant: usize,
        device: usize,
        kind: AppleActionKind,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.apple_tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let Some(index) = self.apple_device(tenant, device) else {
            return Ok(Outcome::Skipped);
        };
        let model = self.apple.devices(tenant)[index].clone();
        let Some(device_id) = model.id.clone() else {
            return Ok(Outcome::Skipped);
        };
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(Outcome::Skipped);
        };
        let allowed = self.role_of(actor, tenant) == Some(Role::Administrator);
        let id = self.tenants[tenant].id.clone();
        let reply = self
            .call(
                replica,
                Method::POST,
                &format!("/api/v1/tenants/{id}/devices/{device_id}/actions"),
                Auth::Bearer(&credential),
                Some(json!({ "type": kind.name() })),
            )
            .await?;
        if !allowed {
            crate::world::expect_denied(&reply, "effective-access")?;
            return Ok(Outcome::Applied);
        }
        let code = reply.body.get("code").and_then(Value::as_str);
        let expected = if model.pending(kind) {
            Some("action-pending")
        } else if !model.available(kind) {
            Some("action-unsupported")
        } else {
            None
        };
        if let Some(expected) = expected {
            if reply.status != 409 || code != Some(expected) {
                return Err(failure(
                    "apple-actions",
                    format!(
                        "queueing {} on a {:?} device (supervised {:?}) expected 409 {expected}, got {} {}",
                        kind.name(),
                        model.state,
                        model.supervised,
                        reply.status,
                        reply.body
                    ),
                ));
            }
            self.coverage.insert("apple-action-refused");
            return Ok(Outcome::Applied);
        }
        if !(200..300).contains(&reply.status) {
            return Err(failure(
                "apple-actions",
                format!(
                    "queueing {} on a {:?} device (supervised {:?}) returned {} {}",
                    kind.name(),
                    model.state,
                    model.supervised,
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
            .ok_or_else(|| failure("apple-actions", format!("no action ID in {}", reply.body)))?;
        let stored = self.apple_device_mut(tenant, index);
        stored.actions.push(ActionModel {
            id: action_id,
            kind,
            pending: true,
        });
        if kind == AppleActionKind::Unenroll {
            stored.state = DeviceState::Unenrolling;
        }
        self.coverage.insert("apple-action-queued");
        Ok(Outcome::Applied)
    }

    /// `actor` cancels the device's oldest pending action. Only one the
    /// server hasn't delivered may be cancelled; the server's own record says
    /// which, so an undelivered action is expected to cancel.
    async fn apple_cancel(
        &mut self,
        actor: Actor,
        replica: usize,
        tenant: usize,
        device: usize,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.apple_tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let Some(index) = self.apple_device(tenant, device) else {
            return Ok(Outcome::Skipped);
        };
        let model = self.apple.devices(tenant)[index].clone();
        let (Some(device_id), Some(action)) = (
            model.id.clone(),
            model.actions.iter().find(|action| action.pending).cloned(),
        ) else {
            return Ok(Outcome::Skipped);
        };
        let Some(credential) = self.first_credential(actor).cloned() else {
            return Ok(Outcome::Skipped);
        };
        let allowed = self.role_of(actor, tenant) == Some(Role::Administrator);
        let id = self.tenants[tenant].id.clone();
        let path = format!(
            "/api/v1/tenants/{id}/devices/{device_id}/actions/{}",
            action.id
        );
        let before = if allowed {
            let read = self
                .call(replica, Method::GET, &path, Auth::Bearer(&credential), None)
                .await?;
            expect(&read, "apple-actions", |status| status == 200)?;
            Some(read.body)
        } else {
            None
        };
        let reply = self
            .call(
                replica,
                Method::DELETE,
                &path,
                Auth::Bearer(&credential),
                None,
            )
            .await?;
        let Some(before) = before else {
            crate::world::expect_denied(&reply, "effective-access")?;
            return Ok(Outcome::Applied);
        };
        let finished = ["completed_at", "failed_at", "cancelled_at"]
            .iter()
            .any(|field| before.get(*field).is_some_and(|at| !at.is_null()));
        let delivered = before.get("delivered_at").is_some_and(|at| !at.is_null());
        if finished {
            if (200..300).contains(&reply.status) {
                return Err(failure(
                    "apple-actions",
                    format!(
                        "a finished {} action was cancelled: {}",
                        action.kind.name(),
                        reply.body
                    ),
                ));
            }
            self.coverage.insert("apple-cancel-refused");
            return Ok(Outcome::Applied);
        }
        if !(200..300).contains(&reply.status) {
            return Err(failure(
                "apple-actions",
                format!(
                    "cancelling an unfinished {} action returned {} {}",
                    action.kind.name(),
                    reply.status,
                    reply.body
                ),
            ));
        }
        let stored = self.apple_device_mut(tenant, index);
        if let Some(model) = stored
            .actions
            .iter_mut()
            .find(|model| model.id == action.id)
        {
            model.pending = false;
        }
        if action.kind.terminating() && stored.state == DeviceState::Unenrolling {
            stored.state = stored.before_unenroll();
        }
        self.coverage.insert("apple-action-cancelled");
        if delivered {
            self.coverage.insert("apple-delivered-cancelled");
        }
        Ok(Outcome::Applied)
    }

    /// The device removes its profile and checks out. The server retires its
    /// certificate, so nothing it signs works again.
    async fn apple_check_out(
        &mut self,
        replica: usize,
        tenant: usize,
        device: usize,
    ) -> Result<Outcome, Failure> {
        let Some(tenant) = self.apple_tenant(tenant) else {
            return Ok(Outcome::Skipped);
        };
        let Some(index) = self.apple_device(tenant, device) else {
            return Ok(Outcome::Skipped);
        };
        let device = self.apple.devices(tenant)[index].clone();
        if device.id.is_none() {
            return Ok(Outcome::Skipped);
        }
        let reply = self
            .apple_checkin(
                replica,
                &device,
                "CheckOut",
                vec![("Topic", text(APPLE_TOPIC))],
            )
            .await?;
        if device.checked_out {
            if (200..300).contains(&reply.status) {
                return Err(failure(
                    "retired-device",
                    format!(
                        "a checked-out device checked out again: {}",
                        reply.describe()
                    ),
                ));
            }
            self.coverage.insert("apple-checked-out-refused");
            return Ok(Outcome::Applied);
        }
        expect_raw(&reply, "apple-check-in")?;
        let stored = self.apple_device_mut(tenant, index);
        complete_syncs(stored);
        stored.state = DeviceState::Unenrolled;
        stored.removed = true;
        stored.checked_out = true;
        self.coverage.insert("apple-checked-out");
        Ok(Outcome::Applied)
    }
}

/// Any message from a device the server holds completes its pending syncs.
fn complete_syncs(device: &mut AppleDevice) {
    for action in &mut device.actions {
        if action.kind == AppleActionKind::Sync {
            action.pending = false;
        }
    }
}

fn expect_raw(reply: &Raw, property: &'static str) -> Result<(), Failure> {
    if reply.status == 200 {
        Ok(())
    } else {
        Err(failure(property, format!("status {}", reply.describe())))
    }
}

/// Adds this module's part of a generated configuration.
pub(crate) fn extend_config(_world: &World, _tenant: &str, extras: &Extras, config: &mut Value) {
    if extras.apple {
        config["tenant"]["apple"] = json!({ "enrollment": {} });
    }
}

impl World {
    /// Every 15 virtual minutes, including while healing: each Apple device the
    /// server holds in a live tenant checks in once and acknowledges whatever
    /// it receives, as a real device does when it's woken or on its own timer.
    pub(crate) async fn apple_tick(&mut self) -> Result<(), Failure> {
        let mut due = Vec::new();
        for (&tenant, devices) in &self.apple.devices {
            if !self.tenants[tenant].live() {
                continue;
            }
            for (index, device) in devices.iter().enumerate() {
                if device.id.is_some()
                    && !device.removed
                    && matches!(
                        device.state,
                        DeviceState::Enrolling | DeviceState::Enrolled | DeviceState::Unenrolling
                    )
                {
                    due.push((tenant, index));
                }
            }
        }
        for (turn, (tenant, index)) in due.into_iter().enumerate() {
            let replica = (self.steps + turn) % self.replicas.len();
            self.apple_session(replica, tenant, index, Answer::Acknowledged)
                .await?;
        }
        Ok(())
    }
}
