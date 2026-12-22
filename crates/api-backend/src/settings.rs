//! Server settings, read once from environment variables.
//!
//! This is the only place the server reads its environment. Everything else
//! takes a `Settings` value, so a test can build one without touching the
//! process environment.

use std::path::{Path, PathBuf};

use base64::Engine as _;
use mttx_domain::{Entropy, SystemEntropy};

/// Every server setting. See `.env.example` and `docs/self-hosting.md`.
#[derive(Clone, Debug)]
pub struct Settings {
    pub listen_addr: String,
    /// The one public origin of the server, without a trailing slash.
    pub public_url: String,
    pub data_dir: PathBuf,
    pub database_url: String,
    pub storage_url: String,
    pub restart_state_dir: PathBuf,
    /// Base64 of 32 bytes, read from `@/path` when the value starts with `@`.
    pub secret_key: Option<String>,
    pub services_url: String,
    pub apns_url: String,
    /// DNS-over-HTTPS endpoint used to verify `_mattrax.<domain>` TXT records.
    pub dns_url: String,
    pub cloud_platform_key: Option<String>,
    pub aws_region: Option<String>,
    /// Display name of the server's sign-in provider, `MATTRAX_SSO_NAME`.
    pub sso_name: Option<String>,
    /// SAML metadata URL of the server's provider, `MATTRAX_SSO_SAML_METADATA_URL`.
    pub sso_saml_metadata_url: Option<String>,
    /// SAML metadata XML of the server's provider, `MATTRAX_SSO_SAML_METADATA` (or `@/path`).
    pub sso_saml_metadata: Option<String>,
    /// OIDC issuer of the server's provider, `MATTRAX_SSO_OIDC_ISSUER`.
    pub sso_oidc_issuer: Option<String>,
    /// OIDC client ID of the server's provider, `MATTRAX_SSO_OIDC_CLIENT_ID`.
    pub sso_oidc_client_id: Option<String>,
    /// OIDC client secret of the server's provider, `MATTRAX_SSO_OIDC_CLIENT_SECRET` (or `@/path`).
    pub sso_oidc_client_secret: Option<String>,
    /// Extra authorization parameters as a query string, `MATTRAX_SSO_OIDC_AUTHORIZATION_PARAMS`.
    pub sso_oidc_authorization_params: Option<String>,
    /// How long a session through the server's provider lasts without a fresh check, `MATTRAX_SSO_MAX_SESSION_AGE`.
    pub sso_max_session_age: Option<String>,
    /// Who may use `/login` and create tenants, `MATTRAX_LOGIN_CLAIM`: `name=value`, `email=…` or `email_domain=…`.
    pub login_claim: Option<String>,
}

/// The error for a setting that is missing or invalid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsError(pub String);

impl std::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SettingsError {}

impl Settings {
    /// Reads the settings from the environment.
    ///
    /// `default_data_dir` is the debug-build data directory; release builds use
    /// `/opt/mattrax`. `MATTRAX_PUBLIC_URL` is required in release builds.
    #[expect(
        clippy::disallowed_methods,
        reason = "the settings loader is the one place the server reads its environment"
    )]
    pub fn from_env(debug_data_dir: &Path) -> Result<Self, SettingsError> {
        let debug = cfg!(debug_assertions);
        let var = |name: &str| {
            std::env::var(name)
                .ok()
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        let file_or_value = |name: &str| -> Result<Option<String>, SettingsError> {
            match var(name) {
                Some(value) => match value.strip_prefix('@') {
                    Some(path) => std::fs::read_to_string(path)
                        .map(|contents| Some(contents.trim().to_owned()))
                        .map_err(|error| {
                            SettingsError(format!("{name} could not read '{path}': {error}"))
                        }),
                    None => Ok(Some(value)),
                },
                None => Ok(None),
            }
        };

        let data_dir = var("MATTRAX_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                if debug {
                    debug_data_dir.to_path_buf()
                } else {
                    PathBuf::from("/opt/mattrax")
                }
            });

        let public_url = match var("MATTRAX_PUBLIC_URL") {
            Some(url) => url,
            None if debug => "http://localhost:9005".to_owned(),
            None => {
                return Err(SettingsError(
                    "MATTRAX_PUBLIC_URL is required: set it to the server's public https origin"
                        .to_owned(),
                ));
            }
        };
        let public_url = parse_origin(&public_url)?;

        let secret_key = match file_or_value("MATTRAX_SECRET_KEY")? {
            Some(key) => Some(key),
            None if debug => Some(development_secret_key(&data_dir)?),
            None => {
                return Err(SettingsError(
                    "MATTRAX_SECRET_KEY is required outside debug builds".to_owned(),
                ));
            }
        };

        Ok(Self {
            listen_addr: var("MATTRAX_LISTEN_ADDR").unwrap_or_else(|| "0.0.0.0:9005".to_owned()),
            public_url,
            database_url: var("MATTRAX_DATABASE_URL")
                .unwrap_or_else(|| format!("sqlite://{}/mattrax.db", data_dir.display())),
            storage_url: var("MATTRAX_STORAGE_URL")
                .unwrap_or_else(|| format!("fs://{}/storage", data_dir.display())),
            restart_state_dir: var("MATTRAX_RESTART_STATE_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| data_dir.join("run")),
            data_dir,
            secret_key,
            services_url: var("MATTRAX_SERVICES_URL")
                .unwrap_or_else(|| "https://mattrax.app".to_owned())
                .trim_end_matches('/')
                .to_owned(),
            apns_url: var("MATTRAX_APNS_URL")
                .unwrap_or_else(|| "https://api.push.apple.com".to_owned())
                .trim_end_matches('/')
                .to_owned(),
            dns_url: var("MATTRAX_DNS_URL")
                .unwrap_or_else(|| "https://cloudflare-dns.com/dns-query".to_owned()),
            cloud_platform_key: file_or_value("MATTRAX_CLOUD_PLATFORM_KEY")?,
            aws_region: var("AWS_REGION").or_else(|| var("AWS_DEFAULT_REGION")),
            sso_name: var("MATTRAX_SSO_NAME"),
            sso_saml_metadata_url: var("MATTRAX_SSO_SAML_METADATA_URL"),
            sso_saml_metadata: file_or_value("MATTRAX_SSO_SAML_METADATA")?,
            sso_oidc_issuer: var("MATTRAX_SSO_OIDC_ISSUER"),
            sso_oidc_client_id: var("MATTRAX_SSO_OIDC_CLIENT_ID"),
            sso_oidc_client_secret: file_or_value("MATTRAX_SSO_OIDC_CLIENT_SECRET")?,
            sso_oidc_authorization_params: var("MATTRAX_SSO_OIDC_AUTHORIZATION_PARAMS"),
            sso_max_session_age: var("MATTRAX_SSO_MAX_SESSION_AGE"),
            login_claim: var("MATTRAX_LOGIN_CLAIM"),
        })
    }

    /// Settings for tests and embedding: no environment reads, and the public
    /// origin given by the caller.
    pub fn for_tests(public_url: &str) -> Self {
        Self {
            listen_addr: "127.0.0.1:0".to_owned(),
            public_url: parse_origin(public_url).unwrap_or_else(|_| public_url.to_owned()),
            data_dir: PathBuf::from("data"),
            database_url: "sqlite::memory:".to_owned(),
            storage_url: "memory://".to_owned(),
            restart_state_dir: PathBuf::from("run"),
            secret_key: None,
            services_url: "https://mattrax.app".to_owned(),
            apns_url: "https://api.push.apple.com".to_owned(),
            dns_url: "https://cloudflare-dns.com/dns-query".to_owned(),
            cloud_platform_key: None,
            aws_region: None,
            sso_name: None,
            sso_saml_metadata_url: None,
            sso_saml_metadata: None,
            sso_oidc_issuer: None,
            sso_oidc_client_id: None,
            sso_oidc_client_secret: None,
            sso_oidc_authorization_params: None,
            sso_max_session_age: None,
            login_claim: None,
        }
    }
}

/// The development secret key in `<data-dir>/secret.key`, generated on first
/// use. Debug builds only.
#[expect(
    clippy::disallowed_methods,
    reason = "the settings loader is the one place the server reads its environment and data directory"
)]
fn development_secret_key(data_dir: &Path) -> Result<String, SettingsError> {
    let path = data_dir.join("secret.key");
    if path.exists() {
        return std::fs::read_to_string(&path)
            .map(|text| text.trim().to_owned())
            .map_err(|error| {
                SettingsError(format!("could not read '{}': {error}", path.display()))
            });
    }
    std::fs::create_dir_all(data_dir).map_err(|error| {
        SettingsError(format!(
            "could not create '{}': {error}",
            data_dir.display()
        ))
    })?;
    let mut key = [0u8; 32];
    SystemEntropy.fill_bytes(&mut key);
    let encoded = base64::engine::general_purpose::STANDARD.encode(key);
    std::fs::write(&path, &encoded)
        .map_err(|error| SettingsError(format!("could not write '{}': {error}", path.display())))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(encoded)
}

/// Parses `MATTRAX_PUBLIC_URL` into its origin: https (or http for loopback),
/// no path, query or trailing slash.
pub fn parse_origin(value: &str) -> Result<String, SettingsError> {
    let url = url::Url::parse(value.trim())
        .map_err(|error| SettingsError(format!("MATTRAX_PUBLIC_URL is not a URL: {error}")))?;
    let host = url.host_str().unwrap_or_default();
    let loopback = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
    if url.scheme() != "https" && !(url.scheme() == "http" && loopback) {
        return Err(SettingsError(
            "MATTRAX_PUBLIC_URL must be an https origin (http is only allowed for localhost)"
                .to_owned(),
        ));
    }
    let has_path = !matches!(url.path(), "" | "/");
    if has_path || url.query().is_some() || url.fragment().is_some() {
        return Err(SettingsError(
            "MATTRAX_PUBLIC_URL must be an origin without a path, query or fragment".to_owned(),
        ));
    }
    Ok(url.origin().ascii_serialization())
}
