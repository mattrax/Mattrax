//! The credentials file: the Mattrax account, and the sessions held on each
//! server, keyed by the identity of the provider each came through, with the
//! DPoP key its requests are bound to.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_hardware_key::Protection;
use serde::{Deserialize, Serialize};

use crate::context::Context;
use crate::dpop::{DpopKey, KeyProtection};
use crate::files::Mode;

/// A session `mttx` holds on one server, through one provider.
#[derive(Clone, Serialize, Deserialize)]
pub struct StoredCredential {
    /// The verified email address, when the provider asserted one.
    pub email: Option<String>,
    /// The identity key of the provider the session came through.
    pub provider: String,
    /// The provider's subject for the person.
    pub subject: String,
    /// The session secret. Presented with a proof made by `key`.
    pub token: String,
    pub key: StoredKey,
}

impl StoredCredential {
    /// What to show for the signed-in person: their email, else their subject.
    pub fn display_name(&self) -> &str {
        self.email.as_deref().unwrap_or(&self.subject)
    }
}

/// Where a session's DPoP key lives.
///
/// The `protection` tag says how the private key is held. A software key is
/// stored in this file. A hardware key stores only a `reference`, which this
/// machine's Secure Enclave or TPM needs to use the key; it is useless
/// anywhere else.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "protection", rename_all = "kebab-case")]
pub enum StoredKey {
    /// The key is stored in this file, which only its owner can read.
    Software { private_key: String },
    /// The Secure Enclave's wrapped key.
    SecureEnclave { reference: String },
    /// The TPM key's name or derivation value.
    Tpm { reference: String },
}

impl StoredKey {
    pub fn from_key(key: &DpopKey) -> Self {
        match key {
            DpopKey::Software(secret) => Self::Software {
                private_key: URL_SAFE_NO_PAD.encode(secret.to_bytes().as_slice()),
            },
            DpopKey::Hardware(hardware) => {
                let reference = URL_SAFE_NO_PAD.encode(hardware.reference());
                match hardware.protection() {
                    Protection::SecureEnclave => Self::SecureEnclave { reference },
                    Protection::Tpm => Self::Tpm { reference },
                }
            }
        }
    }

    pub fn protection(&self) -> KeyProtection {
        match self {
            Self::Software { .. } => KeyProtection::Software,
            Self::SecureEnclave { .. } => KeyProtection::SecureEnclave,
            Self::Tpm { .. } => KeyProtection::Tpm,
        }
    }

    pub fn load(&self) -> Result<DpopKey, String> {
        match self {
            Self::Software { private_key } => DpopKey::software_from_private(private_key),
            Self::SecureEnclave { reference } => {
                DpopKey::hardware_from_reference(Protection::SecureEnclave, reference)
            }
            Self::Tpm { reference } => DpopKey::hardware_from_reference(Protection::Tpm, reference),
        }
    }

    /// Deletes the key from hardware that keeps keys (a Windows TPM). Called
    /// once its record is removed; a software key goes with the record.
    pub fn delete(&self) -> Result<(), String> {
        let (protection, reference) = match self {
            Self::Software { .. } => return Ok(()),
            Self::SecureEnclave { reference } => (Protection::SecureEnclave, reference),
            Self::Tpm { reference } => (Protection::Tpm, reference),
        };
        let reference = URL_SAFE_NO_PAD
            .decode(reference)
            .map_err(|error| format!("stored key reference is not base64url: {error}"))?;
        mttx_hardware_key::delete(protection, &reference).map_err(|error| error.to_string())
    }
}

impl fmt::Debug for StoredCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredCredential")
            .field("email", &self.email)
            .field("provider", &self.provider)
            .field("subject", &self.subject)
            .finish_non_exhaustive()
    }
}

/// The Mattrax account `mttx` is signed in to on Cloud Services.
#[derive(Clone, Serialize, Deserialize)]
pub struct StoredAccount {
    /// The Cloud Services URL the account signed in at.
    pub services_url: String,
    /// The account's bearer token.
    pub token: String,
    pub email: Option<String>,
}

impl fmt::Debug for StoredAccount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredAccount")
            .field("services_url", &self.services_url)
            .field("email", &self.email)
            .finish_non_exhaustive()
    }
}

const VERSION: u32 = 2;

/// The credentials file.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Credentials {
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<StoredAccount>,
    /// Sessions by normalised server URL, then by provider identity.
    #[serde(default)]
    pub servers: BTreeMap<String, BTreeMap<String, StoredCredential>>,
    /// Keys of an older credentials file that was found and discarded. They
    /// are deleted when this file is next saved.
    #[serde(skip)]
    discarded: Option<Vec<StoredKey>>,
}

impl Credentials {
    /// Load the credentials file, returning an empty file if it doesn't exist.
    /// A file from an older `mttx` is discarded; see [`Credentials::discarded_older_file`].
    pub fn load(context: &Context) -> Result<Self, String> {
        let path = &context.credentials_path;
        let bytes = match context.files.read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::empty()),
            Err(error) => return Err(io_error("read", path, error)),
        };
        let value: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|error| io_error("parse", path, error))?;
        if let Some(version) = value.get("version") {
            match version.as_u64() {
                Some(version) if version == u64::from(VERSION) => {
                    return serde_json::from_value(value)
                        .map_err(|error| io_error("parse", path, error));
                }
                Some(version) if version < u64::from(VERSION) => {}
                _ => {
                    return Err(format!(
                        "'{}' was written by a newer mttx (credentials version {version}); upgrade mttx",
                        path.display()
                    ));
                }
            }
        }
        let keys = serde_json::from_value::<BTreeMap<String, StoredCredential>>(value)
            .map(|older| {
                older
                    .into_values()
                    .map(|credential| credential.key)
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self {
            discarded: Some(keys),
            ..Self::empty()
        })
    }

    fn empty() -> Self {
        Self {
            version: VERSION,
            ..Self::default()
        }
    }

    /// Whether the file on disk was written by an older `mttx` and has been
    /// discarded. Its sessions are gone; sign in again.
    pub fn discarded_older_file(&self) -> bool {
        self.discarded.is_some()
    }

    /// Write the credentials file atomically with mode 0600.
    pub fn save(&mut self, context: &Context) -> Result<(), String> {
        self.version = VERSION;
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| format!("could not encode credentials: {error}"))?;
        context
            .files
            .write(&context.credentials_path, &bytes, Mode::Private)
            .map_err(|error| io_error("write", &context.credentials_path, error))?;
        for key in self.discarded.take().unwrap_or_default() {
            let _ = key.delete();
        }
        Ok(())
    }

    /// The session on `server` through the provider with `identity`.
    pub fn get(&self, server: &str, identity: &str) -> Option<&StoredCredential> {
        self.servers.get(server)?.get(identity)
    }

    /// Every session on `server`, by provider identity.
    pub fn sessions(&self, server: &str) -> impl Iterator<Item = &StoredCredential> {
        self.servers
            .get(server)
            .into_iter()
            .flat_map(BTreeMap::values)
    }

    /// Stores `credential` under its provider, returning the session it replaced.
    pub fn insert(
        &mut self,
        server: impl Into<String>,
        credential: StoredCredential,
    ) -> Option<StoredCredential> {
        self.servers
            .entry(server.into())
            .or_default()
            .insert(credential.provider.clone(), credential)
    }

    pub fn remove(&mut self, server: &str, identity: &str) -> Option<StoredCredential> {
        let sessions = self.servers.get_mut(server)?;
        let removed = sessions.remove(identity);
        if sessions.is_empty() {
            self.servers.remove(server);
        }
        removed
    }

    /// Removes every session on `server`.
    pub fn remove_server(&mut self, server: &str) -> Vec<StoredCredential> {
        self.servers
            .remove(server)
            .map(|sessions| sessions.into_values().collect())
            .unwrap_or_default()
    }
}

fn io_error(action: &str, path: &Path, error: impl fmt::Display) -> String {
    format!("could not {action} '{}': {error}", path.display())
}
