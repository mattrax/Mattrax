//! An in-memory file store for tests and the simulation. It signs no URLs.
//! Multipart uploads are staged in memory and committed by
//! `multipart_finalize`, like the filesystem backend.

use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use async_trait::async_trait;
use bytes::Bytes;
use futures_core::stream::BoxStream;
use futures_util::StreamExt as _;
use mttx_domain::Timestamp;
use sha2::{Digest as _, Sha256};

use crate::{
    Error, Expected, FileInfo, MultipartUpload, PartSpec, Presign, PresignedRequest, Storage,
    UploadedPart, validate_expected, validate_key, validate_part_number, validate_prefix,
    validate_sha256,
};

/// An in-memory [`Storage`]. Built with [`MemoryStorage::refusing`], it can be
/// armed to refuse every `put` whose key contains a fragment, to test failures.
#[derive(Default)]
pub struct MemoryStorage {
    files: tokio::sync::Mutex<BTreeMap<String, Vec<u8>>>,
    uploads: tokio::sync::Mutex<BTreeMap<String, PendingUpload>>,
    next_upload: AtomicU64,
    refused_fragment: Option<&'static str>,
    armed: AtomicBool,
}

struct PendingUpload {
    key: String,
    created: Timestamp,
    parts: BTreeMap<u32, Vec<u8>>,
}

impl MemoryStorage {
    /// A store that refuses, once armed, every `put` whose key contains `fragment`.
    pub fn refusing(fragment: &'static str) -> Self {
        Self {
            refused_fragment: Some(fragment),
            ..Self::default()
        }
    }

    /// Start or stop refusing matching puts.
    pub fn arm(&self, armed: bool) {
        self.armed.store(armed, Ordering::SeqCst);
    }

    fn refuses(&self, key: &str) -> bool {
        self.armed.load(Ordering::SeqCst) && self.refused_fragment.is_some_and(|f| key.contains(f))
    }
}

fn unsupported() -> Error {
    Error::Unsupported {
        operation: "multipart upload",
    }
}

/// Read a body to its end, returning the bytes and their lowercase hex sha256.
async fn read_body(mut body: BoxStream<'_, io::Result<Bytes>>) -> Result<(Vec<u8>, String), Error> {
    let mut bytes = Vec::new();
    let mut hasher = Sha256::new();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|error| Error::backend("read upload body", error))?;
        hasher.update(&chunk);
        bytes.extend_from_slice(&chunk);
    }
    Ok((bytes, hex::encode(hasher.finalize())))
}

/// Check content against an expected size and sha256. An empty `expected_sha256`
/// skips the hash check.
fn check_content(
    bytes: &[u8],
    sha256: &str,
    size: u64,
    expected_sha256: &str,
) -> Result<(), Error> {
    let actual_size = bytes.len() as u64;
    if actual_size != size {
        return Err(Error::SizeMismatch {
            expected: size,
            actual: actual_size,
        });
    }
    if !expected_sha256.is_empty() && sha256 != expected_sha256 {
        return Err(Error::HashMismatch {
            expected: expected_sha256.to_owned(),
            actual: sha256.to_owned(),
        });
    }
    Ok(())
}

/// Concatenate a pending upload's parts in order and verify the result.
fn assemble(upload: &PendingUpload, expect: &Expected) -> Result<Vec<u8>, Error> {
    let contiguous =
        upload.parts.keys().enumerate().all(|(index, number)| {
            u32::try_from(index + 1).is_ok_and(|expected| expected == *number)
        });
    if upload.parts.is_empty() || !contiguous {
        return Err(Error::InvalidArgument {
            field: "parts",
            reason: "must be a contiguous sequence starting at 1",
        });
    }

    let bytes: Vec<u8> = upload.parts.values().flatten().copied().collect();
    let sha256 = hex::encode(Sha256::digest(&bytes));
    check_content(&bytes, &sha256, expect.size, &expect.sha256)?;
    Ok(bytes)
}

#[async_trait]
impl Storage for MemoryStorage {
    fn kind(&self) -> &'static str {
        "memory"
    }

    async fn health(&self) -> Result<(), Error> {
        Ok(())
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Error> {
        validate_key(key)?;
        Ok(self.files.lock().await.get(key).cloned())
    }

    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), Error> {
        validate_key(key)?;
        if self.refuses(key) {
            return Err(Error::backend(
                "put",
                io::Error::other("refused by the test"),
            ));
        }
        self.files
            .lock()
            .await
            .insert(key.to_owned(), bytes.to_vec());
        Ok(())
    }

    async fn delete(&self, key: &str) -> Result<bool, Error> {
        validate_key(key)?;
        Ok(self.files.lock().await.remove(key).is_some())
    }

    async fn list(&self, prefix: &str) -> Result<Vec<FileInfo>, Error> {
        validate_prefix(prefix)?;
        Ok(self
            .files
            .lock()
            .await
            .iter()
            .filter(|(key, _)| key.starts_with(prefix))
            .map(|(key, bytes)| FileInfo {
                key: key.clone(),
                size: bytes.len() as u64,
            })
            .collect())
    }

    async fn head(&self, key: &str) -> Result<Option<u64>, Error> {
        validate_key(key)?;
        Ok(self
            .files
            .lock()
            .await
            .get(key)
            .map(|bytes| bytes.len() as u64))
    }

    async fn put_verified(
        &self,
        key: &str,
        body: BoxStream<'_, io::Result<Bytes>>,
        expect: Expected,
    ) -> Result<(), Error> {
        validate_key(key)?;
        validate_expected(&expect)?;

        let (bytes, sha256) = read_body(body).await?;
        check_content(&bytes, &sha256, expect.size, &expect.sha256)?;

        self.files.lock().await.insert(key.to_owned(), bytes);
        Ok(())
    }

    async fn presign(&self, request: Presign) -> Result<Option<PresignedRequest>, Error> {
        request.validate()?;
        Ok(None)
    }

    async fn multipart_create(
        &self,
        key: &str,
        expect: Expected,
        now: Timestamp,
    ) -> Result<MultipartUpload, Error> {
        validate_key(key)?;
        validate_expected(&expect)?;

        let upload_id = format!("mem-{}", self.next_upload.fetch_add(1, Ordering::SeqCst));
        self.uploads.lock().await.insert(
            upload_id.clone(),
            PendingUpload {
                key: key.to_owned(),
                created: now,
                parts: BTreeMap::new(),
            },
        );

        Ok(MultipartUpload {
            key: key.to_owned(),
            upload_id,
            expected: expect,
        })
    }

    async fn multipart_put_part(
        &self,
        upload: &MultipartUpload,
        part: PartSpec,
        body: BoxStream<'_, io::Result<Bytes>>,
    ) -> Result<(), Error> {
        validate_key(&upload.key)?;
        validate_part_number(part.part_number)?;
        if !part.sha256.is_empty() {
            validate_sha256(&part.sha256)?;
        }

        let (bytes, sha256) = read_body(body).await?;
        check_content(&bytes, &sha256, part.size, &part.sha256)?;

        let mut uploads = self.uploads.lock().await;
        let pending = uploads
            .get_mut(&upload.upload_id)
            .filter(|pending| pending.key == upload.key)
            .ok_or_else(|| Error::NotFound {
                key: upload.key.clone(),
            })?;
        pending.parts.insert(part.part_number, bytes);
        Ok(())
    }

    async fn multipart_finalize(&self, key: &str, expect: &Expected) -> Result<bool, Error> {
        validate_key(key)?;
        validate_expected(expect)?;

        let mut uploads = self.uploads.lock().await;
        let ids: Vec<String> = uploads
            .iter()
            .filter(|(_, pending)| pending.key == key)
            .map(|(id, _)| id.clone())
            .collect();
        if ids.is_empty() {
            return Ok(false);
        }

        let mut candidates: Vec<PendingUpload> =
            ids.iter().filter_map(|id| uploads.remove(id)).collect();
        candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.created));

        let mut last_error = None;
        for candidate in &candidates {
            match assemble(candidate, expect) {
                Ok(bytes) => {
                    self.files.lock().await.insert(key.to_owned(), bytes);
                    return Ok(true);
                }
                Err(error) => last_error = Some(error),
            }
        }

        match last_error {
            Some(error) => Err(error),
            None => Ok(false),
        }
    }

    async fn multipart_abort_pending(&self, key: &str) -> Result<(), Error> {
        validate_key(key)?;
        self.uploads
            .lock()
            .await
            .retain(|_, pending| pending.key != key);
        Ok(())
    }

    async fn cleanup_pending(&self, before: Timestamp) -> Result<(), Error> {
        self.uploads
            .lock()
            .await
            .retain(|_, pending| pending.created >= before);
        Ok(())
    }

    async fn presign_part(
        &self,
        _upload: &MultipartUpload,
        _part: PartSpec,
    ) -> Result<PresignedRequest, Error> {
        Err(unsupported())
    }

    async fn multipart_complete(
        &self,
        _upload: &MultipartUpload,
        _parts: &[UploadedPart],
    ) -> Result<(), Error> {
        Err(unsupported())
    }

    async fn multipart_abort(&self, upload: &MultipartUpload) -> Result<(), Error> {
        validate_key(&upload.key)?;
        let mut uploads = self.uploads.lock().await;
        if uploads
            .get(&upload.upload_id)
            .is_some_and(|pending| pending.key == upload.key)
        {
            uploads.remove(&upload.upload_id);
        }
        Ok(())
    }

    async fn delete_prefix(&self, prefix: &str) -> Result<(), Error> {
        validate_prefix(prefix)?;
        self.files
            .lock()
            .await
            .retain(|key, _| !key.starts_with(prefix));
        self.uploads
            .lock()
            .await
            .retain(|_, pending| !pending.key.starts_with(prefix));
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::io;

    use bytes::Bytes;
    use futures_core::stream::BoxStream;
    use mttx_domain::Timestamp;
    use sha2::{Digest as _, Sha256};

    use crate::{Error, Expected, PartSpec, Storage};

    use super::MemoryStorage;

    fn at(seconds: i64) -> Timestamp {
        Timestamp::from_unix_timestamp(seconds).unwrap()
    }

    fn expected(bytes: &[u8]) -> Expected {
        Expected {
            size: bytes.len() as u64,
            sha256: hex::encode(Sha256::digest(bytes)),
        }
    }

    fn part(
        part_number: u32,
        bytes: &'static [u8],
    ) -> (PartSpec, BoxStream<'static, io::Result<Bytes>>) {
        let spec = PartSpec {
            part_number,
            size: bytes.len() as u64,
            sha256: hex::encode(Sha256::digest(bytes)),
        };
        let body = futures_util::stream::iter(vec![Ok(Bytes::from_static(bytes))]);
        (spec, Box::pin(body))
    }

    #[tokio::test]
    async fn finalize_commits_parts_in_part_number_order() {
        let storage = MemoryStorage::default();
        let key = "tenants/t1/files/sha256/whole";
        let upload = storage
            .multipart_create(key, expected(b"abcdef"), at(100))
            .await
            .unwrap();

        let (spec, body) = part(2, b"def");
        storage
            .multipart_put_part(&upload, spec, body)
            .await
            .unwrap();
        let (spec, body) = part(1, b"abc");
        storage
            .multipart_put_part(&upload, spec, body)
            .await
            .unwrap();

        assert!(
            storage
                .multipart_finalize(key, &expected(b"abcdef"))
                .await
                .unwrap()
        );
        assert_eq!(storage.get(key).await.unwrap(), Some(b"abcdef".to_vec()));
        assert!(
            !storage
                .multipart_finalize(key, &expected(b"abcdef"))
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn failed_finalize_commits_nothing_and_clears_the_pending_upload() {
        let storage = MemoryStorage::default();
        let key = "tenants/t1/files/sha256/bad";
        let upload = storage
            .multipart_create(key, expected(b"abcdef"), at(100))
            .await
            .unwrap();
        let (spec, body) = part(1, b"abc");
        storage
            .multipart_put_part(&upload, spec, body)
            .await
            .unwrap();
        let (spec, body) = part(3, b"def");
        storage
            .multipart_put_part(&upload, spec, body)
            .await
            .unwrap();

        let error = storage
            .multipart_finalize(key, &expected(b"abcdef"))
            .await
            .expect_err("a missing part should fail");
        assert!(matches!(error, Error::InvalidArgument { .. }));
        assert_eq!(storage.get(key).await.unwrap(), None);
        assert!(
            !storage
                .multipart_finalize(key, &expected(b"abcdef"))
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn part_checks_reject_wrong_size_and_hash() {
        let storage = MemoryStorage::default();
        let key = "tenants/t1/files/sha256/part";
        let upload = storage
            .multipart_create(key, expected(b"abc"), at(100))
            .await
            .unwrap();

        let spec = PartSpec {
            part_number: 1,
            size: 2,
            sha256: String::new(),
        };
        let body = futures_util::stream::iter(vec![Ok(Bytes::from_static(b"abc"))]);
        assert!(matches!(
            storage
                .multipart_put_part(&upload, spec, Box::pin(body))
                .await,
            Err(Error::SizeMismatch { .. })
        ));

        let spec = PartSpec {
            part_number: 1,
            size: 3,
            sha256: hex::encode(Sha256::digest(b"xyz")),
        };
        let body = futures_util::stream::iter(vec![Ok(Bytes::from_static(b"abc"))]);
        assert!(matches!(
            storage
                .multipart_put_part(&upload, spec, Box::pin(body))
                .await,
            Err(Error::HashMismatch { .. })
        ));
    }

    #[tokio::test]
    async fn cleanup_pending_removes_only_uploads_started_before_the_cutoff() {
        let storage = MemoryStorage::default();
        let old_key = "tenants/t1/files/sha256/old";
        let new_key = "tenants/t1/files/sha256/new";
        let old = storage
            .multipart_create(old_key, expected(b"a"), at(100))
            .await
            .unwrap();
        let (spec, body) = part(1, b"a");
        storage.multipart_put_part(&old, spec, body).await.unwrap();
        let new = storage
            .multipart_create(new_key, expected(b"b"), at(200))
            .await
            .unwrap();
        let (spec, body) = part(1, b"b");
        storage.multipart_put_part(&new, spec, body).await.unwrap();

        storage.cleanup_pending(at(150)).await.unwrap();

        assert!(
            !storage
                .multipart_finalize(old_key, &expected(b"a"))
                .await
                .unwrap()
        );
        assert!(
            storage
                .multipart_finalize(new_key, &expected(b"b"))
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn abort_pending_and_delete_prefix_remove_pending_uploads() {
        let storage = MemoryStorage::default();
        let aborted = "tenants/t1/files/sha256/aborted";
        let removed = "tenants/t2/files/sha256/removed";
        storage
            .multipart_create(aborted, expected(b"a"), at(100))
            .await
            .unwrap();
        storage
            .multipart_create(removed, expected(b"b"), at(100))
            .await
            .unwrap();

        storage.multipart_abort_pending(aborted).await.unwrap();
        storage.multipart_abort_pending(aborted).await.unwrap();
        assert!(
            !storage
                .multipart_finalize(aborted, &expected(b"a"))
                .await
                .unwrap()
        );

        storage.delete_prefix("tenants/t2/").await.unwrap();
        assert!(
            !storage
                .multipart_finalize(removed, &expected(b"b"))
                .await
                .unwrap()
        );
    }
}
