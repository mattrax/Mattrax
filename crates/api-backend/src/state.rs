//! Shared server state.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use mttx_api::{LoginMode, Registration};
use mttx_depot::Depot;
use mttx_domain::{
    Clock, Entropy, Identifier, Sha256, SystemClock, SystemEntropy, TenantId, Timestamp,
};
use mttx_egress::Egress;
use mttx_storage::Storage;

use crate::apple_pki::ApplePki;
use crate::config_cache::ConfigCache;
use crate::crypto::SecretCrypto;
use crate::mail::{self, Mailer};
use crate::management_key::ManagementKey;
use crate::oidc::OidcVerifier;
use crate::settings::Settings;

/// Runs background work that a response started.
///
/// Production spawns it on the server's runtime. The test world queues it and
/// drains the queue at step boundaries.
pub trait Spawner: Send + Sync + 'static {
    fn spawn(&self, task: Pin<Box<dyn Future<Output = ()> + Send + 'static>>);
}

/// Spawns on the server's Tokio runtime.
#[derive(Clone, Copy, Debug, Default)]
pub struct TokioSpawner;

impl Spawner for TokioSpawner {
    #[expect(
        clippy::disallowed_methods,
        reason = "this is the production implementation of ApiState::spawn"
    )]
    fn spawn(&self, task: Pin<Box<dyn Future<Output = ()> + Send + 'static>>) {
        let _handle = tokio::spawn(task);
    }
}

/// The injectable sources of time, randomness, outbound HTTP and background work.
#[derive(Clone)]
pub struct Seams {
    pub clock: Arc<dyn Clock>,
    pub entropy: Arc<dyn Entropy>,
    pub egress: Arc<dyn Egress>,
    pub spawner: Arc<dyn Spawner>,
}

impl Seams {
    /// The wall clock, the OS random number generator and the Tokio runtime.
    pub fn production(egress: Arc<dyn Egress>) -> Self {
        Self {
            clock: Arc::new(SystemClock),
            entropy: Arc::new(SystemEntropy),
            egress,
            spawner: Arc::new(TokioSpawner),
        }
    }
}

/// Everything a handler needs.
pub struct ApiState {
    pub settings: Settings,
    pub storage: Arc<dyn Storage>,
    pub depot: Arc<dyn Depot>,
    pub clock: Arc<dyn Clock>,
    pub entropy: Arc<dyn Entropy>,
    pub egress: Arc<dyn Egress>,
    spawner: Arc<dyn Spawner>,
    pub crypto: SecretCrypto,
    pub mailer: Option<Arc<dyn Mailer>>,
    public_url: String,
    pub admin_token: Option<String>,
    pub registration: Registration,
    pub oidc: OidcVerifier,
    pub management_key: ManagementKey,
    pub apple_pki: ApplePki,
    pub configs: ConfigCache,
    pub services_url: String,
    pub apns_url: String,
    pub mdm: MdmConfig,
    /// Mattrax Cloud mode, enabled by `MATTRAX_CLOUD_PLATFORM_KEY`.
    pub cloud: Option<Arc<crate::cloud::Cloud>>,
    /// Amazon SES, which Mattrax Cloud sends tenant email through directly.
    pub ses: Option<mttx_aws::Ses>,
}

/// Device-management timings.
#[derive(Clone, Debug)]
pub struct MdmConfig {
    /// How long enrollment tokens and sessions live.
    pub enrollment_ttl_minutes: i64,
    /// How long after destructive work-profile unenroll a device becomes
    /// `unenroll_unconfirmed`.
    pub unenroll_unconfirmed_hours: i64,
}

impl Default for MdmConfig {
    fn default() -> Self {
        Self {
            enrollment_ttl_minutes: 15,
            unenroll_unconfirmed_hours: 72,
        }
    }
}

impl ApiState {
    /// Builds the state from settings, storage, the depot and the seams.
    pub fn new(
        settings: &Settings,
        storage: Arc<dyn Storage>,
        depot: Arc<dyn Depot>,
        crypto: SecretCrypto,
        seams: Seams,
    ) -> Result<Arc<Self>, String> {
        let mailer = mail::from_settings(settings, Arc::clone(&seams.clock))
            .map_err(|error| error.to_string())?;
        let registration = match settings
            .registration
            .as_deref()
            .unwrap_or("disabled")
            .to_ascii_lowercase()
            .as_str()
        {
            "disabled" => Registration::Disabled,
            "admin" => {
                if settings.admin_token.is_none() {
                    return Err(
                        "MATTRAX_REGISTRATION=admin requires MATTRAX_ADMIN_TOKEN".to_owned()
                    );
                }
                Registration::Admin
            }
            "open" => {
                if mailer.is_none() {
                    return Err(
                        "MATTRAX_REGISTRATION=open requires email login (MATTRAX_SMTP_URL)"
                            .to_owned(),
                    );
                }
                Registration::Open
            }
            other => {
                return Err(format!(
                    "MATTRAX_REGISTRATION must be disabled, admin or open, found '{other}'"
                ));
            }
        };
        let cloud =
            crate::cloud::Cloud::from_key(settings.cloud_platform_key.as_deref())?.map(Arc::new);
        let ses = if cloud.is_some() {
            let region = settings.aws_region.as_deref().ok_or_else(|| {
                "AWS_REGION is required with MATTRAX_CLOUD_PLATFORM_KEY to send email through SES"
                    .to_owned()
            })?;
            Some(cloud_ses(region)?)
        } else {
            None
        };
        let management_key = ManagementKey::new(
            Arc::clone(&depot),
            crypto.clone(),
            Arc::clone(&seams.clock),
            Arc::clone(&seams.entropy),
        );
        let apple_pki = ApplePki::new(
            Arc::clone(&storage),
            Arc::clone(&depot),
            crypto.clone(),
            Arc::clone(&seams.clock),
            Arc::clone(&seams.entropy),
        );
        let oidc = OidcVerifier::new(Arc::clone(&seams.clock), Arc::clone(&seams.egress));
        Ok(Arc::new(Self {
            settings: settings.clone(),
            storage,
            depot,
            clock: Arc::clone(&seams.clock),
            entropy: seams.entropy,
            egress: seams.egress,
            spawner: seams.spawner,
            crypto,
            mailer,
            public_url: settings.public_url.clone(),
            admin_token: settings.admin_token.clone(),
            registration,
            oidc,
            management_key,
            apple_pki,
            configs: ConfigCache::new(),
            services_url: settings.services_url.clone(),
            apns_url: settings.apns_url.clone(),
            mdm: MdmConfig::default(),
            cloud,
            ses,
        }))
    }

    /// Accept Apple device identities issued by `ca` as well as Apple's, so
    /// tests can enroll simulated devices. The server never calls this.
    pub fn trust_apple_device_identity_ca(
        state: &mut Arc<Self>,
        ca: apple_certs::Certificate,
    ) -> Result<(), String> {
        let inner =
            Arc::get_mut(state).ok_or_else(|| "server state is already shared".to_owned())?;
        inner.apple_pki.trust_device_identity_ca(ca);
        Ok(())
    }

    /// The current time from the injected clock.
    pub fn now(&self) -> Timestamp {
        self.clock.now()
    }

    /// A new typed identifier from the injected clock and entropy.
    pub fn new_id<T: Identifier>(&self) -> T {
        T::generate(&*self.clock, &*self.entropy)
    }

    /// Runs `task` in the background after the current request, through the
    /// injected spawner.
    pub fn spawn<F>(&self, task: F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.spawner.spawn(Box::pin(task));
    }

    /// Whether email sign-in is available.
    pub fn login_mode(&self) -> LoginMode {
        if self.mailer.is_some() {
            LoginMode::Email
        } else {
            LoginMode::TokenOnly
        }
    }

    /// The server's public origin, the only base for signed and absolute URLs.
    pub fn base_url(&self) -> &str {
        &self.public_url
    }
}

/// Storage key for a resolved config blob.
pub fn config_key(tenant: &TenantId, sha: &Sha256) -> String {
    format!("tenants/{tenant}/configs/sha256/{}.json", sha.as_hex())
}

/// Storage key for an uploaded file.
pub fn file_key(tenant: &TenantId, sha: &Sha256) -> String {
    format!("tenants/{tenant}/files/sha256/{}", sha.as_hex())
}

/// SES in `region` with credentials from the environment or the EC2 instance role.
fn cloud_ses(region: &str) -> Result<mttx_aws::Ses, String> {
    let credentials =
        mttx_aws::CredentialsProvider::from_env().map_err(|error| error.to_string())?;
    mttx_aws::Ses::new(region, credentials)
        .map_err(|error| format!("could not build the SES client: {error}"))
}
