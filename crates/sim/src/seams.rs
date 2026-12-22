//! The seams a world gives the server: a virtual clock, seeded entropy, an
//! in-memory file store, a background queue the world drains, and an egress
//! that refuses every call. A call to the network fails the trial, because the
//! world has no network.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use async_trait::async_trait;
use bytes::Bytes;
use futures_core::stream::BoxStream;
use mttx_api_backend::state::Spawner;
use mttx_domain::{Clock, Entropy, Timestamp};
use mttx_egress::{Egress, Policy, Request, SendFuture};
use mttx_storage::{
    Error as StorageError, Expected, FileInfo, MultipartUpload, PartSpec, Presign,
    PresignedRequest, Storage, UploadedPart,
};
use time::OffsetDateTime;

/// 2026-01-01T00:00:00Z. Every world's clock starts here.
const EPOCH_UNIX_SECONDS: i64 = 1_767_225_600;

/// One step of SplitMix64. Good enough to spread seeds; not for secrets outside
/// the simulation.
pub(crate) fn splitmix(mut value: u64) -> u64 {
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

pub(crate) const GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;

/// The clock: a fixed epoch plus the paused runtime's elapsed time, so timers
/// and state time can't drift apart.
#[derive(Debug)]
pub struct VirtualClock {
    started: tokio::time::Instant,
}

impl VirtualClock {
    pub fn new() -> Self {
        Self {
            started: tokio::time::Instant::now(),
        }
    }
}

impl Clock for VirtualClock {
    fn now(&self) -> Timestamp {
        let epoch = OffsetDateTime::from_unix_timestamp(EPOCH_UNIX_SECONDS)
            .expect("the simulation epoch is a valid timestamp");
        let elapsed = time::Duration::try_from(self.started.elapsed())
            .expect("simulated time fits in a time::Duration");
        Timestamp::from_offset_date_time(epoch + elapsed)
    }
}

/// Entropy drawn from one seed. Every world's draws happen in a fixed order on
/// one thread, so the same seed gives the same identifiers and secrets.
#[derive(Debug)]
pub struct SimEntropy {
    state: AtomicU64,
}

impl SimEntropy {
    pub fn new(seed: u64) -> Self {
        Self {
            state: AtomicU64::new(seed),
        }
    }
}

impl Entropy for SimEntropy {
    fn fill_bytes(&self, dst: &mut [u8]) {
        for chunk in dst.chunks_mut(8) {
            let word = splitmix(self.state.fetch_add(GAMMA, Ordering::Relaxed).wrapping_add(GAMMA));
            chunk.copy_from_slice(&word.to_le_bytes()[..chunk.len()]);
        }
    }
}

/// A task the server asked to run after its request.
pub type Task = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// Collects [`ApiState::spawn`](mttx_api_backend::state::ApiState::spawn) work.
/// The world drains it after every step, so no background work outlives a step.
#[derive(Default)]
#[expect(
    clippy::disallowed_types,
    reason = "the queue is locked only to push or take tasks, never across an await"
)]
pub struct Background {
    tasks: Mutex<Vec<Task>>,
}

impl Spawner for Background {
    fn spawn(&self, task: Task) {
        self.tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(task);
    }
}

impl Background {
    /// Runs queued work, and any work it queues, until none is left.
    pub async fn settle(&self) {
        loop {
            let tasks = std::mem::take(&mut *self.tasks.lock().unwrap_or_else(PoisonError::into_inner));
            if tasks.is_empty() {
                return;
            }
            for task in tasks {
                task.await;
            }
        }
    }
}

/// An egress that answers every call with an error. The world has no network,
/// so any outbound call from the server fails the step it happens in.
#[derive(Debug, Default)]
pub struct RefuseEgress;

impl Egress for RefuseEgress {
    fn send(&self, _policy: Policy, request: Request) -> SendFuture<'_> {
        Box::pin(async move {
            Err(mttx_egress::Error::new(format!(
                "the simulation has no network: {} {}",
                request.method, request.url
            )))
        })
    }
}

/// An in-memory file store. Uploads and presigned URLs aren't used by the
/// simulation, so those return an error.
#[derive(Debug, Default)]
pub struct MemStorage {
    files: tokio::sync::Mutex<BTreeMap<String, Vec<u8>>>,
}

fn unsupported(operation: &'static str) -> StorageError {
    StorageError::backend(operation, std::io::Error::other("not used by the simulation"))
}

#[async_trait]
impl Storage for MemStorage {
    fn kind(&self) -> &'static str {
        "memory"
    }

    async fn health(&self) -> Result<(), StorageError> {
        Ok(())
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, StorageError> {
        Ok(self.files.lock().await.get(key).cloned())
    }

    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), StorageError> {
        self.files.lock().await.insert(key.to_owned(), bytes.to_vec());
        Ok(())
    }

    async fn delete(&self, key: &str) -> Result<bool, StorageError> {
        Ok(self.files.lock().await.remove(key).is_some())
    }

    async fn list(&self, prefix: &str) -> Result<Vec<FileInfo>, StorageError> {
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

    async fn head(&self, key: &str) -> Result<Option<u64>, StorageError> {
        Ok(self.files.lock().await.get(key).map(|bytes| bytes.len() as u64))
    }

    async fn put_verified(
        &self,
        _key: &str,
        _body: BoxStream<'_, std::io::Result<Bytes>>,
        _expect: Expected,
    ) -> Result<(), StorageError> {
        Err(unsupported("put_verified"))
    }

    async fn presign(&self, _request: Presign) -> Result<Option<PresignedRequest>, StorageError> {
        Ok(None)
    }

    async fn multipart_create(
        &self,
        _key: &str,
        _expect: Expected,
    ) -> Result<MultipartUpload, StorageError> {
        Err(unsupported("multipart_create"))
    }

    async fn presign_part(
        &self,
        _upload: &MultipartUpload,
        _part: PartSpec,
    ) -> Result<PresignedRequest, StorageError> {
        Err(unsupported("presign_part"))
    }

    async fn multipart_complete(
        &self,
        _upload: &MultipartUpload,
        _parts: &[UploadedPart],
    ) -> Result<(), StorageError> {
        Err(unsupported("multipart_complete"))
    }

    async fn multipart_abort(&self, _upload: &MultipartUpload) -> Result<(), StorageError> {
        Err(unsupported("multipart_abort"))
    }

    async fn delete_prefix(&self, prefix: &str) -> Result<(), StorageError> {
        self.files
            .lock()
            .await
            .retain(|key, _| !key.starts_with(prefix));
        Ok(())
    }
}
