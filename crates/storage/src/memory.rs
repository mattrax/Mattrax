//! An in-memory file store for tests and the simulation. Like the filesystem
//! backend it signs no URLs and has no multipart uploads.

use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use bytes::Bytes;
use futures_core::stream::BoxStream;
use futures_util::StreamExt as _;
use sha2::{Digest as _, Sha256};

use crate::{
    Error, Expected, FileInfo, MultipartUpload, PartSpec, Presign, PresignedRequest, Storage,
    UploadedPart, validate_expected, validate_key, validate_prefix,
};

/// An in-memory [`Storage`]. Built with [`MemoryStorage::refusing`], it can be
/// armed to refuse every `put` whose key contains a fragment, to test failures.
#[derive(Default)]
pub struct MemoryStorage {
    files: tokio::sync::Mutex<BTreeMap<String, Vec<u8>>>,
    refused_fragment: Option<&'static str>,
    armed: AtomicBool,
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
        mut body: BoxStream<'_, io::Result<Bytes>>,
        expect: Expected,
    ) -> Result<(), Error> {
        validate_key(key)?;
        validate_expected(&expect)?;

        let mut bytes = Vec::new();
        let mut hasher = Sha256::new();
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(|error| Error::backend("read upload body", error))?;
            hasher.update(&chunk);
            bytes.extend_from_slice(&chunk);
        }

        let actual_size = bytes.len() as u64;
        if actual_size != expect.size {
            return Err(Error::SizeMismatch {
                expected: expect.size,
                actual: actual_size,
            });
        }
        let actual = hex::encode(hasher.finalize());
        if actual != expect.sha256 {
            return Err(Error::HashMismatch {
                expected: expect.sha256,
                actual,
            });
        }

        self.files.lock().await.insert(key.to_owned(), bytes);
        Ok(())
    }

    async fn presign(&self, request: Presign) -> Result<Option<PresignedRequest>, Error> {
        request.validate()?;
        Ok(None)
    }

    async fn multipart_create(
        &self,
        _key: &str,
        _expect: Expected,
    ) -> Result<MultipartUpload, Error> {
        Err(unsupported())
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

    async fn multipart_abort(&self, _upload: &MultipartUpload) -> Result<(), Error> {
        Err(unsupported())
    }

    async fn delete_prefix(&self, prefix: &str) -> Result<(), Error> {
        validate_prefix(prefix)?;
        self.files
            .lock()
            .await
            .retain(|key, _| !key.starts_with(prefix));
        Ok(())
    }
}
