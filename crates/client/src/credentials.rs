//! The credentials file: one signed-in session per server, with the DPoP key
//! that its requests are bound to.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::context::Context;
use crate::dpop::DpopKey;
use crate::files::Mode;

/// A session for one server.
#[derive(Clone, Serialize, Deserialize)]
pub struct StoredCredential {
    /// The signed-in person's email, when the provider supplies one.
    pub email: Option<String>,
    /// The provider's subject for the person.
    pub subject: String,
    /// The bearer secret. Presented with a proof made by `key`.
    pub token: String,
    pub key: StoredKey,
}

impl StoredCredential {
    /// What to show for the signed-in person: their email, else their subject.
    pub fn account(&self) -> &str {
        self.email.as_deref().unwrap_or(&self.subject)
    }
}

/// Where a session's DPoP key lives.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "protection", rename_all = "lowercase")]
pub enum StoredKey {
    /// The key is stored in this file, which is only readable by its owner.
    Software { private_key: String },
}

impl StoredKey {
    pub fn from_key(key: &DpopKey) -> Self {
        Self::Software {
            private_key: key.encode_private(),
        }
    }

    pub fn load(&self) -> Result<DpopKey, String> {
        match self {
            Self::Software { private_key } => DpopKey::software_from_private(private_key),
        }
    }
}

impl fmt::Debug for StoredCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredCredential")
            .field("email", &self.email)
            .field("subject", &self.subject)
            .finish_non_exhaustive()
    }
}

/// The credentials file, keyed by normalised server URL.
#[derive(Clone, Default, Serialize, Deserialize)]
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

fn io_error(action: &str, path: &Path, error: impl fmt::Display) -> String {
    format!("could not {action} '{}': {error}", path.display())
}
