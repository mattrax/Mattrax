//! Shared server state and environment configuration.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use mttx_api::{LoginMode, Registration};
use mttx_depot::Depot;
use mttx_domain::{Clock, Sha256, TenantId, Timestamp};
use mttx_storage::Storage;

use crate::apple_pki::ApplePki;
use crate::crypto::SecretCrypto;
use crate::http_util::env_trimmed;
use crate::login::RateLimiter;
use crate::mail::{self, Mailer};
use crate::management_key::ManagementKey;
use crate::oidc::OidcVerifier;

/// Everything a handler needs.
pub struct ApiState {
    pub storage: Arc<dyn Storage>,
    pub depot: Arc<dyn Depot>,
    pub clock: Arc<dyn Clock>,
    pub crypto: SecretCrypto,
    pub mailer: Option<Arc<dyn Mailer>>,
    pub public_url: Option<String>,
    pub admin_token: Option<String>,
    pub registration: Registration,
    pub limits: RateLimiter,
    pub oidc: OidcVerifier,
    pub oauth: crate::oauth::OAuthService,
    pub management_key: ManagementKey,
    pub apple_pki: ApplePki,
    pub services_url: String,
    pub apns_url: String,
    pub mdm: MdmConfig,
    /// Mattrax Cloud mode, enabled by `MATTRAX_CLOUD_PLATFORM_KEY`.
    pub cloud: Option<Arc<crate::cloud::Cloud>>,
    /// Amazon SES, which Mattrax Cloud sends tenant email through directly.
    pub ses: Option<mttx_aws::Ses>,
}

/// Public configuration for Android device management.
#[derive(Clone, Debug)]
pub struct MdmConfig {
    /// Public HTTPS origin of the Mattrax server.
    pub server_url: String,
    /// How long enrollment tokens and sessions live.
    pub enrollment_ttl_minutes: i64,
    /// How long after destructive work-profile unenroll a device becomes
    /// `unenroll_unconfirmed`.
    pub unenroll_unconfirmed_hours: i64,
}

impl MdmConfig {
    pub fn from_env(public_url: Option<&str>) -> Self {
        Self {
            server_url: public_url
                .unwrap_or("http://localhost:9005")
                .trim_end_matches('/')
                .to_owned(),
            enrollment_ttl_minutes: 15,
            unenroll_unconfirmed_hours: 72,
        }
    }

    pub fn default_for_tests(public_url: Option<&str>) -> Self {
        Self::from_env(public_url)
    }
}

impl ApiState {
    pub fn from_env(
        storage: Arc<dyn Storage>,
        depot: Arc<dyn Depot>,
        data_dir: &Path,
    ) -> Result<Arc<Self>, String> {
        let crypto = SecretCrypto::from_env(data_dir).map_err(|error| error.to_string())?;
        let mailer = mail::from_env().map_err(|error| error.to_string())?;
        let public_url =
            env_trimmed("MATTRAX_PUBLIC_URL").map(|url| url.trim_end_matches('/').to_owned());
        let public_url_ref_for_mdm = public_url.clone();
        let admin_token = env_trimmed("MATTRAX_ADMIN_TOKEN");

        let registration = match env_trimmed("MATTRAX_REGISTRATION")
            .unwrap_or_else(|| "disabled".to_owned())
            .to_ascii_lowercase()
            .as_str()
        {
            "disabled" => Registration::Disabled,
            "admin" => {
                if admin_token.is_none() {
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

        let clock: Arc<dyn Clock> = Arc::new(mttx_domain::SystemClock);
        let management_key =
            ManagementKey::new(Arc::clone(&depot), crypto.clone(), Arc::clone(&clock));
        let apple_pki = ApplePki::new(
            Arc::clone(&storage),
            Arc::clone(&depot),
            crypto.clone(),
            Arc::clone(&clock),
        );
        let services_url = env_trimmed("MATTRAX_SERVICES_URL")
            .unwrap_or_else(|| "https://mattrax.app".to_owned())
            .trim_end_matches('/')
            .to_owned();
        let apns_url = env_trimmed("MATTRAX_APNS_URL")
            .unwrap_or_else(|| "https://api.push.apple.com".to_owned())
            .trim_end_matches('/')
            .to_owned();
        let cloud = crate::cloud::Cloud::from_env()?.map(Arc::new);
        if cloud.is_some() && public_url.is_none() {
            return Err(
                "MATTRAX_PUBLIC_URL is required with MATTRAX_CLOUD_PLATFORM_KEY".to_owned(),
            );
        }
        let ses = if cloud.is_some() {
            Some(cloud_ses()?)
        } else {
            None
        };
        Ok(Arc::new(Self {
            storage,
            depot,
            clock: Arc::clone(&clock),
            crypto,
            mailer,
            public_url,
            admin_token,
            registration,
            limits: RateLimiter::new(Arc::clone(&clock)),
            oidc: OidcVerifier::new(Arc::clone(&clock)),
            oauth: crate::oauth::OAuthService::from_env(),
            management_key,
            apple_pki,
            services_url,
            apns_url,
            mdm: MdmConfig::from_env(public_url_ref_for_mdm.as_deref()),
            cloud,
            ses,
        }))
    }

    /// Enable the Cloud platform key on a fresh state (for tests and embedding).
    pub fn configure_cloud(
        state: &mut Arc<Self>,
        key_base64: &str,
        key_id: &str,
    ) -> Result<(), String> {
        let cloud = crate::cloud::Cloud::from_pkcs8_base64(key_base64, key_id)?;
        let inner =
            Arc::get_mut(state).ok_or_else(|| "server state is already shared".to_owned())?;
        inner.cloud = Some(Arc::new(cloud));
        Ok(())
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

    /// Send tenant email through `ses` instead of Services (for tests and embedding).
    pub fn configure_ses(state: &mut Arc<Self>, ses: mttx_aws::Ses) -> Result<(), String> {
        let inner =
            Arc::get_mut(state).ok_or_else(|| "server state is already shared".to_owned())?;
        inner.ses = Some(ses);
        Ok(())
    }

    /// Build state for tests or embedding with explicit settings.
    pub fn new(
        storage: Arc<dyn Storage>,
        depot: Arc<dyn Depot>,
        crypto: SecretCrypto,
        mailer: Option<Arc<dyn Mailer>>,
        public_url: Option<String>,
        admin_token: Option<String>,
        registration: Registration,
    ) -> Arc<Self> {
        Self::new_with_urls(
            storage,
            depot,
            crypto,
            mailer,
            public_url,
            admin_token,
            registration,
            "https://mattrax.app".to_owned(),
            "https://api.push.apple.com".to_owned(),
        )
    }

    /// Build state for tests or embedding with explicit service URLs.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_urls(
        storage: Arc<dyn Storage>,
        depot: Arc<dyn Depot>,
        crypto: SecretCrypto,
        mailer: Option<Arc<dyn Mailer>>,
        public_url: Option<String>,
        admin_token: Option<String>,
        registration: Registration,
        services_url: String,
        apns_url: String,
    ) -> Arc<Self> {
        Self::new_with_clock(
            storage,
            depot,
            crypto,
            mailer,
            public_url,
            admin_token,
            registration,
            services_url,
            apns_url,
            Arc::new(mttx_domain::SystemClock),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_clock(
        storage: Arc<dyn Storage>,
        depot: Arc<dyn Depot>,
        crypto: SecretCrypto,
        mailer: Option<Arc<dyn Mailer>>,
        public_url: Option<String>,
        admin_token: Option<String>,
        registration: Registration,
        services_url: String,
        apns_url: String,
        clock: Arc<dyn Clock>,
    ) -> Arc<Self> {
        let public_url_ref_for_mdm = public_url.clone();
        let management_key =
            ManagementKey::new(Arc::clone(&depot), crypto.clone(), Arc::clone(&clock));
        let apple_pki = ApplePki::new(
            Arc::clone(&storage),
            Arc::clone(&depot),
            crypto.clone(),
            Arc::clone(&clock),
        );
        Arc::new(Self {
            storage,
            depot,
            clock: Arc::clone(&clock),
            crypto,
            mailer,
            public_url,
            admin_token,
            registration,
            limits: RateLimiter::new(Arc::clone(&clock)),
            oidc: OidcVerifier::new(Arc::clone(&clock)),
            oauth: crate::oauth::OAuthService::from_env(),
            management_key,
            apple_pki,
            services_url: services_url.trim_end_matches('/').to_owned(),
            apns_url: apns_url.trim_end_matches('/').to_owned(),
            mdm: MdmConfig::default_for_tests(public_url_ref_for_mdm.as_deref()),
            cloud: None,
            ses: None,
        })
    }

    /// The current time from the injected clock.
    pub fn now(&self) -> Timestamp {
        self.clock.now()
    }

    /// Whether email sign-in is available.
    pub fn login_mode(&self) -> LoginMode {
        if self.mailer.is_some() {
            LoginMode::Email
        } else {
            LoginMode::TokenOnly
        }
    }

    /// The public base URL for signed links, from config or request headers.
    pub fn base_url(&self, headers: &http::HeaderMap) -> String {
        if let Some(url) = &self.public_url {
            return url.clone();
        }
        let host = headers
            .get(http::header::HOST)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("localhost:9005");
        format!("http://{host}")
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

pub const RATE_WINDOW: Duration = Duration::from_secs(60 * 60);

/// SES in `AWS_REGION` with credentials from the environment or the EC2 instance role.
fn cloud_ses() -> Result<mttx_aws::Ses, String> {
    let region = env_trimmed("AWS_REGION")
        .or_else(|| env_trimmed("AWS_DEFAULT_REGION"))
        .ok_or_else(|| {
            "AWS_REGION is required with MATTRAX_CLOUD_PLATFORM_KEY to send email through SES"
                .to_owned()
        })?;
    let credentials =
        mttx_aws::CredentialsProvider::from_env().map_err(|error| error.to_string())?;
    mttx_aws::Ses::new(&region, credentials)
        .map_err(|error| format!("could not build the SES client: {error}"))
}
