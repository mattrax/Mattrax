//! Shared server state and environment configuration.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use mttx_api::{LoginMode, Registration};
use mttx_depot::Depot;
use mttx_domain::{Sha256, TenantId};
use mttx_storage::Storage;

use crate::crypto::SecretCrypto;
use crate::login::RateLimiter;
use crate::mail::{self, Mailer};
use crate::oidc::OidcVerifier;

/// Everything a handler needs.
pub struct ApiState {
    pub storage: Arc<dyn Storage>,
    pub depot: Arc<dyn Depot>,
    pub crypto: SecretCrypto,
    pub mailer: Option<Arc<dyn Mailer>>,
    pub public_url: Option<String>,
    pub admin_token: Option<String>,
    pub registration: Registration,
    pub limits: RateLimiter,
    pub oidc: OidcVerifier,
}

impl ApiState {
    /// Build the state from the process environment.
    pub fn from_env(
        storage: Arc<dyn Storage>,
        depot: Arc<dyn Depot>,
        data_dir: &Path,
    ) -> Result<Arc<Self>, String> {
        let crypto = SecretCrypto::from_env(data_dir).map_err(|error| error.to_string())?;
        let mailer = mail::from_env().map_err(|error| error.to_string())?;
        let public_url =
            env_trimmed("MATTRAX_PUBLIC_URL").map(|url| url.trim_end_matches('/').to_owned());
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

        Ok(Arc::new(Self {
            storage,
            depot,
            crypto,
            mailer,
            public_url,
            admin_token,
            registration,
            limits: RateLimiter::new(),
            oidc: OidcVerifier::new(),
        }))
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
        Arc::new(Self {
            storage,
            depot,
            crypto,
            mailer,
            public_url,
            admin_token,
            registration,
            limits: RateLimiter::new(),
            oidc: OidcVerifier::new(),
        })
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

fn env_trimmed(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}
