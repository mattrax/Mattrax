//! Apple devices at the protocol level: the profile download, the Profile
//! Service, SCEP and MDM check-ins, driven by a fake device that signs every
//! request with the identity certificate SCEP issued it. The server wakes
//! devices through a fake APNs that records every push per device token.

#![expect(
    clippy::disallowed_types,
    reason = "the APNs fake's lock guards plain data and is never held across an await"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, OnceLock};

use apple_certs::{Certificate, PrivateKey};
use base64::Engine as _;
use bytes::Bytes;
use http::{HeaderMap, Method, StatusCode};
use mttx_api_backend::state::ApiState;
use mttx_domain::{Clock, EntropyRng, Timestamp};
use mttx_egress::{Egress, Policy, Request, Response, SendFuture};

use crate::infra::ctx::Ctx;
use crate::reply::Failure;
use crate::seams::source::SimEntropy;
use crate::seams::util::lock;

mod commands;
mod device;

pub(crate) use device::{due, reachable};
mod enrollment;
mod generate;
mod profiles;
mod session;
mod transport;

pub(crate) use generate::{generate, generate_extras};

/// The topic in the APNs certificate every tenant gets.
pub(super) const APPLE_TOPIC: &str = "com.apple.mgmt.sim";

/// The host of `Settings::apns_url`.
pub(super) const APNS_HOST: &str = "api.push.apple.com";

pub(super) const MDM_PATH: &str = "/mdm/apple/mdm";

pub(super) const CHECKIN_CONTENT_TYPE: &str = "application/x-apple-aspen-mdm-checkin";

pub(super) const RESULT_CONTENT_TYPE: &str = "application/xml";

/// 2025-12-31T00:00:00Z: a day before every world's clock starts.
pub(super) const MAKER_VALID_FROM: i64 = 1_767_139_200;

/// Twenty years: longer than any trial runs, healing included.
pub(super) const LONG_LIFETIME: i64 = 20 * 365 * 86_400;

/// The sweep re-pushes a device with a due command every 15 minutes, and runs
/// every minute.
pub(crate) const REPUSH_SECONDS: i64 = 16 * 60;

/// The most commands one check-in answers before the device stops.
pub(super) const SESSION_LIMIT: usize = 12;

pub(super) fn unix(at: Timestamp) -> i64 {
    at.to_offset_date_time().unix_timestamp()
}

/// What every simulated device's maker built in, and the APNs key every
/// tenant's certificate uses. Generated once from a fixed seed, so every
/// process builds the same keys.
pub(super) struct Maker {
    /// Stands in for Apple's iPhone Device CA. Every replica trusts it.
    pub(super) ca: Certificate,
    pub(super) ca_key: PrivateKey,
    /// The key behind every device's built-in identity certificate.
    pub(super) identity_key: PrivateKey,
    pub(super) apns_key: PrivateKey,
}

pub(super) fn maker() -> &'static Maker {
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
