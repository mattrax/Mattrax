//! Stored credentials and the cross-process lock that serialises token refreshes.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use mttx_domain::{Email, Timestamp};
use serde::{Deserialize, Serialize};

use crate::context::Context;
use crate::files::{Files, Mode};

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
    /// Load the credentials file, returning an empty map if it doesn't exist.
    pub fn load(context: &Context) -> Result<Self, String> {
        let path = &context.credentials_path;
        match context.files.read(path) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|error| io_error("parse", path, error))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(io_error("read", path, error)),
        }
    }

    /// Write the credentials file atomically with mode 0600.
    pub fn save(&self, context: &Context) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| format!("could not encode credentials: {error}"))?;
        context
            .files
            .write(&context.credentials_path, &bytes, Mode::Private)
            .map_err(|error| io_error("write", &context.credentials_path, error))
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
    context: Context,
    path: PathBuf,
}

/// How long a refresh may hold the lock before another process assumes the
/// holder crashed. A refresh is one HTTP request with a 60 second timeout.
const STALE_LOCK_AFTER: Duration = Duration::from_secs(90);
const WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(50);

impl LockGuard {
    /// Acquire the refresh lock for `server`, waiting up to ten seconds.
    pub async fn acquire(context: &Context, server: &str) -> Result<Self, String> {
        let dir = context
            .credentials_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let safe: String = server
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        Self::acquire_at(
            context.clone(),
            dir.join(format!("refresh-{safe}.lock")),
            WAIT,
        )
        .await
    }

    async fn acquire_at(context: Context, path: PathBuf, wait: Duration) -> Result<Self, String> {
        let mut waited = Duration::ZERO;
        loop {
            match context.files.create_new(&path) {
                Ok(true) => return Ok(Self { context, path }),
                Ok(false) => {
                    // A process that crashed mid-refresh never removes its
                    // lock; without this every later refresh would time out.
                    if is_stale(context.files.as_ref(), &path) {
                        context
                            .files
                            .remove(&path)
                            .map_err(|error| io_error("remove", &path, error))?;
                        continue;
                    }
                    if waited >= wait {
                        return Err("timed out waiting for the credentials lock".to_owned());
                    }
                    tokio::time::sleep(POLL).await;
                    waited += POLL;
                }
                Err(error) => return Err(io_error("create", &path, error)),
            }
        }
    }
}

fn io_error(action: &str, path: &Path, error: impl fmt::Display) -> String {
    format!("could not {action} '{}': {error}", path.display())
}

fn is_stale(files: &dyn Files, path: &Path) -> bool {
    matches!(files.age(path), Ok(Some(age)) if age > STALE_LOCK_AFTER)
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        let _ = self.context.files.remove(&self.path);
    }
}
