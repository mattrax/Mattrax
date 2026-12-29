//! The file storage abstraction.
//!
//! Storage keeps opaque binary files under a slash-separated key. The trait is
//! deliberately small so a backend only has to implement the storage semantics
//! Mattrax needs; filesystem and S3 implementations live in mttx-storage-fs and
//! mttx-storage-s3.

use std::collections::BTreeMap;
use std::error::Error as StdError;
use std::fmt;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures_core::stream::BoxStream;
use mttx_domain::Timestamp;

mod memory;

pub use memory::{MemoryBackend, MemoryStorage};

/// Maximum key length in bytes, shared by every backend.
///
/// Matches S3's 1024-byte object key limit.
pub const MAX_KEY_BYTES: usize = 1024;

/// Maximum number of parts in a multipart upload.
pub const MAX_PART_NUMBER: u32 = 10_000;

/// Maximum lifetime S3 accepts for a presigned URL (7 days).
pub const MAX_PRESIGN_SECONDS: u64 = 604_800;

/// A path segment reserved for backend staging of in-progress multipart
/// uploads. Keys and prefixes may not contain it, so staging is never listed or
/// read as a file.
pub const RESERVED_SEGMENT: &str = ".mttx-multipart";

/// A file storage backend for Mattrax assets.
///
/// The trait is object-safe, so a backend can be shared as an Arc<dyn Storage>.
#[async_trait]
pub trait Storage: Send + Sync {
    /// The backend name, e.g. "fs" or "s3".
    fn kind(&self) -> &'static str;

    /// Check that the backend is reachable and usable.
    async fn health(&self) -> Result<(), Error>;

    /// Read a file, returning None when the key does not exist.
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Error>;

    /// Store a small file, replacing any existing file at the same key.
    ///
    /// This is intended for server-written metadata blobs such as resolved
    /// configuration JSON. Use [`Storage::put_verified`] for uploaded content.
    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), Error>;

    /// Delete a file, returning whether a file existed.
    async fn delete(&self, key: &str) -> Result<bool, Error>;

    /// List files whose keys start with prefix, sorted by key.
    async fn list(&self, prefix: &str) -> Result<Vec<FileInfo>, Error>;

    /// Size of a stored file, or None when it doesn't exist.
    async fn head(&self, key: &str) -> Result<Option<u64>, Error>;

    /// Stream a body into key, verifying its size and sha256.
    ///
    /// The body is hashed while it is written. On a mismatch the operation
    /// fails and nothing is left at key. Atomic on filesystem storage (write to
    /// a temporary file in the destination directory, then rename).
    async fn put_verified(
        &self,
        key: &str,
        body: BoxStream<'_, std::io::Result<Bytes>>,
        expect: Expected,
    ) -> Result<(), Error>;

    /// Presign a request, or None when the backend signs its own URLs
    /// (filesystem storage).
    async fn presign(&self, request: Presign) -> Result<Option<PresignedRequest>, Error>;

    /// Start a multipart upload for key, recording now as its creation time.
    ///
    /// Filesystem and memory storage stage the parts locally until
    /// [`Storage::multipart_finalize`] commits them. S3 returns an upload id
    /// from the bucket instead and ignores now.
    async fn multipart_create(
        &self,
        key: &str,
        expect: Expected,
        now: Timestamp,
    ) -> Result<MultipartUpload, Error>;

    /// Stage one part of a multipart upload, checking its exact size and, when
    /// [`PartSpec::sha256`] is set, its sha256. A part that fails the check
    /// leaves nothing behind. Unsupported on S3, where parts go directly to
    /// presigned URLs.
    async fn multipart_put_part(
        &self,
        upload: &MultipartUpload,
        part: PartSpec,
        body: BoxStream<'_, std::io::Result<Bytes>>,
    ) -> Result<(), Error>;

    /// Commit a pending multipart upload for key whose content matches expect.
    ///
    /// Candidates are tried newest first. The first one that verifies is
    /// committed; every pending upload for key is then removed. Uploads that
    /// fail verification are removed too. Returns false when no upload is
    /// pending for key.
    async fn multipart_finalize(&self, key: &str, expect: &Expected) -> Result<bool, Error>;

    /// Abort every pending multipart upload for key. Idempotent.
    async fn multipart_abort_pending(&self, key: &str) -> Result<(), Error>;

    /// Abort pending multipart uploads that were started before before, in
    /// every tenant. Uploads started at or after before are kept.
    async fn cleanup_pending(&self, before: Timestamp) -> Result<(), Error>;

    /// Presign one part of a multipart upload, or None when the backend does
    /// not sign part URLs (filesystem and memory storage take parts through
    /// the server's own blob route).
    async fn presign_part(
        &self,
        upload: &MultipartUpload,
        part: PartSpec,
    ) -> Result<Option<PresignedRequest>, Error>;

    /// Delete every object under prefix, including aborting pending multipart
    /// uploads for keys under prefix. Idempotent.
    async fn delete_prefix(&self, prefix: &str) -> Result<(), Error>;
}

/// What a backend does with input that [`Checked`] has already checked.
#[async_trait]
pub trait Backend: Send + Sync {
    fn kind(&self) -> &'static str;
    async fn health(&self) -> Result<(), Error>;
    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Error>;
    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), Error>;
    async fn delete(&self, key: &str) -> Result<bool, Error>;
    async fn list(&self, prefix: &str) -> Result<Vec<FileInfo>, Error>;
    async fn head(&self, key: &str) -> Result<Option<u64>, Error>;
    async fn put_verified(
        &self,
        key: &str,
        body: BoxStream<'_, std::io::Result<Bytes>>,
        expect: Expected,
    ) -> Result<(), Error>;
    async fn presign(&self, request: Presign) -> Result<Option<PresignedRequest>, Error>;
    async fn multipart_create(
        &self,
        key: &str,
        expect: Expected,
        now: Timestamp,
    ) -> Result<MultipartUpload, Error>;
    async fn multipart_put_part(
        &self,
        upload: &MultipartUpload,
        part: PartSpec,
        body: BoxStream<'_, std::io::Result<Bytes>>,
    ) -> Result<(), Error>;
    async fn multipart_finalize(&self, key: &str, expect: &Expected) -> Result<bool, Error>;
    async fn multipart_abort_pending(&self, key: &str) -> Result<(), Error>;
    async fn cleanup_pending(&self, before: Timestamp) -> Result<(), Error>;
    async fn presign_part(
        &self,
        upload: &MultipartUpload,
        part: PartSpec,
    ) -> Result<Option<PresignedRequest>, Error>;
    async fn delete_prefix(&self, prefix: &str) -> Result<(), Error>;
}

/// A backend behind the checks every storage operation shares. Keys, prefixes,
/// expectations and part numbers are checked here, once, before the backend
/// sees them.
pub struct Checked<B>(B);

impl<B> Checked<B> {
    pub fn new(backend: B) -> Self {
        Self(backend)
    }
}

impl<B: Default> Default for Checked<B> {
    fn default() -> Self {
        Self(B::default())
    }
}

#[async_trait]
impl<B: Backend> Storage for Checked<B> {
    fn kind(&self) -> &'static str {
        self.0.kind()
    }

    async fn health(&self) -> Result<(), Error> {
        self.0.health().await
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Error> {
        validate_key(key)?;
        self.0.get(key).await
    }

    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), Error> {
        validate_key(key)?;
        self.0.put(key, bytes).await
    }

    async fn delete(&self, key: &str) -> Result<bool, Error> {
        validate_key(key)?;
        self.0.delete(key).await
    }

    async fn list(&self, prefix: &str) -> Result<Vec<FileInfo>, Error> {
        validate_prefix(prefix)?;
        self.0.list(prefix).await
    }

    async fn head(&self, key: &str) -> Result<Option<u64>, Error> {
        validate_key(key)?;
        self.0.head(key).await
    }

    async fn put_verified(
        &self,
        key: &str,
        body: BoxStream<'_, std::io::Result<Bytes>>,
        expect: Expected,
    ) -> Result<(), Error> {
        validate_key(key)?;
        validate_expected(&expect)?;
        self.0.put_verified(key, body, expect).await
    }

    async fn presign(&self, request: Presign) -> Result<Option<PresignedRequest>, Error> {
        request.validate()?;
        self.0.presign(request).await
    }

    async fn multipart_create(
        &self,
        key: &str,
        expect: Expected,
        now: Timestamp,
    ) -> Result<MultipartUpload, Error> {
        validate_key(key)?;
        validate_expected(&expect)?;
        self.0.multipart_create(key, expect, now).await
    }

    async fn multipart_put_part(
        &self,
        upload: &MultipartUpload,
        part: PartSpec,
        body: BoxStream<'_, std::io::Result<Bytes>>,
    ) -> Result<(), Error> {
        validate_key(&upload.key)?;
        validate_part_number(part.part_number)?;
        if !part.sha256.is_empty() {
            validate_sha256(&part.sha256)?;
        }
        self.0.multipart_put_part(upload, part, body).await
    }

    async fn multipart_finalize(&self, key: &str, expect: &Expected) -> Result<bool, Error> {
        validate_key(key)?;
        validate_expected(expect)?;
        self.0.multipart_finalize(key, expect).await
    }

    async fn multipart_abort_pending(&self, key: &str) -> Result<(), Error> {
        validate_key(key)?;
        self.0.multipart_abort_pending(key).await
    }

    async fn cleanup_pending(&self, before: Timestamp) -> Result<(), Error> {
        self.0.cleanup_pending(before).await
    }

    async fn presign_part(
        &self,
        upload: &MultipartUpload,
        part: PartSpec,
    ) -> Result<Option<PresignedRequest>, Error> {
        validate_key(&upload.key)?;
        validate_part_number(part.part_number)?;
        self.0.presign_part(upload, part).await
    }

    async fn delete_prefix(&self, prefix: &str) -> Result<(), Error> {
        validate_prefix(prefix)?;
        self.0.delete_prefix(prefix).await
    }
}

/// Metadata for one stored file returned by Storage::list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInfo {
    pub key: String,
    /// The file's size in bytes.
    pub size: u64,
}

/// The expected size and content hash of an upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expected {
    /// Exact size of the file in bytes.
    pub size: u64,
    /// Lowercase hex SHA-256 digest of the file (64 characters).
    pub sha256: String,
}

/// A request to presign for a client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Presign {
    /// A single PutObject request.
    Put {
        /// Destination key.
        key: String,
        /// Exact body size in bytes; signed as Content-Length.
        size: u64,
        /// Lowercase hex SHA-256; sent base64-encoded as x-amz-checksum-sha256.
        sha256: String,
        /// How long the URL stays valid.
        expires_in: Duration,
    },
    /// A GetObject request.
    Get {
        /// Source key.
        key: String,
        /// How long the URL stays valid.
        expires_in: Duration,
    },
    /// One UploadPart request for a multipart upload.
    UploadPart {
        /// The upload this part belongs to.
        upload: MultipartUpload,
        /// Part number, 1-based.
        part_number: u32,
        /// Exact part size in bytes; signed as Content-Length.
        size: u64,
        /// Lowercase hex SHA-256 of the part; sent base64-encoded.
        sha256: String,
        /// How long the URL stays valid.
        expires_in: Duration,
    },
}

impl Presign {
    /// Check the request's key, upload id, part number, sha256 and lifetime.
    ///
    /// An UploadPart sha256 is optional (S3 accepts parts without a checksum)
    /// and is only checked when present.
    pub fn validate(&self) -> Result<(), Error> {
        match self {
            Self::Put {
                key,
                sha256,
                expires_in,
                ..
            } => {
                validate_key(key)?;
                validate_sha256(sha256)?;
                validate_expires_in(*expires_in)
            }
            Self::Get { key, expires_in } => {
                validate_key(key)?;
                validate_expires_in(*expires_in)
            }
            Self::UploadPart {
                upload,
                part_number,
                sha256,
                expires_in,
                ..
            } => {
                validate_key(&upload.key)?;
                if upload.upload_id.is_empty() {
                    return Err(Error::InvalidArgument {
                        field: "upload_id",
                        reason: "must not be empty",
                    });
                }
                validate_part_number(*part_number)?;
                if !sha256.is_empty() {
                    validate_sha256(sha256)?;
                }
                validate_expires_in(*expires_in)
            }
        }
    }
}

/// A signed HTTP request the client must send exactly as described.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresignedRequest {
    /// Absolute URL to send the request to.
    pub url: String,
    /// HTTP method, uppercase (for example "PUT" or "GET").
    pub method: &'static str,
    /// Headers covered by the signature that must be sent unchanged.
    pub headers: BTreeMap<String, String>,
}

/// An in-progress multipart upload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MultipartUpload {
    pub key: String,
    /// Backend upload identifier.
    pub upload_id: String,
    /// Expected final object size and hash, retained for verification on
    /// completion.
    pub expected: Expected,
}

/// Description of one part to presign.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartSpec {
    /// Part number, 1-based.
    pub part_number: u32,
    /// Exact size of the part in bytes.
    pub size: u64,
    /// Lowercase hex SHA-256 of the part.
    pub sha256: String,
}

/// Check that a file key is a safe, relative slash-separated path within bounds.
fn validate_key(key: &str) -> Result<(), Error> {
    check_length("key", key)?;

    if key.starts_with('/') || key.ends_with('/') {
        return Err(Error::InvalidKey {
            field: "key",
            reason: "must be a relative path without leading or trailing slashes",
        });
    }

    validate_segments("key", key)
}

/// Check that a prefix is within bounds and is a safe relative path.
///
/// The empty prefix is allowed (it matches every key). A single trailing slash
/// and normal slash-separated segments are allowed; leading slashes, backslashes,
/// NUL bytes, empty segments, and `.` or `..` segments are rejected.
fn validate_prefix(prefix: &str) -> Result<(), Error> {
    check_length("prefix", prefix)?;

    if prefix.is_empty() {
        return Ok(());
    }

    if prefix.starts_with('/') {
        return Err(Error::InvalidKey {
            field: "prefix",
            reason: "must be a relative path without a leading slash",
        });
    }

    validate_segments("prefix", prefix.strip_suffix('/').unwrap_or(prefix))
}

/// Reject backslashes, NUL bytes, empty segments and `.` or `..` segments in a
/// slash-separated path.
fn validate_segments(field: &'static str, value: &str) -> Result<(), Error> {
    if value.contains('\\') || value.contains('\0') {
        return Err(Error::InvalidKey {
            field,
            reason: "must not contain backslashes or NUL bytes",
        });
    }

    for segment in value.split('/') {
        if segment.is_empty() {
            return Err(Error::InvalidKey {
                field,
                reason: "must not contain empty path segments",
            });
        }

        if segment == "." || segment == ".." {
            return Err(Error::InvalidKey {
                field,
                reason: "must not contain '.' or '..' path segments",
            });
        }

        if segment == RESERVED_SEGMENT {
            return Err(Error::InvalidKey {
                field,
                reason: "must not contain the reserved '.mttx-multipart' path segment",
            });
        }
    }

    Ok(())
}

/// Check that a sha256 string is 64 lowercase hex characters.
pub fn validate_sha256(sha256: &str) -> Result<(), Error> {
    if sha256.len() != 64
        || !sha256
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(Error::InvalidArgument {
            field: "sha256",
            reason: "must be 64 lowercase hexadecimal characters",
        });
    }

    Ok(())
}

/// Check an upload's expected size and hash shape.
fn validate_expected(expect: &Expected) -> Result<(), Error> {
    validate_sha256(&expect.sha256)
}

/// Check that a multipart part number is in the valid S3 range.
fn validate_part_number(part_number: u32) -> Result<(), Error> {
    if !(1..=MAX_PART_NUMBER).contains(&part_number) {
        return Err(Error::InvalidArgument {
            field: "part_number",
            reason: "must be between 1 and 10000",
        });
    }

    Ok(())
}

/// Check that a signed URL lifetime is acceptable to S3.
fn validate_expires_in(expires_in: Duration) -> Result<(), Error> {
    let seconds = expires_in.as_secs();
    if seconds == 0 {
        return Err(Error::InvalidArgument {
            field: "expires_in",
            reason: "must be at least one second",
        });
    }
    if seconds > MAX_PRESIGN_SECONDS {
        return Err(Error::InvalidArgument {
            field: "expires_in",
            reason: "must be at most 7 days",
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
    EmptyKey { field: &'static str },
    /// A key or prefix exceeded the shared byte limit.
    KeyTooLong {
        field: &'static str,
        bytes: usize,
        max: usize,
    },
    /// A key was not a safe relative path.
    InvalidKey {
        field: &'static str,
        reason: &'static str,
    },
    /// An argument was malformed.
    InvalidArgument {
        field: &'static str,
        reason: &'static str,
    },
    /// The uploaded bytes had a different size than expected.
    SizeMismatch { expected: u64, actual: u64 },
    /// The uploaded bytes had a different SHA-256 than expected.
    HashMismatch { expected: String, actual: String },
    /// The backend cannot perform this operation.
    Unsupported { operation: &'static str },
    /// The requested object or resource does not exist.
    NotFound { key: String },
    /// The backend failed to configure or execute an operation.
    Backend {
        operation: &'static str,
        source: Box<dyn StdError + Send + Sync>,
    },
}

impl Error {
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
            Self::InvalidArgument { field, reason } => write!(f, "{field} {reason}"),
            Self::SizeMismatch { expected, actual } => {
                write!(f, "size mismatch: expected {expected} bytes, got {actual}")
            }
            Self::HashMismatch { expected, actual } => {
                write!(f, "sha256 mismatch: expected {expected}, got {actual}")
            }
            Self::Unsupported { operation } => {
                write!(f, "storage backend does not support {operation}")
            }
            Self::NotFound { key } => write!(f, "storage object '{key}' does not exist"),
            Self::Backend { operation, source } => write!(f, "{operation}: {source}"),
        }
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Backend { source, .. } => Some(source.as_ref()),
            Self::EmptyKey { .. }
            | Self::KeyTooLong { .. }
            | Self::InvalidKey { .. }
            | Self::InvalidArgument { .. }
            | Self::SizeMismatch { .. }
            | Self::HashMismatch { .. }
            | Self::Unsupported { .. }
            | Self::NotFound { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Error, MAX_KEY_BYTES, validate_key, validate_prefix};

    #[test]
    fn keys_must_stay_inside_the_storage_root() {
        for key in [
            "",
            "/etc/passwd",
            "tenants/a/",
            "../escape",
            "tenants/../../escape",
            "tenants/./a",
            "tenants//a",
            "tenants\\..\\escape",
            "tenants/a\0b",
            "..",
            ".",
            "tenants/a/.mttx-multipart/upload",
        ] {
            assert!(
                matches!(validate_key(key), Err(Error::InvalidKey { .. })),
                "{key:?} should be rejected"
            );
        }
        for key in ["a", "tenants/a/files/sha256/abc", "a/..b/c..", "a/.hidden"] {
            assert!(validate_key(key).is_ok(), "{key:?} should be accepted");
        }
    }

    #[test]
    fn keys_are_limited_to_1024_bytes() {
        let longest = "a".repeat(MAX_KEY_BYTES);
        assert!(validate_key(&longest).is_ok());
        assert!(matches!(
            validate_key(&format!("{longest}a")),
            Err(Error::KeyTooLong { bytes: 1025, .. })
        ));
        // The limit is in bytes: 342 three-byte characters is 1026 bytes.
        assert!(matches!(
            validate_key(&"€".repeat(342)),
            Err(Error::KeyTooLong { .. })
        ));
    }

    #[test]
    fn prefixes_may_be_empty_or_end_with_a_slash() {
        for prefix in ["", "tenants/", "tenants/a/", "tenants/a"] {
            assert!(
                validate_prefix(prefix).is_ok(),
                "{prefix:?} should be accepted"
            );
        }
        for prefix in [
            "/",
            "/tenants/",
            "../",
            "tenants/../",
            "tenants//",
            "a\\b/",
            "a\0/",
        ] {
            assert!(
                matches!(validate_prefix(prefix), Err(Error::InvalidKey { .. })),
                "{prefix:?} should be rejected"
            );
        }
    }
}
