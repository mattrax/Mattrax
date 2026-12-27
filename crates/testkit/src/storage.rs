//! A storage backend that can be told to refuse uploads, for testing failures.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::stream::BoxStream;
use mttx_storage::{
    Error, Expected, FileInfo, MultipartUpload, PartSpec, Presign, PresignedRequest, Storage,
    UploadedPart,
};

/// Delegates to `inner`. While armed, `put` fails for keys containing `fragment`.
pub struct RefusingPuts {
    inner: Arc<dyn Storage>,
    fragment: &'static str,
    armed: AtomicBool,
}

impl RefusingPuts {
    pub fn new(inner: Arc<dyn Storage>, fragment: &'static str) -> Self {
        Self {
            inner,
            fragment,
            armed: AtomicBool::new(false),
        }
    }

    /// Start or stop refusing matching uploads.
    pub fn arm(&self, armed: bool) {
        self.armed.store(armed, Ordering::SeqCst);
    }
}

#[async_trait]
impl Storage for RefusingPuts {
    fn kind(&self) -> &'static str {
        self.inner.kind()
    }

    async fn health(&self) -> Result<(), Error> {
        self.inner.health().await
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Error> {
        self.inner.get(key).await
    }

    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), Error> {
        if self.armed.load(Ordering::SeqCst) && key.contains(self.fragment) {
            return Err(Error::backend(
                "put",
                std::io::Error::other("refused by the test"),
            ));
        }
        self.inner.put(key, bytes).await
    }

    async fn delete(&self, key: &str) -> Result<bool, Error> {
        self.inner.delete(key).await
    }

    async fn list(&self, prefix: &str) -> Result<Vec<FileInfo>, Error> {
        self.inner.list(prefix).await
    }

    async fn head(&self, key: &str) -> Result<Option<u64>, Error> {
        self.inner.head(key).await
    }

    async fn put_verified(
        &self,
        key: &str,
        body: BoxStream<'_, std::io::Result<Bytes>>,
        expect: Expected,
    ) -> Result<(), Error> {
        self.inner.put_verified(key, body, expect).await
    }

    async fn presign(&self, request: Presign) -> Result<Option<PresignedRequest>, Error> {
        self.inner.presign(request).await
    }

    async fn multipart_create(
        &self,
        key: &str,
        expect: Expected,
    ) -> Result<MultipartUpload, Error> {
        self.inner.multipart_create(key, expect).await
    }

    async fn presign_part(
        &self,
        upload: &MultipartUpload,
        part: PartSpec,
    ) -> Result<PresignedRequest, Error> {
        self.inner.presign_part(upload, part).await
    }

    async fn multipart_complete(
        &self,
        upload: &MultipartUpload,
        parts: &[UploadedPart],
    ) -> Result<(), Error> {
        self.inner.multipart_complete(upload, parts).await
    }

    async fn multipart_abort(&self, upload: &MultipartUpload) -> Result<(), Error> {
        self.inner.multipart_abort(upload).await
    }

    async fn delete_prefix(&self, prefix: &str) -> Result<(), Error> {
        self.inner.delete_prefix(prefix).await
    }
}
