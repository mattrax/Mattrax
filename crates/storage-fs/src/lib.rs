//! Filesystem implementation of Mattrax file storage.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use mttx_storage::{
    Error, Expected, FileInfo, MultipartUpload, PartSpec, Presign, PresignedRequest, Storage,
    UploadedPart, validate_expected, validate_expires_in, validate_key, validate_part_number,
    validate_prefix, validate_sha256,
};
use sha2::{Digest, Sha256};
use tokio::fs;
use tokio::io::AsyncWriteExt;

/// File storage rooted at a local directory.
#[derive(Clone, Debug)]
pub struct FsStorage {
    root: Arc<PathBuf>,
}

impl FsStorage {
    /// Parses an fs://path or file://path URL, creating the directory if needed.
    pub fn from_url(url: &str) -> Result<Self, Error> {
        let path = url
            .strip_prefix("fs://")
            .or_else(|| url.strip_prefix("file://"))
            .or_else(|| url.strip_prefix("fs:"))
            .or_else(|| url.strip_prefix("file:"))
            .ok_or_else(|| {
                Error::backend(
                    "configure filesystem storage",
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "filesystem storage URL must start with fs:// or file://",
                    ),
                )
            })?;

        if path.is_empty() {
            return Err(Error::backend(
                "configure filesystem storage",
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "filesystem storage URL must include a directory path",
                ),
            ));
        }

        let root = PathBuf::from(path);
        std::fs::create_dir_all(&root)
            .map_err(|error| Error::backend("create filesystem storage directory", error))?;

        let metadata = std::fs::metadata(&root)
            .map_err(|error| Error::backend("inspect filesystem storage directory", error))?;
        if !metadata.is_dir() {
            return Err(Error::backend(
                "configure filesystem storage",
                io::Error::new(
                    io::ErrorKind::NotADirectory,
                    format!("'{}' is not a directory", root.display()),
                ),
            ));
        }

        let root = std::fs::canonicalize(&root)
            .map_err(|error| Error::backend("resolve filesystem storage directory", error))?;

        Ok(Self {
            root: Arc::new(root),
        })
    }

    fn path_for(&self, key: &str) -> PathBuf {
        let mut path = self.root.as_ref().clone();
        path.extend(key.split('/'));
        path
    }
}

#[async_trait]
impl Storage for FsStorage {
    fn kind(&self) -> &'static str {
        "fs"
    }

    async fn health(&self) -> Result<(), Error> {
        let metadata = fs::metadata(self.root.as_ref())
            .await
            .map_err(|error| Error::backend("check filesystem storage", error))?;

        if !metadata.is_dir() {
            return Err(Error::backend(
                "check filesystem storage",
                io::Error::new(
                    io::ErrorKind::NotADirectory,
                    format!("'{}' is not a directory", self.root.display()),
                ),
            ));
        }

        Ok(())
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, Error> {
        validate_key(key)?;
        let path = self.path_for(key);

        match fs::read(&path).await {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(Error::backend("read from filesystem storage", error)),
        }
    }

    async fn put(&self, key: &str, bytes: &[u8]) -> Result<(), Error> {
        validate_key(key)?;
        let path = self.path_for(key);
        let parent = path.parent().ok_or_else(|| {
            Error::backend(
                "write to filesystem storage",
                invalid_input("key has no parent directory"),
            )
        })?;
        fs::create_dir_all(parent)
            .await
            .map_err(|error| Error::backend("create filesystem storage directory", error))?;

        let (temp_path, mut file) = create_temp_file(parent)
            .await
            .map_err(|error| Error::backend("create temporary filesystem storage file", error))?;
        if let Err(error) = file.write_all(bytes).await {
            cleanup_temp(&temp_path, file).await;
            return Err(Error::backend("write to filesystem storage", error));
        }
        if let Err(error) = file.flush().await {
            cleanup_temp(&temp_path, file).await;
            return Err(Error::backend("flush filesystem storage file", error));
        }
        drop(file);
        if let Err(error) = fs::rename(&temp_path, &path).await {
            let _ = fs::remove_file(&temp_path).await;
            return Err(Error::backend(
                "move filesystem storage file into place",
                error,
            ));
        }
        Ok(())
    }

    async fn delete(&self, key: &str) -> Result<bool, Error> {
        validate_key(key)?;
        let path = self.path_for(key);

        match fs::remove_file(&path).await {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(Error::backend("delete from filesystem storage", error)),
        }
    }

    async fn list(&self, prefix: &str) -> Result<Vec<FileInfo>, Error> {
        validate_prefix(prefix)?;

        let root = Arc::clone(&self.root);
        let prefix = prefix.to_owned();
        tokio::task::spawn_blocking(move || walk(root.as_ref(), &prefix))
            .await
            .map_err(|error| Error::backend("list filesystem storage", error))?
            .map_err(|error| Error::backend("list filesystem storage", error))
    }

    async fn head(&self, key: &str) -> Result<Option<u64>, Error> {
        validate_key(key)?;
        let path = self.path_for(key);

        match fs::metadata(&path).await {
            Ok(metadata) if metadata.is_file() => Ok(Some(metadata.len())),
            Ok(_) => Ok(None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(Error::backend("inspect filesystem storage file", error)),
        }
    }

    async fn put_verified(
        &self,
        key: &str,
        mut body: BoxStream<'_, io::Result<Bytes>>,
        expect: Expected,
    ) -> Result<(), Error> {
        validate_key(key)?;
        validate_expected(&expect)?;

        let path = self.path_for(key);
        let parent = path.parent().ok_or_else(|| {
            Error::backend(
                "write to filesystem storage",
                invalid_input("key has no parent directory"),
            )
        })?;

        fs::create_dir_all(parent)
            .await
            .map_err(|error| Error::backend("create filesystem storage directory", error))?;

        let (temp_path, mut file) = create_temp_file(parent)
            .await
            .map_err(|error| Error::backend("create temporary filesystem storage file", error))?;

        let mut hasher = Sha256::new();
        let mut total: u64 = 0;

        loop {
            let next = body.next().await;
            let Some(chunk) = next else {
                break;
            };

            let chunk = match chunk {
                Ok(chunk) => chunk,
                Err(error) => {
                    cleanup_temp(&temp_path, file).await;
                    return Err(Error::backend("read upload body", error));
                }
            };

            let chunk_len = chunk.len() as u64;
            total = match total.checked_add(chunk_len) {
                Some(total) => total,
                None => {
                    cleanup_temp(&temp_path, file).await;
                    return Err(Error::SizeMismatch {
                        expected: expect.size,
                        actual: u64::MAX,
                    });
                }
            };

            if total > expect.size {
                cleanup_temp(&temp_path, file).await;
                return Err(Error::SizeMismatch {
                    expected: expect.size,
                    actual: total,
                });
            }

            if let Err(error) = file.write_all(&chunk).await {
                cleanup_temp(&temp_path, file).await;
                return Err(Error::backend("write to filesystem storage", error));
            }

            hasher.update(&chunk);
        }

        if total != expect.size {
            cleanup_temp(&temp_path, file).await;
            return Err(Error::SizeMismatch {
                expected: expect.size,
                actual: total,
            });
        }

        let actual = hex::encode(hasher.finalize());
        if actual != expect.sha256 {
            cleanup_temp(&temp_path, file).await;
            return Err(Error::HashMismatch {
                expected: expect.sha256,
                actual,
            });
        }

        if let Err(error) = file.flush().await {
            cleanup_temp(&temp_path, file).await;
            return Err(Error::backend("flush filesystem storage file", error));
        }
        drop(file);

        if let Err(error) = fs::rename(&temp_path, &path).await {
            let _ = fs::remove_file(&temp_path).await;
            return Err(Error::backend(
                "move filesystem storage file into place",
                error,
            ));
        }

        Ok(())
    }

    async fn presign(&self, request: Presign) -> Result<Option<PresignedRequest>, Error> {
        match request {
            Presign::Put {
                key,
                size: _,
                sha256,
                expires_in,
            } => {
                validate_key(&key)?;
                validate_sha256(&sha256)?;
                validate_expires_in(expires_in)?;
            }
            Presign::Get { key, expires_in } => {
                validate_key(&key)?;
                validate_expires_in(expires_in)?;
            }
            Presign::UploadPart {
                upload,
                part_number,
                size: _,
                sha256,
                expires_in,
            } => {
                validate_key(&upload.key)?;
                validate_part_number(part_number)?;
                validate_sha256(&sha256)?;
                validate_expires_in(expires_in)?;
            }
        }

        Ok(None)
    }

    async fn multipart_create(
        &self,
        key: &str,
        expect: Expected,
    ) -> Result<MultipartUpload, Error> {
        validate_key(key)?;
        validate_expected(&expect)?;
        Err(Error::Unsupported {
            operation: "multipart upload",
        })
    }

    async fn presign_part(
        &self,
        upload: &MultipartUpload,
        part: PartSpec,
    ) -> Result<PresignedRequest, Error> {
        validate_key(&upload.key)?;
        validate_part_number(part.part_number)?;
        validate_sha256(&part.sha256)?;
        Err(Error::Unsupported {
            operation: "multipart upload",
        })
    }

    async fn multipart_complete(
        &self,
        upload: &MultipartUpload,
        _parts: &[UploadedPart],
    ) -> Result<(), Error> {
        validate_key(&upload.key)?;
        Err(Error::Unsupported {
            operation: "multipart upload",
        })
    }

    async fn multipart_abort(&self, upload: &MultipartUpload) -> Result<(), Error> {
        validate_key(&upload.key)?;
        Err(Error::Unsupported {
            operation: "multipart upload",
        })
    }

    async fn delete_prefix(&self, prefix: &str) -> Result<(), Error> {
        validate_prefix(prefix)?;

        if prefix.is_empty() {
            let mut entries = match fs::read_dir(self.root.as_ref()).await {
                Ok(entries) => entries,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(error) => {
                    return Err(Error::backend("list filesystem storage directory", error));
                }
            };

            while let Some(entry) = entries
                .next_entry()
                .await
                .map_err(|error| Error::backend("list filesystem storage directory", error))?
            {
                let path = entry.path();
                let file_type = entry
                    .file_type()
                    .await
                    .map_err(|error| Error::backend("inspect filesystem storage entry", error))?;
                let result = if file_type.is_dir() {
                    fs::remove_dir_all(&path).await
                } else {
                    fs::remove_file(&path).await
                };
                match result {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => {
                        return Err(Error::backend("delete filesystem storage prefix", error));
                    }
                }
            }

            return Ok(());
        }

        let trimmed = prefix.strip_suffix('/').unwrap_or(prefix);
        let path = self.path_for(trimmed);

        // Key/prefix validation makes this redundant, but keep the invariant
        // explicit: the target must stay under the configured root.
        if !path.starts_with(self.root.as_ref()) {
            return Err(Error::InvalidKey {
                field: "prefix",
                reason: "must resolve within the storage root",
            });
        }

        match fs::metadata(&path).await {
            Ok(metadata) => {
                let result = if metadata.is_dir() {
                    fs::remove_dir_all(&path).await
                } else {
                    fs::remove_file(&path).await
                };
                match result {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                    Err(error) => Err(Error::backend("delete filesystem storage prefix", error)),
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(Error::backend("inspect filesystem storage prefix", error)),
        }
    }
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const TEMP_PREFIX: &str = ".mttx-tmp-";

async fn create_temp_file(directory: &Path) -> io::Result<(PathBuf, fs::File)> {
    for _ in 0..100 {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!("{TEMP_PREFIX}{}-{counter}", std::process::id()));

        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await
        {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a temporary storage file",
    ))
}

async fn cleanup_temp(path: &Path, file: fs::File) {
    drop(file);
    let _ = fs::remove_file(path).await;
}

fn invalid_input(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn walk(root: &Path, prefix: &str) -> io::Result<Vec<FileInfo>> {
    let mut files = Vec::new();
    let mut directories = vec![(String::new(), root.to_path_buf())];

    while let Some((relative, directory)) = directories.pop() {
        for entry in std::fs::read_dir(&directory)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            let name = entry.file_name().into_string().map_err(|name| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "storage entry name is not valid UTF-8: {}",
                        name.to_string_lossy()
                    ),
                )
            })?;

            if name.starts_with(TEMP_PREFIX) {
                continue;
            }

            let key = if relative.is_empty() {
                name
            } else {
                format!("{relative}/{name}")
            };

            if file_type.is_dir() {
                directories.push((key, entry.path()));
            } else if file_type.is_file() && key.starts_with(prefix) {
                files.push(FileInfo {
                    key,
                    size: entry.metadata()?.len(),
                });
            }
        }
    }

    files.sort_by(|left, right| left.key.cmp(&right.key));
    Ok(files)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::io;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use bytes::Bytes;
    use mttx_storage::{
        Error, Expected, MultipartUpload, PartSpec, Presign, Storage, UploadedPart,
    };
    use sha2::{Digest, Sha256};

    use super::FsStorage;

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempRoot {
        path: PathBuf,
    }

    impl TempRoot {
        fn new() -> Self {
            let counter = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "mttx-storage-fs-test-{}-{counter}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            Self { path }
        }

        fn storage(&self) -> FsStorage {
            FsStorage::from_url(&format!("fs://{}", self.path.display()))
                .expect("filesystem storage should initialize")
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn hash(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }

    fn stream(chunks: Vec<&'static [u8]>) -> impl futures_util::Stream<Item = io::Result<Bytes>> {
        futures_util::stream::iter(
            chunks
                .into_iter()
                .map(|chunk| Ok(Bytes::from_static(chunk)))
                .collect::<Vec<_>>(),
        )
    }

    fn has_temp_files(root: &std::path::Path) -> bool {
        let mut directories = vec![root.to_path_buf()];
        while let Some(directory) = directories.pop() {
            let Ok(entries) = std::fs::read_dir(&directory) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                if name.to_string_lossy().starts_with(".mttx-tmp-") {
                    return true;
                }
                if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                    directories.push(entry.path());
                }
            }
        }
        false
    }

    #[tokio::test]
    async fn put_verified_writes_file_and_head_reports_size() {
        let root = TempRoot::new();
        let storage = root.storage();
        let key = "tenants/t1/files/sha256/abc";
        let data = b"hello world";

        storage
            .put_verified(
                key,
                Box::pin(stream(vec![b"hello ", b"world"])),
                Expected {
                    size: data.len() as u64,
                    sha256: hash(data),
                },
            )
            .await
            .expect("verified put should succeed");

        assert_eq!(
            storage.get(key).await.expect("get should succeed"),
            Some(data.to_vec())
        );
        assert_eq!(
            storage.head(key).await.expect("head should succeed"),
            Some(data.len() as u64)
        );
        assert_eq!(
            storage
                .head("tenants/t1/files/sha256/missing")
                .await
                .expect("head should succeed"),
            None
        );
    }

    #[tokio::test]
    async fn put_verified_hash_mismatch_leaves_nothing() {
        let root = TempRoot::new();
        let storage = root.storage();
        let key = "tenants/t1/files/sha256/badhash";
        let data = b"hello world";

        let error = storage
            .put_verified(
                key,
                Box::pin(stream(vec![b"hello ", b"world"])),
                Expected {
                    size: data.len() as u64,
                    sha256: hash(b"different"),
                },
            )
            .await
            .expect_err("hash mismatch should fail");

        assert!(matches!(error, Error::HashMismatch { .. }));
        assert_eq!(storage.get(key).await.expect("get should succeed"), None);
        assert!(
            storage
                .list(key)
                .await
                .expect("list should succeed")
                .is_empty()
        );
        assert!(!has_temp_files(root.path.as_path()));
    }

    #[tokio::test]
    async fn put_verified_size_mismatch_leaves_nothing() {
        let root = TempRoot::new();
        let storage = root.storage();
        let data = b"hello world";

        let short_key = "tenants/t1/files/sha256/short";
        let error = storage
            .put_verified(
                short_key,
                Box::pin(stream(vec![b"hello ", b"world"])),
                Expected {
                    size: data.len() as u64 + 1,
                    sha256: hash(data),
                },
            )
            .await
            .expect_err("short body should fail");
        assert!(matches!(error, Error::SizeMismatch { .. }));
        assert_eq!(
            storage.get(short_key).await.expect("get should succeed"),
            None
        );

        let long_key = "tenants/t1/files/sha256/long";
        let error = storage
            .put_verified(
                long_key,
                Box::pin(stream(vec![b"hello ", b"world"])),
                Expected {
                    size: data.len() as u64 - 1,
                    sha256: hash(data),
                },
            )
            .await
            .expect_err("long body should fail");
        assert!(matches!(error, Error::SizeMismatch { .. }));
        assert_eq!(
            storage.get(long_key).await.expect("get should succeed"),
            None
        );
        assert!(!has_temp_files(root.path.as_path()));
    }

    #[tokio::test]
    async fn delete_prefix_removes_directory_recursively_and_is_idempotent() {
        let root = TempRoot::new();
        let storage = root.storage();

        storage
            .put("tenants/a/files/sha256/1", b"one")
            .await
            .expect("put should succeed");
        storage
            .put("tenants/a/configs/sha256/2.json", b"two")
            .await
            .expect("put should succeed");
        storage
            .put("tenants/b/files/sha256/3", b"three")
            .await
            .expect("put should succeed");

        storage
            .delete_prefix("tenants/a/")
            .await
            .expect("delete_prefix should succeed");
        assert!(
            storage
                .list("tenants/a/")
                .await
                .expect("list should succeed")
                .is_empty()
        );
        assert_eq!(
            storage
                .get("tenants/b/files/sha256/3")
                .await
                .expect("get should succeed"),
            Some(b"three".to_vec())
        );

        storage
            .delete_prefix("tenants/a/")
            .await
            .expect("deleting a missing prefix should succeed");
        storage
            .delete_prefix("tenants/missing/")
            .await
            .expect("deleting a missing prefix should succeed");

        assert!(matches!(
            storage.delete_prefix("../escape/").await,
            Err(Error::InvalidKey { .. })
        ));
    }

    #[tokio::test]
    async fn presign_is_none_and_multipart_is_unsupported() {
        let root = TempRoot::new();
        let storage = root.storage();
        let sha = hash(b"data");
        let expected = Expected {
            size: 4,
            sha256: sha.clone(),
        };

        assert_eq!(
            storage
                .presign(Presign::Get {
                    key: "tenants/t1/files/sha256/x".to_owned(),
                    expires_in: std::time::Duration::from_secs(60),
                })
                .await
                .expect("fs presign should succeed"),
            None
        );
        assert_eq!(
            storage
                .presign(Presign::Put {
                    key: "tenants/t1/files/sha256/x".to_owned(),
                    size: 4,
                    sha256: sha.clone(),
                    expires_in: std::time::Duration::from_secs(60),
                })
                .await
                .expect("fs presign should succeed"),
            None
        );

        assert!(matches!(
            storage
                .multipart_create("tenants/t1/files/sha256/x", expected.clone())
                .await,
            Err(Error::Unsupported { .. })
        ));

        let upload = MultipartUpload {
            key: "tenants/t1/files/sha256/x".to_owned(),
            upload_id: "upload".to_owned(),
            expected,
        };
        assert!(matches!(
            storage
                .presign_part(
                    &upload,
                    PartSpec {
                        part_number: 1,
                        size: 4,
                        sha256: sha,
                    }
                )
                .await,
            Err(Error::Unsupported { .. })
        ));
        assert!(matches!(
            storage
                .multipart_complete(
                    &upload,
                    &[UploadedPart {
                        part_number: 1,
                        etag: "etag".to_owned(),
                    }]
                )
                .await,
            Err(Error::Unsupported { .. })
        ));
        assert!(matches!(
            storage.multipart_abort(&upload).await,
            Err(Error::Unsupported { .. })
        ));
    }

    #[tokio::test]
    async fn every_operation_rejects_keys_that_escape_the_root() {
        let root = TempRoot::new();
        let storage = root.storage();
        let outside = root.path.with_extension("outside");
        let escape = format!("../{}", outside.file_name().unwrap().to_string_lossy());
        let sha = hash(b"x");

        assert!(matches!(
            storage.get(&escape).await,
            Err(Error::InvalidKey { .. })
        ));
        assert!(matches!(
            storage.head(&escape).await,
            Err(Error::InvalidKey { .. })
        ));
        assert!(matches!(
            storage.delete(&escape).await,
            Err(Error::InvalidKey { .. })
        ));
        assert!(matches!(
            storage.put(&escape, b"x").await,
            Err(Error::InvalidKey { .. })
        ));
        assert!(matches!(
            storage
                .put_verified(
                    &escape,
                    Box::pin(stream(vec![b"x"])),
                    Expected {
                        size: 1,
                        sha256: sha
                    },
                )
                .await,
            Err(Error::InvalidKey { .. })
        ));
        assert!(matches!(
            storage.list("../").await,
            Err(Error::InvalidKey { .. })
        ));
        assert!(!outside.exists());
    }

    #[tokio::test]
    async fn missing_objects_read_as_absent() {
        let root = TempRoot::new();
        let storage = root.storage();

        assert_eq!(storage.get("tenants/t1/missing").await.unwrap(), None);
        assert_eq!(storage.head("tenants/t1/missing").await.unwrap(), None);
        assert!(!storage.delete("tenants/t1/missing").await.unwrap());
        assert!(storage.list("tenants/").await.unwrap().is_empty());

        // A directory is not an object.
        storage.put("tenants/t1/file", b"x").await.unwrap();
        assert_eq!(storage.head("tenants/t1").await.unwrap(), None);
    }

    #[tokio::test]
    async fn put_replaces_and_delete_removes() {
        let root = TempRoot::new();
        let storage = root.storage();

        storage.put("a/b", b"first").await.unwrap();
        storage.put("a/b", b"second!").await.unwrap();
        assert_eq!(storage.get("a/b").await.unwrap(), Some(b"second!".to_vec()));
        assert_eq!(storage.head("a/b").await.unwrap(), Some(7));

        assert!(storage.delete("a/b").await.unwrap());
        assert!(!storage.delete("a/b").await.unwrap());
        assert_eq!(storage.get("a/b").await.unwrap(), None);
    }

    #[tokio::test]
    async fn list_is_sorted_filtered_by_prefix_and_skips_temporary_files() {
        let root = TempRoot::new();
        let storage = root.storage();
        for key in ["t/b/2", "t/a/1", "t/a/0", "u/x"] {
            storage.put(key, key.as_bytes()).await.unwrap();
        }
        std::fs::write(root.path.join("t/a/.mttx-tmp-leftover"), b"partial").unwrap();

        let keys = |files: Vec<mttx_storage::FileInfo>| {
            files.into_iter().map(|file| file.key).collect::<Vec<_>>()
        };
        assert_eq!(
            keys(storage.list("t/").await.unwrap()),
            ["t/a/0", "t/a/1", "t/b/2"]
        );
        assert_eq!(
            keys(storage.list("t/a/").await.unwrap()),
            ["t/a/0", "t/a/1"]
        );
        assert_eq!(
            keys(storage.list("").await.unwrap()),
            ["t/a/0", "t/a/1", "t/b/2", "u/x"]
        );
        assert_eq!(storage.list("t/a/0").await.unwrap()[0].size, 5);
    }

    #[tokio::test]
    async fn put_verified_replaces_an_existing_file_only_when_valid() {
        let root = TempRoot::new();
        let storage = root.storage();
        let key = "tenants/t1/files/sha256/same";
        storage.put(key, b"original").await.unwrap();

        let error = storage
            .put_verified(
                key,
                Box::pin(stream(vec![b"wrong"])),
                Expected {
                    size: 5,
                    sha256: hash(b"right"),
                },
            )
            .await
            .expect_err("hash mismatch should fail");
        assert!(matches!(error, Error::HashMismatch { .. }));
        assert_eq!(storage.get(key).await.unwrap(), Some(b"original".to_vec()));

        storage
            .put_verified(
                key,
                Box::pin(stream(vec![b"right"])),
                Expected {
                    size: 5,
                    sha256: hash(b"right"),
                },
            )
            .await
            .unwrap();
        assert_eq!(storage.get(key).await.unwrap(), Some(b"right".to_vec()));
    }

    #[tokio::test]
    async fn put_verified_rejects_malformed_hashes_and_failed_bodies() {
        let root = TempRoot::new();
        let storage = root.storage();
        let key = "tenants/t1/files/sha256/x";

        for sha256 in [hash(b"x").to_uppercase(), "abc".to_owned(), String::new()] {
            let error = storage
                .put_verified(
                    key,
                    Box::pin(stream(vec![b"x"])),
                    Expected { size: 1, sha256 },
                )
                .await
                .expect_err("malformed hash should fail");
            assert!(matches!(error, Error::InvalidArgument { .. }));
        }

        let failing = futures_util::stream::iter(vec![
            Ok(Bytes::from_static(b"x")),
            Err(io::Error::other("connection reset")),
        ]);
        let error = storage
            .put_verified(
                key,
                Box::pin(failing),
                Expected {
                    size: 1,
                    sha256: hash(b"x"),
                },
            )
            .await
            .expect_err("body error should fail");
        assert!(matches!(error, Error::Backend { .. }));
        assert_eq!(storage.get(key).await.unwrap(), None);
        assert!(!has_temp_files(root.path.as_path()));
    }

    #[tokio::test]
    async fn delete_prefix_with_empty_prefix_clears_the_root_but_keeps_it() {
        let root = TempRoot::new();
        let storage = root.storage();
        storage.put("a/1", b"1").await.unwrap();
        storage.put("b", b"2").await.unwrap();

        storage.delete_prefix("").await.unwrap();

        assert!(storage.list("").await.unwrap().is_empty());
        storage.health().await.unwrap();
        storage.put("c", b"3").await.unwrap();
    }
}
