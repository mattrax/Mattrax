use async_trait::async_trait;
use bytes::Bytes;
use futures_core::stream::BoxStream;
use std::collections::BTreeMap;
use std::error::Error as StdError;
use std::fmt;
use std::time::Duration;
pub const MAX_KEY_BYTES: usize = 1024;
pub const MAX_PART_NUMBER: u32 = 10_000;
pub const MAX_PRESIGN_SECONDS: u64 = 604_800;
const REASON_BACKSLASH: &str = "must not contain backslashes or NUL bytes";
const REASON_DOT_SEGMENT: &str = "must not contain '.' or '..' path segments";
const REASON_KEY_SLASHES: &str = "must be a relative path without leading or trailing slashes";
const REASON_PREFIX_SLASH: &str = "must be a relative path without a leading slash";
const REASON_SHA256: &str = "must be 64 lowercase hexadecimal characters";
const REASON_PART_NUMBER: &str = "must be between 1 and 10000";
const REASON_EXPIRES_MIN: &str = "must be at least one second";
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub presigned_requests: bool,
    pub multipart: bool,
}
impl Capabilities {
    const fn new(presigned_requests: bool, multipart: bool) -> Self {
        Self {
            presigned_requests,
            multipart,
        }
    }
    pub const FILESYSTEM: Self = Self::new(false, false);
    pub const S3: Self = Self::new(true, true);
}
#[async_trait]
pub trait Storage: Send + Sync {
    fn kind(&self) -> &'static str;
    fn capabilities(&self) -> Capabilities;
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
    fn presign(&self, request: Presign) -> Result<Option<PresignedRequest>, Error>;
    async fn multipart_create(&self, key: &str, expect: Expected)
    -> Result<MultipartUpload, Error>;
    fn presign_part(
        &self,
        upload: &MultipartUpload,
        part: PartSpec,
    ) -> Result<PresignedRequest, Error>;
    async fn multipart_complete(
        &self,
        upload: &MultipartUpload,
        parts: &[UploadedPart],
    ) -> Result<(), Error>;
    async fn multipart_abort(&self, upload: &MultipartUpload) -> Result<(), Error>;
    async fn delete_prefix(&self, prefix: &str) -> Result<(), Error>;
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInfo {
    pub key: String,
    pub size: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expected {
    pub size: u64,
    pub sha256: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Presign {
    Put {
        key: String,
        size: u64,
        sha256: String,
        expires_in: Duration,
    },
    Get {
        key: String,
        expires_in: Duration,
    },
    UploadPart {
        upload: MultipartUpload,
        part_number: u32,
        size: u64,
        sha256: String,
        expires_in: Duration,
    },
}
impl Presign {
    pub fn validate(
        &self,
        allow_empty_part_sha256: bool,
        require_upload_id: bool,
    ) -> Result<(), Error> {
        let (key, sha256, part) = match self {
            Self::Put { key, sha256, .. } => (key, Some(sha256.as_str()), None),
            Self::Get { key, .. } => (key, None, None),
            Self::UploadPart {
                upload,
                part_number,
                sha256,
                ..
            } => (
                &upload.key,
                (!allow_empty_part_sha256 || !sha256.is_empty()).then_some(sha256.as_str()),
                Some((&upload.upload_id, *part_number)),
            ),
        };
        let expires_in = match self {
            Self::Put { expires_in, .. }
            | Self::Get { expires_in, .. }
            | Self::UploadPart { expires_in, .. } => expires_in,
        };
        validate_key(key)?;
        if let Some((upload_id, part_number)) = part {
            if require_upload_id && upload_id.is_empty() {
                return Err(invalid_argument("upload_id", "must not be empty"));
            }
            validate_part_number(part_number)?;
        }
        if let Some(sha256) = sha256 {
            validate_sha256(sha256)?;
        }
        validate_expires_in(*expires_in)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresignedRequest {
    pub url: String,
    pub method: &'static str,
    pub headers: BTreeMap<String, String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MultipartUpload {
    pub key: String,
    pub upload_id: String,
    pub expected: Expected,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartSpec {
    pub part_number: u32,
    pub size: u64,
    pub sha256: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadedPart {
    pub part_number: u32,
    pub etag: String,
}
fn invalid_key(field: &'static str, reason: &'static str) -> Error {
    Error::InvalidKey { field, reason }
}
fn invalid_argument(field: &'static str, reason: &'static str) -> Error {
    Error::InvalidArgument { field, reason }
}
fn validate_segments(field: &'static str, value: &str) -> Result<(), Error> {
    if value.contains(['\\', '\0']) {
        return Err(invalid_key(field, REASON_BACKSLASH));
    }
    for segment in value.split('/') {
        if segment.is_empty() {
            return Err(invalid_key(field, "must not contain empty path segments"));
        }
        if segment == "." || segment == ".." {
            return Err(invalid_key(field, REASON_DOT_SEGMENT));
        }
    }
    Ok(())
}
pub fn validate_key(key: &str) -> Result<(), Error> {
    check_length("key", key)?;
    if key.starts_with('/') || key.ends_with('/') {
        return Err(invalid_key("key", REASON_KEY_SLASHES));
    }
    validate_segments("key", key)
}
pub fn validate_prefix(prefix: &str) -> Result<(), Error> {
    check_length("prefix", prefix)?;
    if prefix.is_empty() {
        return Ok(());
    }
    if prefix.starts_with('/') {
        return Err(invalid_key("prefix", REASON_PREFIX_SLASH));
    }
    validate_segments("prefix", prefix.strip_suffix('/').unwrap_or(prefix))
}
pub fn validate_sha256(sha256: &str) -> Result<(), Error> {
    if sha256.len() != 64
        || !sha256
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(invalid_argument("sha256", REASON_SHA256));
    }
    Ok(())
}
pub fn validate_expected(expect: &Expected) -> Result<(), Error> {
    validate_sha256(&expect.sha256)
}
pub fn validate_part_number(part_number: u32) -> Result<(), Error> {
    if !(1..=MAX_PART_NUMBER).contains(&part_number) {
        return Err(invalid_argument("part_number", REASON_PART_NUMBER));
    }
    Ok(())
}
pub fn validate_expires_in(expires_in: Duration) -> Result<(), Error> {
    let seconds = expires_in.as_secs();
    if seconds == 0 {
        return Err(invalid_argument("expires_in", REASON_EXPIRES_MIN));
    }
    if seconds > MAX_PRESIGN_SECONDS {
        return Err(invalid_argument("expires_in", "must be at most 7 days"));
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
#[derive(Debug)]
pub enum Error {
    EmptyKey {
        field: &'static str,
    },
    KeyTooLong {
        field: &'static str,
        bytes: usize,
        max: usize,
    },
    InvalidKey {
        field: &'static str,
        reason: &'static str,
    },
    InvalidArgument {
        field: &'static str,
        reason: &'static str,
    },
    SizeMismatch {
        expected: u64,
        actual: u64,
    },
    HashMismatch {
        expected: String,
        actual: String,
    },
    Unsupported {
        operation: &'static str,
    },
    NotFound {
        key: String,
    },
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
            Self::InvalidKey { field, reason } | Self::InvalidArgument { field, reason } => {
                write!(f, "{field} {reason}")
            }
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
            _ => None,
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
