//! The CLI's host seams: the disk, the clock, the network, and the environment
//! values it may use. The environment is read once per process, on first use,
//! and the client only ever sees the `Context` built from it.

#![expect(
    clippy::disallowed_methods,
    reason = "production wiring: reads the MTTX_*, MATTRAX_SERVICES_URL and GitHub Actions variables once, and FsFiles is the disk behind the client's Files seam"
)]

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use mttx_client::services::DEFAULT_SERVICES_URL;
use mttx_client::{Context, Credentials, Files, GithubOidc, Mode};
use mttx_config::ConfigFiles;
use mttx_domain::{SystemClock, SystemEntropy};
use mttx_egress::ReqwestEgress;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

static HOST: OnceLock<Result<Host, String>> = OnceLock::new();

/// The `--config` path given on the command line, if any.
static CONFIG_OVERRIDE: OnceLock<Option<PathBuf>> = OnceLock::new();

struct Host {
    context: Context,
    upload_jobs: Option<usize>,
}

/// Records the `--config` path for this invocation. Called once, before any command runs.
pub fn select_config(path: Option<PathBuf>) {
    let _ = CONFIG_OVERRIDE.set(path);
}

fn host() -> Result<&'static Host, String> {
    HOST.get_or_init(Host::from_environment)
        .as_ref()
        .map_err(Clone::clone)
}

impl Host {
    fn from_environment() -> Result<Self, String> {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let egress = ReqwestEgress::new()
            .map_err(|error| format!("could not start outbound HTTP: {error}"))?;
        let context = Context {
            clock: Arc::new(SystemClock),
            entropy: Arc::new(SystemEntropy),
            egress: Arc::new(egress),
            files: Arc::new(FsFiles),
            credentials_path: credentials_path()?,
            oidc_token: env_value("MTTX_OIDC_TOKEN"),
            github_oidc: env_value("ACTIONS_ID_TOKEN_REQUEST_URL").map(|request_url| GithubOidc {
                request_url,
                request_token: env_value("ACTIONS_ID_TOKEN_REQUEST_TOKEN").unwrap_or_default(),
            }),
            services_url: services_url(),
        };
        discard_older_credentials(&context);
        Ok(Self {
            context,
            upload_jobs: env_value("MTTX_UPLOAD_JOBS").and_then(|value| value.parse().ok()),
        })
    }
}

/// The seams for one CLI invocation.
pub fn context() -> Result<Context, String> {
    Ok(host()?.context.clone())
}

/// `MTTX_UPLOAD_JOBS`, when it is set to a number.
pub fn upload_jobs() -> Result<Option<usize>, String> {
    Ok(host()?.upload_jobs)
}

/// The configuration file the command acts on: `--config`, else the nearest
/// `mattrax.yaml` (or `.yml`/`.json`) in the current directory or a parent.
pub fn config_path() -> Result<Option<PathBuf>, String> {
    if let Some(path) = CONFIG_OVERRIDE.get().and_then(Option::clone) {
        return Ok(Some(path));
    }
    Ok(mttx_config::discover(&config_files()?, &cwd()?))
}

/// Where `mttx init` writes a new configuration: `--config`, else `mattrax.yaml`
/// in the current directory.
pub fn init_config_path() -> Result<PathBuf, String> {
    match CONFIG_OVERRIDE.get().and_then(Option::clone) {
        Some(path) => Ok(path),
        None => Ok(cwd()?.join("mattrax.yaml")),
    }
}

/// Read a file the command was given, through the same seam the client uses.
pub fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    context()?
        .files
        .read(path)
        .map_err(|error| format!("could not read '{}': {error}", path.display()))
}

pub fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    context()?
        .files
        .write(path, bytes, Mode::Shared)
        .map_err(|error| format!("could not write '{}': {error}", path.display()))
}

pub fn is_file(path: &Path) -> Result<bool, String> {
    Ok(context()?.files.is_file(path))
}

fn cwd() -> Result<PathBuf, String> {
    std::env::current_dir()
        .map_err(|error| format!("could not read the current directory: {error}"))
}

fn credentials_path() -> Result<PathBuf, String> {
    if let Some(xdg) = env_value("XDG_CONFIG_HOME") {
        return Ok(PathBuf::from(xdg).join("mattrax/credentials.json"));
    }
    let home = env_value("HOME")
        .ok_or_else(|| "HOME is not set; cannot locate the credentials file".to_owned())?;
    Ok(PathBuf::from(home).join(".config/mattrax/credentials.json"))
}

/// `MATTRAX_SERVICES_URL`, defaulting to Mattrax Cloud Services. `off` turns it off.
fn services_url() -> Option<String> {
    match env_value("MATTRAX_SERVICES_URL") {
        Some(value) if value.eq_ignore_ascii_case("off") => None,
        Some(value) => Some(value),
        None => Some(DEFAULT_SERVICES_URL.to_owned()),
    }
}

/// Replaces a credentials file an older `mttx` wrote, saying so once.
fn discard_older_credentials(context: &Context) {
    if let Ok(mut credentials) = Credentials::load(context)
        && credentials.discarded_older_file()
    {
        eprintln!(
            "note: your saved sign-ins were made by an older mttx and have been removed; sign in again with `mttx auth login`"
        );
        if let Err(error) = credentials.save(context) {
            eprintln!("warning: {error}");
        }
    }
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// The configuration resolver's view of the same seam.
pub struct TenantFiles(Arc<dyn Files>);

impl ConfigFiles for TenantFiles {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        self.0.read(path)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        self.0.canonicalize(path)
    }

    fn is_file(&self, path: &Path) -> io::Result<bool> {
        Ok(self.0.is_file(path))
    }
}

pub fn config_files() -> Result<TenantFiles, String> {
    Ok(TenantFiles(context()?.files))
}

/// The real filesystem.
struct FsFiles;

impl Files for FsFiles {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        fs::read(path)
    }

    fn write(&self, path: &Path, bytes: &[u8], mode: Mode) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp = path.with_file_name(format!(
            ".{}.tmp-{}-{counter}",
            name.to_string_lossy(),
            std::process::id()
        ));

        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            if mode == Mode::Private {
                options.mode(0o600);
            }
        }
        #[cfg(not(unix))]
        let _ = mode;
        let written = options
            .open(&temp)
            .and_then(|mut file| file.write_all(bytes));
        if let Err(error) = written {
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
        fs::rename(&temp, path).inspect_err(|_| {
            let _ = fs::remove_file(&temp);
        })
    }

    fn create_new(&self, path: &Path) -> io::Result<bool> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        match OpenOptions::new().write(true).create_new(true).open(path) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        fs::canonicalize(path)
    }

    fn age(&self, path: &Path) -> io::Result<Option<Duration>> {
        match fs::metadata(path).and_then(|metadata| metadata.modified()) {
            Ok(modified) => Ok(modified.elapsed().ok()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }
}
