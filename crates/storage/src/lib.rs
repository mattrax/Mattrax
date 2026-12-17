//! The file storage abstraction.
//!
//! Storage keeps opaque binary files under a slash-separated key. The trait is
//! deliberately small so a backend only has to implement the storage semantics
//! Mattrax needs; filesystem and S3 implementations live in mttx-storage-fs and
//! mttx-storage-s3.

use std::error::Error as StdError;
use std::fmt;
use std::future::Future;

/// Maximum key length in bytes, shared by every backend.
///
/// Matches S3's 1024-byte object key limit.
pub const MAX_KEY_BYTES: usize = 1024;

/// A file storage backend for Mattrax assets.
pub trait Storage: Send + Sync {
    /// The backend name, e.g. "fs" or "s3".
    fn kind(&self) -> &'static str;

    /// Check that the backend is reachable and usable.
    fn health(&self) -> impl Future<Output = Result<(), Error>> + Send;

    /// Read a file, returning None when the key does not exist.
    fn get(&self, key: &str) -> impl Future<Output = Result<Option<Vec<u8>>, Error>> + Send;

    /// Store a file, replacing any existing file at the same key.
    fn put(&self, key: &str, bytes: &[u8]) -> impl Future<Output = Result<(), Error>> + Send;

    /// Delete a file, returning whether a file existed.
    fn delete(&self, key: &str) -> impl Future<Output = Result<bool, Error>> + Send;

    /// List files whose keys start with prefix, sorted by key.
    fn list(&self, prefix: &str) -> impl Future<Output = Result<Vec<FileInfo>, Error>> + Send;
}

/// Metadata for one stored file returned by Storage::list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInfo {
    /// The file's key.
    pub key: String,
    /// The file's size in bytes.
    pub size: u64,
}

/// Check that a file key is a safe, relative slash-separated path within bounds.
pub fn validate_key(key: &str) -> Result<(), Error> {
    check_length("key", key)?;

    if key.starts_with('/') || key.ends_with('/') {
        return Err(Error::InvalidKey {
            field: "key",
            reason: "must be a relative path without leading or trailing slashes",
        });
    }

    if key.contains('\\') || key.contains('\0') {
        return Err(Error::InvalidKey {
            field: "key",
            reason: "must not contain backslashes or NUL bytes",
        });
    }

    for segment in key.split('/') {
        if segment.is_empty() {
            return Err(Error::InvalidKey {
                field: "key",
                reason: "must not contain empty path segments",
            });
        }

        if segment == "." || segment == ".." {
            return Err(Error::InvalidKey {
                field: "key",
                reason: "must not contain '.' or '..' path segments",
            });
        }
    }

    Ok(())
}

/// Check that a prefix is within bounds and contains no NUL bytes.
pub fn validate_prefix(prefix: &str) -> Result<(), Error> {
    check_length("prefix", prefix)?;

    if prefix.contains('\0') {
        return Err(Error::InvalidKey {
            field: "prefix",
            reason: "must not contain NUL bytes",
        });
    }

    Ok(())
}

fn check_length(field: &'static str, value: &str) -> Result<(), Error> {
    if value.len() > MAX_KEY_BYTES {
        return Err(Error::KeyTooLong {
            field,
            bytes: value.len(),
            max: MAX_KEY_BYTES,
        });
    }

    Ok(())
}

/// Anything that can go wrong talking to storage.
#[derive(Debug)]
pub enum Error {
    /// A required key was empty.
    EmptyKey {
        /// The field that was empty.
        field: &'static str,
    },
    /// A key or prefix exceeded the shared byte limit.
    KeyTooLong {
        /// The field that was too long.
        field: &'static str,
        /// Its length in bytes.
        bytes: usize,
        /// The maximum allowed length.
        max: usize,
    },
    /// A key was not a safe relative path.
    InvalidKey {
        /// The field that was invalid.
        field: &'static str,
        /// Why it was rejected.
        reason: &'static str,
    },
    /// The backend failed to configure or execute an operation.
    Backend {
        /// What was being attempted, e.g. "check S3 storage".
        operation: &'static str,
        /// The underlying storage error.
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
            Self::KeyTooLong { field, bytes, max } => {
                write!(f, "{field} is {bytes} bytes; the maximum is {max}")
            }
            Self::InvalidKey { field, reason } => write!(f, "{field} {reason}"),
            Self::Backend { operation, source } => write!(f, "{operation}: {source}"),
        }
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Backend { source, .. } => Some(source.as_ref()),
            Self::EmptyKey { .. } | Self::KeyTooLong { .. } | Self::InvalidKey { .. } => None,
        }
    }
}
