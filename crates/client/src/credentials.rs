use mttx_domain::{Email, Timestamp};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum StoredCredential {
    Session {
        email: Email,
        access_token: String,
        refresh_token: String,
        access_expires_at: Timestamp,
        refresh_expires_at: Timestamp,
    },
}
impl StoredCredential {
    pub fn email(&self) -> &Email {
        match self {
            Self::Session { email, .. } => email,
        }
    }
    pub fn is_session(&self) -> bool {
        matches!(self, Self::Session { .. })
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Credentials {
    pub servers: BTreeMap<String, StoredCredential>,
}
fn io_error(action: &str, path: &Path, error: impl fmt::Display) -> String {
    format!("could not {action} '{}': {error}", path.display())
}
impl Credentials {
    pub fn path() -> Result<PathBuf, String> {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
            && !xdg.trim().is_empty()
        {
            return Ok(PathBuf::from(xdg).join("mattrax/credentials.json"));
        }
        let home = std::env::var("HOME")
            .map_err(|_| "HOME is not set; cannot locate the credentials file".to_owned())?;
        Ok(PathBuf::from(home).join(".config/mattrax/credentials.json"))
    }
    pub fn load() -> Result<Self, String> {
        let path = Self::path()?;
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| io_error("parse", &path, e)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(io_error("read", &path, error)),
        }
    }
    pub fn save(&self) -> Result<(), String> {
        let path = Self::path()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| io_error("create", parent, e))?;
        }
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| format!("could not encode credentials: {error}"))?;
        let temp = path.with_extension(format!("json.tmp.{}", std::process::id()));
        {
            let mut options = OpenOptions::new();
            options.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                options.mode(0o600);
            }
            let mut file = options
                .open(&temp)
                .map_err(|e| io_error("write", &temp, e))?;
            file.write_all(&bytes)
                .map_err(|e| io_error("write", &temp, e))?;
            file.sync_all().ok();
        }
        fs::rename(&temp, &path).map_err(|e| io_error("replace", &path, e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }
    pub fn get(&self, server: &str) -> Option<&StoredCredential> {
        self.servers.get(server)
    }
    pub fn insert(&mut self, server: impl Into<String>, credential: StoredCredential) {
        self.servers.insert(server.into(), credential);
    }
    pub fn remove(&mut self, server: &str) -> Option<StoredCredential> {
        self.servers.remove(server)
    }
}
pub struct LockGuard {
    path: PathBuf,
}
const STALE_LOCK_AFTER: Duration = Duration::from_secs(90);
impl LockGuard {
    pub fn acquire(server: &str) -> Result<Self, String> {
        let dir = Credentials::path()?
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        fs::create_dir_all(&dir).map_err(|e| io_error("create", &dir, e))?;
        let safe: String = server
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        Self::acquire_at(
            dir.join(format!("refresh-{safe}.lock")),
            Duration::from_secs(10),
        )
    }
    fn acquire_at(path: PathBuf, wait: Duration) -> Result<Self, String> {
        let deadline = Instant::now() + wait;
        loop {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => return Ok(Self { path }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    if is_stale(&path) {
                        let _ = fs::remove_file(&path);
                        continue;
                    }
                    if Instant::now() >= deadline {
                        return Err("timed out waiting for the credentials lock".to_owned());
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(error) => return Err(io_error("create", &path, error)),
            }
        }
    }
}
fn is_stale(path: &Path) -> bool {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age > STALE_LOCK_AFTER)
}
impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
