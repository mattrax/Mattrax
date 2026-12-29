//! The credentials file: the Mattrax account, the sessions held on each
//! server, keyed by the identity of the provider each came through, with the
//! DPoP key its requests are bound to.

use std::collections::BTreeMap;
use std::fmt;
use std::io;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_config_schema::ProviderIdentity;
use serde::{Deserialize, Serialize};

use crate::error::Error;
use crate::host::context::Context;
use crate::host::dpop::{DpopKey, HardwareProtection, KeyProtection};
use crate::host::files::Mode;

/// A session `mttx` holds on one server, through one provider. The provider is
/// the key it is stored under.
#[derive(Clone, Serialize, Deserialize)]
pub struct StoredCredential {
    /// The verified email address, when the provider asserted one.
    pub email: Option<String>,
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
            DpopKey::Hardware { protection, key } => {
                let reference = URL_SAFE_NO_PAD.encode(key.reference());
                match protection {
                    HardwareProtection::SecureEnclave => Self::SecureEnclave { reference },
                    HardwareProtection::Tpm => Self::Tpm { reference },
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
                DpopKey::hardware_from_reference(HardwareProtection::SecureEnclave, reference)
            }
            Self::Tpm { reference } => {
                DpopKey::hardware_from_reference(HardwareProtection::Tpm, reference)
            }
        }
    }

    /// Deletes the key from hardware that keeps keys (a Windows TPM). Called
    /// once its record is removed; a software key goes with the record.
    pub fn delete(&self) -> Result<(), String> {
        let (protection, reference) = match self {
            Self::Software { .. } => return Ok(()),
            Self::SecureEnclave { reference } => (HardwareProtection::SecureEnclave, reference),
            Self::Tpm { reference } => (HardwareProtection::Tpm, reference),
        };
        let reference = URL_SAFE_NO_PAD
            .decode(reference)
            .map_err(|error| format!("stored key reference is not base64url: {error}"))?;
        keygu::delete(protection.keygu(), &reference).map_err(|error| error.to_string())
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

/// What saving a sign-in did to the session it replaced.
#[derive(Debug)]
pub struct Stored {
    /// The normalised server URL the sign-in is stored under.
    pub server: String,
    /// The identity of the provider the sign-in came through.
    pub identity: ProviderIdentity,
    /// Whether an earlier session on the server through the same provider was replaced.
    pub replaced: bool,
    /// Why the earlier session could not be ended on the server. Its key and
    /// record are removed regardless.
    pub previous_sign_out_error: Option<Error>,
}

/// The credentials file.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Credentials {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<StoredAccount>,
    /// Sessions by normalised server URL, then by the identity of the provider each came through.
    #[serde(default)]
    pub servers: BTreeMap<String, BTreeMap<ProviderIdentity, StoredCredential>>,
}

impl Credentials {
    /// Load the credentials file, returning an empty file if it doesn't exist.
    pub fn load(context: &Context) -> Result<Self, String> {
        let path = &context.credentials_path;
        match context.files.read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
                format!(
                    "could not parse '{}': {error}; delete it and sign in again with `mttx auth login`",
                    path.display()
                )
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(format!("could not read '{}': {error}", path.display())),
        }
    }

    /// Write the credentials file atomically with mode 0600.
    pub fn save(&self, context: &Context) -> Result<(), String> {
        let path = &context.credentials_path;
        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|error| format!("could not encode credentials: {error}"))?;
        context
            .files
            .write(path, &bytes, Mode::Private)
            .map_err(|error| format!("could not write '{}': {error}", path.display()))
    }

    /// The session on `server` through the provider with `identity`.
    pub fn get(&self, server: &str, identity: &ProviderIdentity) -> Option<&StoredCredential> {
        self.servers.get(server)?.get(identity)
    }

    /// Every session on `server`, by provider identity.
    pub fn sessions(
        &self,
        server: &str,
    ) -> impl Iterator<Item = (&ProviderIdentity, &StoredCredential)> {
        self.servers
            .get(server)
            .into_iter()
            .flat_map(BTreeMap::iter)
    }

    /// Stores `credential` under `identity`, returning the session it replaced.
    pub fn insert(
        &mut self,
        server: impl Into<String>,
        identity: ProviderIdentity,
        credential: StoredCredential,
    ) -> Option<StoredCredential> {
        self.servers
            .entry(server.into())
            .or_default()
            .insert(identity, credential)
    }

    pub fn remove(
        &mut self,
        server: &str,
        identity: &ProviderIdentity,
    ) -> Option<StoredCredential> {
        let sessions = self.servers.get_mut(server)?;
        let removed = sessions.remove(identity);
        if sessions.is_empty() {
            self.servers.remove(server);
        }
        removed
    }

    /// Removes every session on `server`.
    pub fn remove_server(&mut self, server: &str) -> Vec<(ProviderIdentity, StoredCredential)> {
        self.servers
            .remove(server)
            .map(|sessions| sessions.into_iter().collect())
            .unwrap_or_default()
    }
}
