//! Secrets referenced by the config document.
//!
//! A secret is never stored in YAML. The document holds a [`SecretRef`] and
//! [`SecretRef::load`] asks a [`SecretStore`] for the value at the point it is
//! needed, which is async so the store can reach a keychain, vault or network.

use std::fmt;
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde::de::{Deserializer, Error as DeError};
use serde_norway::Value;
use zeroize::Zeroizing;

use crate::error::Error;

/// Where a secret comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretSource {
    /// A named secret, fetched from the configured [`SecretStore`].
    Environment {
        /// The name handed to [`SecretStore::get`].
        name: String,
    },
    /// A file whose contents (minus trailing newlines) are the secret.
    ///
    /// Relative paths resolve against the directory holding the config file.
    File {
        /// The path exactly as written.
        path: PathBuf,
    },
}

/// A `!Secret` reference in the document.
///
/// ```yaml
/// token: !Secret env:MATTRAX_TOKEN
/// certificate: !Secret file:secrets/certificate.pem
/// ```
///
/// `!Secret NAME` is shorthand for `!Secret env:NAME`. Secrets must be tagged,
/// so a plain scalar is rejected rather than silently treated as a literal
/// secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretRef {
    source: SecretSource,
}

impl SecretRef {
    /// A reference to the named secret in the [`SecretStore`].
    pub fn environment(name: impl Into<String>) -> Self {
        Self {
            source: SecretSource::Environment { name: name.into() },
        }
    }

    /// A reference to the secret stored in `path`.
    pub fn file(path: impl Into<PathBuf>) -> Self {
        Self {
            source: SecretSource::File { path: path.into() },
        }
    }

    /// Where the secret comes from.
    pub fn source(&self) -> &SecretSource {
        &self.source
    }

    /// Load the secret.
    ///
    /// `field` is the dotted path of the config field being resolved, e.g.
    /// `org.token`, so errors say where the bad reference came from. File
    /// contents have trailing newlines trimmed, which is what secret files
    /// written by most tools end with.
    pub async fn load<S>(
        &self,
        field: &'static str,
        base: &Path,
        store: &S,
    ) -> Result<SecretString, Error>
    where
        S: SecretStore,
    {
        match &self.source {
            SecretSource::Environment { name } => store
                .get(name)
                .await
                .map_err(|source| Error::field(field, source)),
            SecretSource::File { path } => {
                let joined = if path.is_absolute() {
                    path.clone()
                } else {
                    base.join(path)
                };

                let contents = fs::read_to_string(&joined).map_err(|source| {
                    Error::field(
                        field,
                        Error::Read {
                            path: joined,
                            source,
                        },
                    )
                })?;

                Ok(SecretString::new(
                    contents.trim_end_matches(&['\r', '\n'][..]),
                ))
            }
        }
    }

    fn parse(raw: &str) -> Result<Self, String> {
        match raw.split_once(':') {
            Some(("env", "")) => Err("`env:` needs a name, e.g. `!Secret env:TOKEN`".to_owned()),
            Some(("file", "")) => Err("`file:` needs a path, e.g. `!Secret file:token`".to_owned()),
            Some(("env", name)) => Ok(Self::environment(name)),
            Some(("file", path)) => Ok(Self::file(path)),
            Some((kind, _)) => Err(format!(
                "unknown secret source '{kind}'; expected `env:` or `file:`"
            )),
            None => Ok(Self::environment(raw)),
        }
    }
}

impl fmt::Display for SecretRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.source {
            SecretSource::Environment { name } => write!(f, "!Secret env:{name}"),
            SecretSource::File { path } => write!(f, "!Secret file:{}", path.display()),
        }
    }
}

impl<'de> Deserialize<'de> for SecretRef {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let Value::Tagged(tagged) = Value::deserialize(deserializer)? else {
            return Err(DeError::custom(
                "secrets must be written as `!Secret env:NAME` or `!Secret file:PATH`",
            ));
        };

        if tagged.tag != "!Secret" {
            return Err(DeError::custom(format!(
                "expected the `!Secret` tag, found `{}`",
                tagged.tag
            )));
        }

        let Value::String(raw) = tagged.value else {
            return Err(DeError::custom(
                "expected `env:NAME` or `file:PATH` after `!Secret`",
            ));
        };

        Self::parse(&raw).map_err(DeError::custom)
    }
}

/// A resolved secret value.
///
/// `Debug` is redacted so a secret cannot leak through a `{:?}` in a log line,
/// and the backing string is zeroed when dropped.
#[derive(Clone)]
pub struct SecretString(Zeroizing<String>);

impl SecretString {
    /// Wrap a value that was just read from the store.
    pub fn new(value: impl Into<String>) -> Self {
        Self(Zeroizing::new(value.into()))
    }

    /// Read the secret. Keep the borrow short and never log it.
    pub fn expose(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretString(<redacted>)")
    }
}

/// Where `!Secret env:` references are looked up.
///
/// [`Environment`] is the straightforward implementation; a daemon can plug in
/// a keychain or remote store instead. Returning a future means a lookup may do
/// I/O without forcing a runtime on this crate.
pub trait SecretStore {
    /// Fetch a secret by name.
    fn get(&self, name: &str) -> impl Future<Output = Result<SecretString, Error>> + Send;
}

/// Reads secrets from the process environment.
#[derive(Clone, Copy, Debug, Default)]
pub struct Environment;

impl SecretStore for Environment {
    fn get(&self, name: &str) -> impl Future<Output = Result<SecretString, Error>> + Send {
        let name = name.to_owned();

        async move {
            std::env::var(&name)
                .map(SecretString::new)
                .map_err(|_| Error::MissingSecret { name })
        }
    }
}
