//! The storage depot abstraction.
//!
//! A depot stores opaque binary values under a namespace and key. The trait is
//! deliberately small so a backend only has to implement the storage semantics
//! Mattrax needs; SQLite and MySQL implementations live in mttx-depot-sqlite
//! and mttx-depot-mysql.

use std::error::Error as StdError;
use std::fmt;
use std::future::Future;

/// Maximum namespace length in characters, shared by every backend.
///
/// Bounded so the same key fits MySQL's utf8mb4 index size limit.
pub const MAX_NAMESPACE_CHARS: usize = 191;

/// Maximum key length in characters, shared by every backend.
///
/// 191 * 4 + 512 * 4 = 2812 bytes, under InnoDB's 3072-byte index limit.
pub const MAX_KEY_CHARS: usize = 512;

/// A storage backend for Mattrax metadata.
pub trait Depot: Send + Sync {
    /// The backend name, e.g. "sqlite" or "mysql".
    fn kind(&self) -> &'static str;

    /// Check that the backend is reachable and usable.
    fn health(&self) -> impl Future<Output = Result<(), Error>> + Send;

    /// Read a value, returning None when the key does not exist.
    fn get(
        &self,
        namespace: &str,
        key: &str,
    ) -> impl Future<Output = Result<Option<Vec<u8>>, Error>> + Send;

    /// Store a value, replacing any existing value at the same key.
    fn put(
        &self,
        namespace: &str,
        key: &str,
        value: &[u8],
    ) -> impl Future<Output = Result<(), Error>> + Send;

    /// Delete a value, returning whether a row was removed.
    fn delete(
        &self,
        namespace: &str,
        key: &str,
    ) -> impl Future<Output = Result<bool, Error>> + Send;

    /// List entries in a namespace whose keys start with prefix, sorted by key.
    fn list(
        &self,
        namespace: &str,
        prefix: &str,
    ) -> impl Future<Output = Result<Vec<Entry>, Error>> + Send;
}

/// One stored value returned by Depot::list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The key within its namespace.
    pub key: String,
    /// The stored bytes.
    pub value: Vec<u8>,
}

/// Check that a namespace is non-empty and within the shared length limit.
pub fn validate_namespace(namespace: &str) -> Result<(), Error> {
    check_key("namespace", namespace, MAX_NAMESPACE_CHARS)
}

/// Check that a key is non-empty and within the shared length limit.
pub fn validate_key(key: &str) -> Result<(), Error> {
    check_key("key", key, MAX_KEY_CHARS)
}

fn check_key(field: &'static str, value: &str, max: usize) -> Result<(), Error> {
    if value.is_empty() {
        return Err(Error::EmptyKey { field });
    }

    let chars = value.chars().count();
    if chars > max {
        return Err(Error::KeyTooLong { field, chars, max });
    }

    Ok(())
}

/// Anything that can go wrong talking to a depot.
#[derive(Debug)]
pub enum Error {
    /// A required namespace or key was empty.
    EmptyKey {
        /// The field that was empty.
        field: &'static str,
    },
    /// A namespace or key exceeded the backend's character limit.
    KeyTooLong {
        /// The field that was too long.
        field: &'static str,
        /// Its length in characters.
        chars: usize,
        /// The maximum allowed length.
        max: usize,
    },
    /// The backend failed to connect or execute an operation.
    Backend {
        /// What was being attempted, e.g. "check SQLite depot".
        operation: &'static str,
        /// The underlying database error.
        source: Box<dyn StdError + Send + Sync>,
    },
}

impl Error {
    /// Wrap a backend error with the operation that failed.
    pub fn backend(operation: &'static str, source: impl StdError + Send + Sync + 'static) -> Self {
        Self::Backend {
            operation,
            source: Box::new(source),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyKey { field } => write!(f, "{field} must not be empty"),
            Self::KeyTooLong { field, chars, max } => {
                write!(f, "{field} is {chars} characters; the maximum is {max}")
            }
            Self::Backend { operation, source } => write!(f, "{operation}: {source}"),
        }
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Backend { source, .. } => Some(source.as_ref()),
            Self::EmptyKey { .. } | Self::KeyTooLong { .. } => None,
        }
    }
}
