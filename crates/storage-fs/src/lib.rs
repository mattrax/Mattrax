//! Filesystem implementation of Mattrax file storage.

#![expect(
    clippy::disallowed_methods,
    reason = "the filesystem store is the production file backend: it sets up its own root and walks listings on a blocking thread"
)]

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use mttx_domain::Timestamp;
use mttx_storage::{
    Error, Expected, FileInfo, MultipartUpload, PartSpec, Presign, PresignedRequest,
    RESERVED_SEGMENT, Storage, UploadedPart, validate_expected, validate_key, validate_part_number,
    validate_prefix, validate_sha256,
};
use sha2::{Digest, Sha256};
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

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

        let staging = self.staging_dir(key)?;
        fs::create_dir_all(&staging)
            .await
            .map_err(|error| Error::backend("create multipart staging directory", error))?;

        let (upload_id, directory) = allocate_upload_dir(&staging, now).await?;
        let meta = format!("{}\n{key}", now.unix_millis());
        if let Err(error) = write_atomic(&directory.join(META_FILE), meta.as_bytes()).await {
            let _ = fs::remove_dir_all(&directory).await;
            return Err(error);
        }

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
        mut body: BoxStream<'_, io::Result<Bytes>>,
    ) -> Result<(), Error> {
        validate_key(&upload.key)?;
        validate_upload_id(&upload.upload_id)?;
        validate_part_number(part.part_number)?;
        if !part.sha256.is_empty() {
            validate_sha256(&part.sha256)?;
        }

        let directory = self.upload_dir(&upload.key, &upload.upload_id)?;
        if !is_directory(&directory).await {
            return Err(Error::NotFound {
                key: upload.key.clone(),
            });
        }

        let target = directory.join(part_file_name(part.part_number));
        let (temp_path, mut file) = create_temp_file(&directory)
            .await
            .map_err(|error| Error::backend("create temporary filesystem storage file", error))?;
        if let Err(error) = write_part(&mut body, &mut file, &part).await {
            cleanup_temp(&temp_path, file).await;
            return Err(error);
        }
        place_temp(temp_path, file, &target).await
    }

    async fn multipart_finalize(&self, key: &str, expect: &Expected) -> Result<bool, Error> {
        validate_key(key)?;
        validate_expected(expect)?;

        let mut candidates = Vec::new();
        for directory in child_directories(&self.staging_dir(key)?).await? {
            let Some(meta) = read_meta(&directory).await else {
                continue;
            };
            if meta.key == key {
                candidates.push((meta.created_millis, directory));
            }
        }
        if candidates.is_empty() {
            return Ok(false);
        }
        candidates.sort_by_key(|(created, _)| std::cmp::Reverse(*created));

        let mut last_error = None;
        for (_, directory) in &candidates {
            match self.commit_candidate(key, directory, expect).await {
                Ok(()) => {
                    let _ = self.discard_staging(key).await;
                    return Ok(true);
                }
                Err(
                    error @ (Error::SizeMismatch { .. }
                    | Error::HashMismatch { .. }
                    | Error::InvalidArgument { .. }),
                ) => last_error = Some(error),
                Err(error) => {
                    let _ = self.discard_staging(key).await;
                    return Err(error);
                }
            }
        }

        let _ = self.discard_staging(key).await;
        match last_error {
            Some(error) => Err(error),
            None => Ok(false),
        }
    }

    async fn multipart_abort_pending(&self, key: &str) -> Result<(), Error> {
        validate_key(key)?;
        self.discard_staging(key).await
    }

    async fn cleanup_pending(&self, before: Timestamp) -> Result<(), Error> {
        let before = before.unix_millis();
        self.remove_pending_where(|meta| meta.is_none_or(|meta| meta.created_millis < before))
            .await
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
            operation: "presigned multipart upload",
        })
    }

    async fn multipart_complete(
        &self,
        upload: &MultipartUpload,
        _parts: &[UploadedPart],
    ) -> Result<(), Error> {
        validate_key(&upload.key)?;
        Err(Error::Unsupported {
            operation: "multipart upload completion",
        })
    }

    async fn multipart_abort(&self, upload: &MultipartUpload) -> Result<(), Error> {
        validate_key(&upload.key)?;
        validate_upload_id(&upload.upload_id)?;
        let staging = self.staging_dir(&upload.key)?;
        remove_dir_if_exists(&staging.join(&upload.upload_id)).await?;
        prune_staging_dirs(&staging).await;
        Ok(())
    }
    async fn delete_prefix(&self, prefix: &str) -> Result<(), Error> {
        validate_prefix(prefix)?;
        self.delete_files_under(prefix).await?;
        self.remove_pending_where(|meta| meta.is_some_and(|meta| meta.key.starts_with(prefix)))
            .await
    }
}
impl FsStorage {
    /// The directory holding key's pending uploads, inside its tenant directory
    /// so that deleting the tenant removes them too.
    fn staging_dir(&self, key: &str) -> Result<PathBuf, Error> {
        let tenant = tenant_dir(key).ok_or(Error::InvalidKey {
            field: "key",
            reason: "multipart uploads must be under tenants/<tenant>/",
        })?;
        let digest = hex::encode(Sha256::digest(key.as_bytes()));
        Ok(self.root.join(tenant).join(RESERVED_SEGMENT).join(digest))
    }

    fn upload_dir(&self, key: &str, upload_id: &str) -> Result<PathBuf, Error> {
        Ok(self.staging_dir(key)?.join(upload_id))
    }

    /// Commit one pending upload's parts as the object at key, if they verify.
    async fn commit_candidate(
        &self,
        key: &str,
        directory: &Path,
        expect: &Expected,
    ) -> Result<(), Error> {
        let parts = numbered_parts(directory).await?;
        let contiguous = parts.iter().enumerate().all(|(index, (number, _))| {
            u32::try_from(index + 1).is_ok_and(|expected| expected == *number)
        });
        if parts.is_empty() || !contiguous {
            return Err(Error::InvalidArgument {
                field: "parts",
                reason: "must be a contiguous sequence starting at 1",
            });
        }

        let target = self.path_for(key);
        let parent = target.parent().ok_or_else(|| {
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
        if let Err(error) = write_parts(&parts, &mut file, expect).await {
            cleanup_temp(&temp_path, file).await;
            return Err(error);
        }
        place_temp(temp_path, file, &target).await
    }

    /// Remove every pending upload for key, then staging directories left empty.
    async fn discard_staging(&self, key: &str) -> Result<(), Error> {
        let staging = self.staging_dir(key)?;
        remove_dir_if_exists(&staging).await?;
        prune_staging_dirs(&staging).await;
        Ok(())
    }

    /// Remove, across every tenant, the pending uploads that `remove` selects.
    /// An upload whose metadata cannot be read is passed as None.
    async fn remove_pending_where(
        &self,
        remove: impl Fn(Option<&PendingMeta>) -> bool,
    ) -> Result<(), Error> {
        for tenant in child_directories(&self.root.join("tenants")).await? {
            for staging in child_directories(&tenant.join(RESERVED_SEGMENT)).await? {
                for upload in child_directories(&staging).await? {
                    let meta = read_meta(&upload).await;
                    if remove(meta.as_ref()) {
                        remove_dir_if_exists(&upload).await?;
                    }
                }
                prune_staging_dirs(&staging).await;
            }
        }
        Ok(())
    }
    async fn delete_files_under(&self, prefix: &str) -> Result<(), Error> {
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

static UPLOAD_COUNTER: AtomicU64 = AtomicU64::new(0);

const META_FILE: &str = "meta";

const PART_PREFIX: &str = "part-";

const COPY_BUFFER_BYTES: usize = 64 * 1024;

/// A pending upload's metadata: when it was created and the key it is for.
struct PendingMeta {
    created_millis: i64,
    key: String,
}

/// The tenant directory that owns key, such as tenants/<tenant>.
fn tenant_dir(key: &str) -> Option<String> {
    let mut segments = key.split('/');
    match (segments.next(), segments.next(), segments.next()) {
        (Some("tenants"), Some(tenant), Some(_)) => Some(format!("tenants/{tenant}")),
        _ => None,
    }
}

/// Upload ids become directory names, so only URL-safe characters are allowed.
fn validate_upload_id(upload_id: &str) -> Result<(), Error> {
    if upload_id.is_empty()
        || upload_id.len() > 128
        || !upload_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err(Error::InvalidArgument {
            field: "upload_id",
            reason: "must be 1 to 128 ASCII letters, digits or hyphens",
        });
    }
    Ok(())
}

fn part_file_name(part_number: u32) -> String {
    format!("{PART_PREFIX}{part_number:05}")
}

async fn is_directory(path: &Path) -> bool {
    fs::metadata(path)
        .await
        .is_ok_and(|metadata| metadata.is_dir())
}

async fn child_directories(path: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut entries = match fs::read_dir(path).await {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(Error::backend("list filesystem storage directory", error)),
    };

    let mut directories = Vec::new();
    while let Some(entry) = entries
        .next_entry()
        .await
        .map_err(|error| Error::backend("list filesystem storage directory", error))?
    {
        let file_type = entry
            .file_type()
            .await
            .map_err(|error| Error::backend("inspect filesystem storage entry", error))?;
        if file_type.is_dir() {
            directories.push(entry.path());
        }
    }
    Ok(directories)
}

async fn read_meta(directory: &Path) -> Option<PendingMeta> {
    let text = fs::read_to_string(directory.join(META_FILE)).await.ok()?;
    let (created, key) = text.split_once('\n')?;
    Some(PendingMeta {
        created_millis: created.parse().ok()?,
        key: key.to_owned(),
    })
}

/// Create a new, uniquely named upload directory under staging.
async fn allocate_upload_dir(staging: &Path, now: Timestamp) -> Result<(String, PathBuf), Error> {
    for _ in 0..100 {
        let counter = UPLOAD_COUNTER.fetch_add(1, Ordering::Relaxed);
        let upload_id = format!("{}-{}-{counter}", now.unix_millis(), std::process::id());
        let directory = staging.join(&upload_id);
        match fs::create_dir(&directory).await {
            Ok(()) => return Ok((upload_id, directory)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(Error::backend("create multipart upload directory", error)),
        }
    }

    Err(Error::backend(
        "create multipart upload directory",
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "could not allocate an upload id",
        ),
    ))
}

async fn remove_dir_if_exists(path: &Path) -> Result<(), Error> {
    match fs::remove_dir_all(path).await {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Error::backend("delete multipart staging", error)),
    }
}

/// Remove a staging directory, then its parent, when each is empty. Directories
/// that still hold uploads are kept.
async fn prune_staging_dirs(staging: &Path) {
    let _ = fs::remove_dir(staging).await;
    if let Some(parent) = staging.parent() {
        let _ = fs::remove_dir(parent).await;
    }
}

/// The numbered part files in an upload directory, in part-number order.
async fn numbered_parts(directory: &Path) -> Result<Vec<(u32, PathBuf)>, Error> {
    let mut entries = fs::read_dir(directory)
        .await
        .map_err(|error| Error::backend("list multipart parts", error))?;
    let mut parts = Vec::new();
    while let Some(entry) = entries
        .next_entry()
        .await
        .map_err(|error| Error::backend("list multipart parts", error))?
    {
        let name = entry.file_name();
        let number = name
            .to_str()
            .and_then(|name| name.strip_prefix(PART_PREFIX))
            .and_then(|digits| digits.parse::<u32>().ok());
        if let Some(number) = number {
            parts.push((number, entry.path()));
        }
    }
    parts.sort_by_key(|(number, _)| *number);
    Ok(parts)
}

/// Write a small file atomically: stage it beside target, then rename it.
async fn write_atomic(target: &Path, bytes: &[u8]) -> Result<(), Error> {
    let parent = target.parent().ok_or_else(|| {
        Error::backend(
            "write to filesystem storage",
            invalid_input("path has no parent directory"),
        )
    })?;
    let (temp_path, mut file) = create_temp_file(parent)
        .await
        .map_err(|error| Error::backend("create temporary filesystem storage file", error))?;
    if let Err(error) = file.write_all(bytes).await {
        cleanup_temp(&temp_path, file).await;
        return Err(Error::backend("write to filesystem storage", error));
    }
    place_temp(temp_path, file, target).await
}

/// Sync a staged file and move it onto target. The staged file is removed on failure.
async fn place_temp(temp_path: PathBuf, mut file: fs::File, target: &Path) -> Result<(), Error> {
    if let Err(error) = file.flush().await {
        cleanup_temp(&temp_path, file).await;
        return Err(Error::backend("flush filesystem storage file", error));
    }
    if let Err(error) = file.sync_all().await {
        cleanup_temp(&temp_path, file).await;
        return Err(Error::backend("sync filesystem storage file", error));
    }
    drop(file);
    if let Err(error) = fs::rename(&temp_path, target).await {
        let _ = fs::remove_file(&temp_path).await;
        return Err(Error::backend(
            "move filesystem storage file into place",
            error,
        ));
    }
    Ok(())
}

/// Stream one part into file, checking its exact size and, when set, its sha256.
async fn write_part(
    body: &mut BoxStream<'_, io::Result<Bytes>>,
    file: &mut fs::File,
    part: &PartSpec,
) -> Result<(), Error> {
    let mut hasher = Sha256::new();
    let mut total: u64 = 0;
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|error| Error::backend("read upload body", error))?;
        total = total.saturating_add(chunk.len() as u64);
        if total > part.size {
            return Err(Error::SizeMismatch {
                expected: part.size,
                actual: total,
            });
        }
        file.write_all(&chunk)
            .await
            .map_err(|error| Error::backend("write to filesystem storage", error))?;
        hasher.update(&chunk);
    }

    if total != part.size {
        return Err(Error::SizeMismatch {
            expected: part.size,
            actual: total,
        });
    }
    let actual = hex::encode(hasher.finalize());
    if !part.sha256.is_empty() && actual != part.sha256 {
        return Err(Error::HashMismatch {
            expected: part.sha256.clone(),
            actual,
        });
    }
    Ok(())
}

/// Concatenate numbered parts into file and verify the result against expect.
async fn write_parts(
    parts: &[(u32, PathBuf)],
    file: &mut fs::File,
    expect: &Expected,
) -> Result<(), Error> {
    let mut hasher = Sha256::new();
    let mut total: u64 = 0;
    let mut buffer = vec![0_u8; COPY_BUFFER_BYTES];
    for (_, path) in parts {
        let mut source = fs::File::open(path)
            .await
            .map_err(|error| Error::backend("read multipart part", error))?;
        loop {
            let read = source
                .read(&mut buffer)
                .await
                .map_err(|error| Error::backend("read multipart part", error))?;
            if read == 0 {
                break;
            }
            let chunk = &buffer[..read];
            total = total.saturating_add(read as u64);
            if total > expect.size {
                return Err(Error::SizeMismatch {
                    expected: expect.size,
                    actual: total,
                });
            }
            file.write_all(chunk)
                .await
                .map_err(|error| Error::backend("write to filesystem storage", error))?;
            hasher.update(chunk);
        }
    }

    if total != expect.size {
        return Err(Error::SizeMismatch {
            expected: expect.size,
            actual: total,
        });
    }
    let actual = hex::encode(hasher.finalize());
    if actual != expect.sha256 {
        return Err(Error::HashMismatch {
            expected: expect.sha256.clone(),
            actual,
        });
    }
    Ok(())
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

            if name.starts_with(TEMP_PREFIX) || (file_type.is_dir() && name == RESERVED_SEGMENT) {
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
    use mttx_domain::Timestamp;
    use mttx_storage::{
        Error, Expected, MultipartUpload, PartSpec, Presign, RESERVED_SEGMENT, Storage,
        UploadedPart,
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

    fn has_entry(root: &std::path::Path, is_leftover: impl Fn(&str) -> bool) -> bool {
        let mut directories = vec![root.to_path_buf()];
        while let Some(directory) = directories.pop() {
            let Ok(entries) = std::fs::read_dir(&directory) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                if is_leftover(&name.to_string_lossy()) {
                    return true;
                }
                if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                    directories.push(entry.path());
                }
            }
        }
        false
    }

    fn has_temp_files(root: &std::path::Path) -> bool {
        has_entry(root, |name| name.starts_with(".mttx-tmp-"))
    }

    fn has_staging(root: &std::path::Path) -> bool {
        has_entry(root, |name| name == RESERVED_SEGMENT)
    }

    fn at(seconds: i64) -> Timestamp {
        Timestamp::from_unix_timestamp(seconds).expect("timestamp should be valid")
    }

    fn expected(bytes: &[u8]) -> Expected {
        Expected {
            size: bytes.len() as u64,
            sha256: hash(bytes),
        }
    }

    async fn upload_part(
        storage: &FsStorage,
        upload: &MultipartUpload,
        part_number: u32,
        bytes: &'static [u8],
    ) {
        let part = PartSpec {
            part_number,
            size: bytes.len() as u64,
            sha256: hash(bytes),
        };
        storage
            .multipart_put_part(upload, part, Box::pin(stream(vec![bytes])))
            .await
            .expect("part should upload");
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
    async fn presign_is_none_and_presigned_parts_are_unsupported() {
        let root = TempRoot::new();
        let storage = root.storage();
        let sha = hash(b"data");
        let expect = Expected {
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

        let upload = MultipartUpload {
            key: "tenants/t1/files/sha256/x".to_owned(),
            upload_id: "upload".to_owned(),
            expected: expect,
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
        storage
            .multipart_abort(&upload)
            .await
            .expect("aborting an unknown upload should succeed");
    }
    #[tokio::test]
    async fn multipart_upload_commits_parts_in_part_number_order() {
        let root = TempRoot::new();
        let storage = root.storage();
        let key = "tenants/t1/files/sha256/whole";
        let upload = storage
            .multipart_create(key, expected(b"abcdef"), at(100))
            .await
            .expect("create should succeed");

        upload_part(&storage, &upload, 2, b"def").await;
        upload_part(&storage, &upload, 1, b"abc").await;

        assert!(
            storage
                .multipart_finalize(key, &expected(b"abcdef"))
                .await
                .expect("finalize should succeed")
        );
        assert_eq!(
            storage.get(key).await.expect("get should succeed"),
            Some(b"abcdef".to_vec())
        );
        assert_eq!(
            storage
                .list("tenants/t1/files/sha256/")
                .await
                .expect("list should succeed")
                .len(),
            1
        );
        assert!(!has_staging(root.path.as_path()));
        assert!(!has_temp_files(root.path.as_path()));
        assert!(
            !storage
                .multipart_finalize(key, &expected(b"abcdef"))
                .await
                .expect("finalize should succeed")
        );
    }

    #[tokio::test]
    async fn finalize_hash_mismatch_leaves_no_object_or_staging() {
        let root = TempRoot::new();
        let storage = root.storage();
        let key = "tenants/t1/files/sha256/badhash";
        let wrong = Expected {
            size: 6,
            sha256: hash(b"not it"),
        };
        let upload = storage
            .multipart_create(key, wrong.clone(), at(100))
            .await
            .expect("create should succeed");
        upload_part(&storage, &upload, 1, b"abc").await;
        upload_part(&storage, &upload, 2, b"def").await;

        let error = storage
            .multipart_finalize(key, &wrong)
            .await
            .expect_err("hash mismatch should fail");
        assert!(matches!(error, Error::HashMismatch { .. }));
        assert_eq!(storage.get(key).await.expect("get should succeed"), None);
        assert!(!has_staging(root.path.as_path()));
        assert!(!has_temp_files(root.path.as_path()));
    }

    #[tokio::test]
    async fn finalize_size_mismatch_leaves_no_object_or_staging() {
        let root = TempRoot::new();
        let storage = root.storage();
        let key = "tenants/t1/files/sha256/badsize";
        let wrong = Expected {
            size: 7,
            sha256: hash(b"abcdef"),
        };
        let upload = storage
            .multipart_create(key, wrong.clone(), at(100))
            .await
            .expect("create should succeed");
        upload_part(&storage, &upload, 1, b"abc").await;
        upload_part(&storage, &upload, 2, b"def").await;

        let error = storage
            .multipart_finalize(key, &wrong)
            .await
            .expect_err("size mismatch should fail");
        assert!(matches!(error, Error::SizeMismatch { .. }));
        assert_eq!(storage.get(key).await.expect("get should succeed"), None);
        assert!(!has_staging(root.path.as_path()));
        assert!(!has_temp_files(root.path.as_path()));
    }

    #[tokio::test]
    async fn finalize_with_a_missing_part_cleans_up() {
        let root = TempRoot::new();
        let storage = root.storage();
        let key = "tenants/t1/files/sha256/gap";
        let upload = storage
            .multipart_create(key, expected(b"abcghi"), at(100))
            .await
            .expect("create should succeed");
        upload_part(&storage, &upload, 1, b"abc").await;
        upload_part(&storage, &upload, 3, b"ghi").await;

        let error = storage
            .multipart_finalize(key, &expected(b"abcghi"))
            .await
            .expect_err("a missing part should fail");
        assert!(matches!(error, Error::InvalidArgument { .. }));
        assert_eq!(storage.get(key).await.expect("get should succeed"), None);
        assert!(!has_staging(root.path.as_path()));
        assert!(!has_temp_files(root.path.as_path()));
    }

    #[tokio::test]
    async fn rejected_parts_are_not_staged() {
        let root = TempRoot::new();
        let storage = root.storage();
        let key = "tenants/t1/files/sha256/rejected";
        let upload = storage
            .multipart_create(key, expected(b"abc"), at(100))
            .await
            .expect("create should succeed");

        let wrong_size = PartSpec {
            part_number: 1,
            size: 2,
            sha256: String::new(),
        };
        let error = storage
            .multipart_put_part(
                &upload,
                wrong_size,
                Box::pin(stream(vec![b"abc".as_slice()])),
            )
            .await
            .expect_err("a wrong size should fail");
        assert!(matches!(error, Error::SizeMismatch { .. }));

        let wrong_hash = PartSpec {
            part_number: 1,
            size: 3,
            sha256: hash(b"xyz"),
        };
        let error = storage
            .multipart_put_part(
                &upload,
                wrong_hash,
                Box::pin(stream(vec![b"abc".as_slice()])),
            )
            .await
            .expect_err("a wrong hash should fail");
        assert!(matches!(error, Error::HashMismatch { .. }));

        let bad_number = PartSpec {
            part_number: 0,
            size: 3,
            sha256: String::new(),
        };
        let error = storage
            .multipart_put_part(
                &upload,
                bad_number,
                Box::pin(stream(vec![b"abc".as_slice()])),
            )
            .await
            .expect_err("part 0 should fail");
        assert!(matches!(error, Error::InvalidArgument { .. }));

        assert!(!has_temp_files(root.path.as_path()));
        let error = storage
            .multipart_finalize(key, &expected(b"abc"))
            .await
            .expect_err("no part was staged");
        assert!(matches!(error, Error::InvalidArgument { .. }));
        assert!(!has_staging(root.path.as_path()));
    }

    #[tokio::test]
    async fn finalize_commits_the_candidate_that_verifies() {
        let root = TempRoot::new();
        let storage = root.storage();
        let key = "tenants/t1/files/sha256/candidates";
        let right = expected(b"right");
        let older = storage
            .multipart_create(key, right.clone(), at(100))
            .await
            .expect("create should succeed");
        upload_part(&storage, &older, 1, b"right").await;
        let newer = storage
            .multipart_create(key, right.clone(), at(200))
            .await
            .expect("create should succeed");
        upload_part(&storage, &newer, 1, b"wrong").await;

        assert!(
            storage
                .multipart_finalize(key, &right)
                .await
                .expect("the valid candidate should commit")
        );
        assert_eq!(
            storage.get(key).await.expect("get should succeed"),
            Some(b"right".to_vec())
        );
        assert!(!has_staging(root.path.as_path()));
    }

    #[tokio::test]
    async fn abort_pending_removes_staging_and_is_idempotent() {
        let root = TempRoot::new();
        let storage = root.storage();
        let key = "tenants/t1/files/sha256/aborted";
        let upload = storage
            .multipart_create(key, expected(b"abc"), at(100))
            .await
            .expect("create should succeed");
        upload_part(&storage, &upload, 1, b"abc").await;

        storage
            .multipart_abort_pending(key)
            .await
            .expect("abort should succeed");
        storage
            .multipart_abort_pending(key)
            .await
            .expect("aborting again should succeed");
        assert!(!has_staging(root.path.as_path()));
        assert!(
            !storage
                .multipart_finalize(key, &expected(b"abc"))
                .await
                .expect("finalize should succeed")
        );
    }

    #[tokio::test]
    async fn cleanup_pending_removes_only_uploads_started_before_the_cutoff() {
        let root = TempRoot::new();
        let storage = root.storage();
        let old_key = "tenants/t1/files/sha256/old";
        let new_key = "tenants/t1/files/sha256/new";
        let old = storage
            .multipart_create(old_key, expected(b"a"), at(100))
            .await
            .expect("create should succeed");
        upload_part(&storage, &old, 1, b"a").await;
        let new = storage
            .multipart_create(new_key, expected(b"b"), at(200))
            .await
            .expect("create should succeed");
        upload_part(&storage, &new, 1, b"b").await;

        storage
            .cleanup_pending(at(150))
            .await
            .expect("cleanup should succeed");

        assert!(
            !storage
                .multipart_finalize(old_key, &expected(b"a"))
                .await
                .expect("finalize should succeed")
        );
        assert!(
            storage
                .multipart_finalize(new_key, &expected(b"b"))
                .await
                .expect("finalize should succeed")
        );
        assert!(!has_staging(root.path.as_path()));
    }

    #[tokio::test]
    async fn delete_prefix_removes_pending_uploads_under_it() {
        let root = TempRoot::new();
        let storage = root.storage();
        let key = "tenants/t1/files/sha256/pending";
        let upload = storage
            .multipart_create(key, expected(b"abc"), at(100))
            .await
            .expect("create should succeed");
        upload_part(&storage, &upload, 1, b"abc").await;

        storage
            .delete_prefix("tenants/t1/files/")
            .await
            .expect("delete_prefix should succeed");

        assert!(!has_staging(root.path.as_path()));
        assert!(
            !storage
                .multipart_finalize(key, &expected(b"abc"))
                .await
                .expect("finalize should succeed")
        );
    }

    #[tokio::test]
    async fn staging_is_never_listed_or_read_as_a_key() {
        let root = TempRoot::new();
        let storage = root.storage();
        let key = "tenants/t1/files/sha256/listed";
        let upload = storage
            .multipart_create(key, expected(b"abc"), at(100))
            .await
            .expect("create should succeed");
        upload_part(&storage, &upload, 1, b"abc").await;

        assert!(
            storage
                .list("")
                .await
                .expect("list should succeed")
                .is_empty()
        );
        assert!(
            storage
                .list("tenants/t1/")
                .await
                .expect("list should succeed")
                .is_empty()
        );
        assert!(matches!(
            storage
                .get(&format!("tenants/t1/{RESERVED_SEGMENT}/anything"))
                .await,
            Err(Error::InvalidKey { .. })
        ));
    }

    #[tokio::test]
    async fn multipart_create_requires_a_tenant_key() {
        let root = TempRoot::new();
        let storage = root.storage();

        let error = storage
            .multipart_create("files/sha256/x", expected(b"a"), at(100))
            .await
            .expect_err("a key outside a tenant should fail");
        assert!(matches!(error, Error::InvalidKey { .. }));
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
