//! Persistent credential storage keyed by server URL.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use mttx_domain::{Email, Timestamp};
use serde::{Deserialize, Serialize};

/// A stored credential for one server.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum StoredCredential {
    /// An email-login session with access and refresh tokens.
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

/// The credentials file, keyed by server URL.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Credentials {
    pub servers: BTreeMap<String, StoredCredential>,
}

impl Credentials {
    /// Location of the credentials file.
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

    /// Load the credentials file, returning an empty map if it doesn't exist.
    pub fn load() -> Result<Self, String> {
        let path = Self::path()?;
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|error| format!("could not parse '{}': {error}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("could not read '{}': {error}", path.display())),
        }
    }

    /// Write the credentials file atomically with mode 0600.
    pub fn save(&self) -> Result<(), String> {
        let path = Self::path()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("could not create '{}': {error}", parent.display()))?;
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
                .map_err(|error| format!("could not write '{}': {error}", temp.display()))?;
            file.write_all(&bytes)
                .map_err(|error| format!("could not write '{}': {error}", temp.display()))?;
            file.sync_all().ok();
        }
        fs::rename(&temp, &path)
            .map_err(|error| format!("could not replace '{}': {error}", path.display()))?;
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

/// A cross-process lock serialising token refreshes for one server.
pub struct LockGuard {
    path: PathBuf,
}

/// How long a refresh may hold the lock before another process assumes the
/// holder crashed. A refresh is one HTTP request with a 60 second timeout.
const STALE_LOCK_AFTER: Duration = Duration::from_secs(90);

impl LockGuard {
    /// Acquire a lock file, waiting up to ten seconds.
    pub fn acquire(server: &str) -> Result<Self, String> {
        let dir = Credentials::path()?
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        fs::create_dir_all(&dir)
            .map_err(|error| format!("could not create '{}': {error}", dir.display()))?;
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
                    // A process that crashed mid-refresh never removes its
                    // lock; without this every later refresh would time out.
                    if is_stale(&path) {
                        let _ = fs::remove_file(&path);
                        continue;
                    }
                    if Instant::now() >= deadline {
                        return Err("timed out waiting for the credentials lock".to_owned());
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(error) => {
                    return Err(format!("could not create '{}': {error}", path.display()));
                }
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::time::SystemTime;

    use super::*;

    fn lock_path(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mttx-lock-{tag}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("refresh.lock");
        let _ = fs::remove_file(&path);
        path
    }

    #[test]
    fn a_held_lock_blocks_until_it_is_released() {
        let path = lock_path("held");
        let guard = LockGuard::acquire_at(path.clone(), Duration::ZERO).unwrap();
        assert!(LockGuard::acquire_at(path.clone(), Duration::from_millis(100)).is_err());
        drop(guard);
        assert!(!path.exists());
        assert!(LockGuard::acquire_at(path, Duration::ZERO).is_ok());
    }

    #[test]
    fn a_lock_left_by_a_crashed_process_is_taken_over() {
        let path = lock_path("stale");
        let file = fs::File::create(&path).unwrap();
        file.set_modified(SystemTime::now() - STALE_LOCK_AFTER - Duration::from_secs(1))
            .unwrap();
        drop(file);

        let guard = LockGuard::acquire_at(path.clone(), Duration::ZERO);
        assert!(guard.is_ok(), "stale lock should be replaced");
        assert!(path.exists());
    }
}
