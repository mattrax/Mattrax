//! Server settings, read once from environment variables.
//!
//! This is the only place the server reads its environment. Everything else
//! takes a `Settings` value, so a test can build one without touching the
//! process environment.

use std::path::{Path, PathBuf};

use base64::Engine as _;
use mttx_domain::{Entropy, SystemEntropy};
#[cfg(unix)]
use sha2::{Digest as _, Sha256};

use crate::util::origin::OriginSettings;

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
    /// Mattrax Cloud Services, `None` with `MATTRAX_SERVICES=off`. Always `https://mattrax.app`, except
    /// in debug builds, where `MATTRAX_SERVICES_URL` overrides it, and in tests.
    pub services_url: Option<String>,
    pub apns_url: String,
    /// MATTRAX_UNSAFE_EGRESS=on, debug builds only: tenant identity providers may be reached over
    /// http and on private addresses, as a local Keycloak needs.
    pub unsafe_egress: bool,
    /// DNS-over-HTTPS endpoint used to verify `_mattrax.<domain>` TXT records.
    pub dns_url: String,
    /// `MATTRAX_ANALYTICS=on`: the web UI loads PostHog through the server's first-party proxy.
    pub analytics: bool,
    /// Who may create tenants, `MATTRAX_TENANT_CREATORS`, required: `secret:<sha256 hex>` setup secret hashes, `services`, `mattrax:email=`, `mattrax:email_domain=` and `mattrax:subject=` entries, comma-separated, or `none`.
    pub tenant_creators: Option<String>,
    /// `MATTRAX_MANAGEMENT_URL`: each tenant's default management origin, with `{tenant}` as the whole leftmost host label. `None`: tenants use `public_url`.
    pub management_url: Option<String>,
    /// `MATTRAX_DOMAIN_TARGET`, normalised: the hostname custom hostnames CNAME to. `None`: the host of `public_url`.
    pub domain_target: Option<String>,
    /// `MATTRAX_TRUSTED_DOMAINS`, normalised: domains whose `_mattrax.<domain>` record is not checked.
    pub trusted_domains: Vec<String>,
    /// `MATTRAX_TRUSTED_PROXIES` and `MATTRAX_CLIENT_LOCATION_HEADERS`: who the server believes about a request's origin.
    pub origin: OriginSettings,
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
            restart_state_dir: resolve_restart_state_dir(
                var("MATTRAX_RESTART_STATE_DIR").map(PathBuf::from),
                &data_dir,
                &std::env::temp_dir(),
            ),
            data_dir,
            secret_key,
            services_url: services_url(
                debug,
                on_off("MATTRAX_SERVICES", var("MATTRAX_SERVICES"), true)?,
                var("MATTRAX_SERVICES_URL"),
            )?,
            unsafe_egress: unsafe_egress(debug, var("MATTRAX_UNSAFE_EGRESS"))?,
            apns_url: var("MATTRAX_APNS_URL")
                .unwrap_or_else(|| "https://api.push.apple.com".to_owned())
                .trim_end_matches('/')
                .to_owned(),
            dns_url: var("MATTRAX_DNS_URL")
                .unwrap_or_else(|| "https://cloudflare-dns.com/dns-query".to_owned()),
            analytics: on_off("MATTRAX_ANALYTICS", var("MATTRAX_ANALYTICS"), false)?,
            tenant_creators: var("MATTRAX_TENANT_CREATORS"),
            management_url: var("MATTRAX_MANAGEMENT_URL")
                .map(|template| parse_management_template(&template))
                .transpose()?,
            domain_target: var("MATTRAX_DOMAIN_TARGET")
                .map(|target| {
                    mttx_config_schema::normalise_hostname(&target).ok_or_else(|| {
                        SettingsError(format!(
                            "MATTRAX_DOMAIN_TARGET must be a hostname, not '{target}'"
                        ))
                    })
                })
                .transpose()?,
            trusted_domains: parse_trusted_domains(var("MATTRAX_TRUSTED_DOMAINS").as_deref())?,
            origin: OriginSettings {
                trusted_proxies: parse_trusted_proxies(var("MATTRAX_TRUSTED_PROXIES").as_deref())?,
                location_headers: parse_client_location_headers(
                    var("MATTRAX_CLIENT_LOCATION_HEADERS").as_deref(),
                )?,
            },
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
            services_url: Some(DEFAULT_SERVICES_URL.to_owned()),
            apns_url: "https://api.push.apple.com".to_owned(),
            unsafe_egress: false,
            dns_url: "https://cloudflare-dns.com/dns-query".to_owned(),
            analytics: false,
            tenant_creators: None,
            management_url: None,
            domain_target: None,
            trusted_domains: Vec::new(),
            origin: OriginSettings::default(),
        }
    }
}

/// Mattrax Cloud Services, which every release build uses when Cloud Services is on.
pub const DEFAULT_SERVICES_URL: &str = "https://mattrax.app";

fn resolve_restart_state_dir(
    configured: Option<PathBuf>,
    data_dir: &Path,
    temp_dir: &Path,
) -> PathBuf {
    configured.unwrap_or_else(|| default_restart_state_dir(data_dir, temp_dir))
}

#[cfg(unix)]
const CONTROL_SOCKET_MAX_PATH: usize = if cfg!(target_os = "linux") { 107 } else { 103 };
#[cfg(unix)]
const CONTROL_SOCKET_PLACEHOLDER: &str = "s-0000000000000000.sock";

#[cfg(unix)]
fn control_socket_fits(state_dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt as _;
    state_dir
        .join(CONTROL_SOCKET_PLACEHOLDER)
        .as_os_str()
        .as_bytes()
        .len()
        <= CONTROL_SOCKET_MAX_PATH
}

#[cfg(unix)]
fn default_restart_state_dir(data_dir: &Path, temp_dir: &Path) -> PathBuf {
    use std::os::unix::ffi::OsStrExt as _;
    let default = data_dir.join("run");
    if control_socket_fits(&default) {
        return default;
    }
    let digest = Sha256::digest(data_dir.as_os_str().as_bytes());
    let suffix = hex::encode(&digest[..8]);
    temp_dir.join(format!("mattrax-{suffix}"))
}

#[cfg(not(unix))]
fn default_restart_state_dir(data_dir: &Path, _temp_dir: &Path) -> PathBuf {
    data_dir.join("run")
}

fn on_off(name: &str, value: Option<String>, default: bool) -> Result<bool, SettingsError> {
    match value.as_deref() {
        None => Ok(default),
        Some("on") => Ok(true),
        Some("off") => Ok(false),
        Some(other) => Err(SettingsError(format!(
            "{name} must be `on` or `off`, not '{other}'"
        ))),
    }
}

fn unsafe_egress(debug: bool, value: Option<String>) -> Result<bool, SettingsError> {
    match value {
        None => Ok(false),
        Some(_) if !debug => Err(SettingsError(
            "MATTRAX_UNSAFE_EGRESS is only read by debug builds; release builds always check outbound addresses".to_owned(),
        )),
        Some(value) => on_off("MATTRAX_UNSAFE_EGRESS", Some(value), false),
    }
}

/// Cloud Services' URL: `https://mattrax.app`, or `MATTRAX_SERVICES_URL` in a debug build.
fn services_url(
    debug: bool,
    on: bool,
    url: Option<String>,
) -> Result<Option<String>, SettingsError> {
    match url {
        Some(_) if !debug => Err(SettingsError(
            "MATTRAX_SERVICES_URL is only read by debug builds; release builds always use https://mattrax.app (set MATTRAX_SERVICES=off to turn Cloud Services off)".to_owned(),
        )),
        Some(url) => Ok(on.then(|| url.trim_end_matches('/').to_owned())),
        None => Ok(on.then(|| DEFAULT_SERVICES_URL.to_owned())),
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
    parse_named_origin("MATTRAX_PUBLIC_URL", value)
}

/// Parses an origin setting named `name`; see `parse_origin`.
fn parse_named_origin(name: &str, value: &str) -> Result<String, SettingsError> {
    let url = url::Url::parse(value.trim())
        .map_err(|error| SettingsError(format!("{name} is not a URL: {error}")))?;
    let host = url.host_str().unwrap_or_default();
    let loopback = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
    if url.scheme() != "https" && !(url.scheme() == "http" && loopback) {
        return Err(SettingsError(format!(
            "{name} must be an https origin (http is only allowed for localhost)"
        )));
    }
    let has_path = !matches!(url.path(), "" | "/");
    if has_path || url.query().is_some() || url.fragment().is_some() {
        return Err(SettingsError(format!(
            "{name} must be an origin without a path, query or fragment"
        )));
    }
    Ok(url.origin().ascii_serialization())
}

/// The placeholder a tenant's label replaces in `MATTRAX_MANAGEMENT_URL`.
pub const TENANT_PLACEHOLDER: &str = "{tenant}";

/// Validates `MATTRAX_MANAGEMENT_URL`, a template such as `https://{tenant}.manage.example.com`.
/// It must be an origin once the label is filled in, and `{tenant}` must appear exactly once,
/// as the whole leftmost host label. Returns the template without a trailing slash.
pub fn parse_management_template(value: &str) -> Result<String, SettingsError> {
    const NAME: &str = "MATTRAX_MANAGEMENT_URL";
    let template = value.trim().trim_end_matches('/').to_ascii_lowercase();
    let host = template
        .split_once("://")
        .map_or(template.as_str(), |(_, rest)| rest);
    if template.matches(TENANT_PLACEHOLDER).count() != 1
        || !host.starts_with(&format!("{TENANT_PLACEHOLDER}."))
    {
        return Err(SettingsError(format!(
            "{NAME} must contain {TENANT_PLACEHOLDER} exactly once, as the whole leftmost host label, such as https://{TENANT_PLACEHOLDER}.manage.example.com"
        )));
    }
    parse_named_origin(NAME, &template.replace(TENANT_PLACEHOLDER, "tenant"))?;
    Ok(template)
}

/// Parses `MATTRAX_TRUSTED_DOMAINS`: comma-separated hostnames, normalised.
pub fn parse_trusted_domains(value: Option<&str>) -> Result<Vec<String>, SettingsError> {
    value
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|domain| !domain.is_empty())
        .map(|domain| {
            mttx_config_schema::normalise_hostname(domain).ok_or_else(|| {
                SettingsError(format!(
                    "MATTRAX_TRUSTED_DOMAINS entries must be domains, not '{domain}'"
                ))
            })
        })
        .collect()
}

/// Parses `MATTRAX_TRUSTED_PROXIES`, see `origin::parse_trusted_proxies`.
fn parse_trusted_proxies(
    value: Option<&str>,
) -> Result<Vec<mttx_domain::audit::IpNet>, SettingsError> {
    crate::util::origin::parse_trusted_proxies(value.unwrap_or_default())
        .map_err(|error| SettingsError(format!("MATTRAX_TRUSTED_PROXIES {error}")))
}

/// Parses `MATTRAX_CLIENT_LOCATION_HEADERS`, see `origin::parse_location_headers`.
fn parse_client_location_headers(
    value: Option<&str>,
) -> Result<crate::util::origin::LocationHeaders, SettingsError> {
    match value {
        Some(value) => crate::util::origin::parse_location_headers(value)
            .map_err(|error| SettingsError(format!("MATTRAX_CLIENT_LOCATION_HEADERS {error}"))),
        None => Ok(crate::util::origin::LocationHeaders::default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_state_dir_preserves_explicit_and_short_defaults() {
        let data_dir = Path::new("/opt/mattrax");
        let temp_dir = Path::new("/tmp");
        assert_eq!(
            resolve_restart_state_dir(None, data_dir, temp_dir),
            data_dir.join("run")
        );
        let explicit = PathBuf::from(
            "/var/lib/mattrax/restart-state-explicitly-configured-with-a-long-path/run",
        );
        assert_eq!(
            resolve_restart_state_dir(Some(explicit.clone()), data_dir, temp_dir),
            explicit
        );
    }

    #[cfg(unix)]
    #[test]
    fn restart_state_dir_falls_back_to_temp_for_long_data_dirs() {
        use std::os::unix::ffi::OsStrExt as _;

        let data_dir = Path::new(
            "/private/var/folders/aa/bbbbbbbbbbbbbbbbbbbbbbbb/T/mattrax-feedback-long-data-directory/data",
        );
        let temp_dir = Path::new("/private/var/folders/aa/bbbbbbbbbbbbbbbbbbbbbbbb/T");
        assert!(!control_socket_fits(&data_dir.join("run")));
        let resolved = resolve_restart_state_dir(None, data_dir, temp_dir);
        assert!(resolved.starts_with(temp_dir));
        assert!(
            resolved
                .join(CONTROL_SOCKET_PLACEHOLDER)
                .as_os_str()
                .as_bytes()
                .len()
                <= CONTROL_SOCKET_MAX_PATH
        );
        assert_eq!(
            resolved,
            resolve_restart_state_dir(None, data_dir, temp_dir)
        );
        assert_ne!(
            resolved,
            resolve_restart_state_dir(
                None,
                Path::new(
                    "/private/var/folders/aa/bbbbbbbbbbbbbbbbbbbbbbbb/T/mattrax-feedback-other-long-data-directory/data"
                ),
                temp_dir
            )
        );
    }
}
