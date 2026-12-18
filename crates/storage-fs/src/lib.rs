use async_trait::async_trait;
use bytes::Bytes;
use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use mttx_storage::{
    Capabilities, Error, Expected, FileInfo, MultipartUpload, PartSpec, Presign, PresignedRequest,
    Storage, UploadedPart, validate_expected, validate_key, validate_part_number, validate_prefix,
    validate_sha256,
};
use sha2::{Digest, Sha256};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::fs;
use tokio::io::AsyncWriteExt;
type Res<T> = Result<T, Error>;
type Stream<'a> = BoxStream<'a, io::Result<Bytes>>;
const TEMP_PREFIX: &str = ".mttx-tmp-";
const URL_PREFIX: &str = "filesystem storage URL must start with fs:// or file://";
const URL_PATH: &str = "filesystem storage URL must include a directory path";
const TEMP_ERROR: &str = "could not allocate a temporary storage file";
const CONFIGURE: &str = "configure filesystem storage";
const CREATE_DIR: &str = "create filesystem storage directory";
const INSPECT_DIR: &str = "inspect filesystem storage directory";
const RESOLVE_DIR: &str = "resolve filesystem storage directory";
const CHECK_FS: &str = "check filesystem storage";
const READ_FS: &str = "read from filesystem storage";
const WRITE_FS: &str = "write to filesystem storage";
const DELETE_FS: &str = "delete from filesystem storage";
const LIST_FS: &str = "list filesystem storage";
const INSPECT_FILE: &str = "inspect filesystem storage file";
const TEMP_CREATE: &str = "create temporary filesystem storage file";
const READ_BODY: &str = "read upload body";
const FLUSH_FILE: &str = "flush filesystem storage file";
const RENAME_FILE: &str = "move filesystem storage file into place";
const LIST_DIR: &str = "list filesystem storage directory";
const INSPECT_ENTRY: &str = "inspect filesystem storage entry";
const INSPECT_PREFIX: &str = "inspect filesystem storage prefix";
const DELETE_PREFIX: &str = "delete filesystem storage prefix";
const NO_PARENT: &str = "key has no parent directory";
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
fn unsupported() -> Error {
    Error::Unsupported {
        operation: "multipart upload",
    }
}
fn not_directory(root: &Path) -> io::Error {
    let message = format!("'{}' is not a directory", root.display());
    io::Error::new(io::ErrorKind::NotADirectory, message)
}
fn size_mismatch(expected: u64, actual: u64) -> Error {
    Error::SizeMismatch { expected, actual }
}
fn hash_mismatch(expected: String, actual: String) -> Error {
    Error::HashMismatch { expected, actual }
}
fn invalid_name(name: std::ffi::OsString) -> io::Error {
    let name = name.to_string_lossy();
    let message = format!("storage entry name is not valid UTF-8: {name}");
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn map_not_found<T>(result: io::Result<T>, operation: &'static str) -> Res<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Error::backend(operation, error)),
    }
}
#[derive(Clone, Debug)]
pub struct FsStorage {
    root: Arc<PathBuf>,
}
impl FsStorage {
    pub fn from_url(url: &str) -> Res<Self> {
        let configure = |error: io::Error| Error::backend(CONFIGURE, error);
        let invalid = |message: &'static str| configure(invalid(message));
        let path = ["fs://", "file://", "fs:", "file:"]
            .into_iter()
            .find_map(|prefix| url.strip_prefix(prefix))
            .ok_or_else(|| invalid(URL_PREFIX))?;
        if path.is_empty() {
            return Err(invalid(URL_PATH));
        }
        let root = PathBuf::from(path);
        std::fs::create_dir_all(&root).map_err(|e| Error::backend(CREATE_DIR, e))?;
        let metadata = std::fs::metadata(&root).map_err(|e| Error::backend(INSPECT_DIR, e))?;
        if !metadata.is_dir() {
            return Err(configure(not_directory(&root)));
        }
        let root = std::fs::canonicalize(&root).map_err(|e| Error::backend(RESOLVE_DIR, e))?;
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
    fn capabilities(&self) -> Capabilities {
        Capabilities::FILESYSTEM
    }
    async fn health(&self) -> Res<()> {
        let metadata = fs::metadata(self.root.as_ref())
            .await
            .map_err(|e| Error::backend(CHECK_FS, e))?;
        if metadata.is_dir() {
            Ok(())
        } else {
            let error = not_directory(self.root.as_ref());
            Err(Error::backend(CHECK_FS, error))
        }
    }
    async fn get(&self, key: &str) -> Res<Option<Vec<u8>>> {
        validate_key(key)?;
        map_not_found(fs::read(self.path_for(key)).await, READ_FS)
    }
    async fn put(&self, key: &str, bytes: &[u8]) -> Res<()> {
        validate_key(key)?;
        let path = self.path_for(key);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .await
                .map_err(|e| Error::backend(CREATE_DIR, e))?;
        }
        fs::write(&path, bytes)
            .await
            .map_err(|e| Error::backend(WRITE_FS, e))
    }
    async fn delete(&self, key: &str) -> Res<bool> {
        validate_key(key)?;
        match fs::remove_file(self.path_for(key)).await {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(Error::backend(DELETE_FS, error)),
        }
    }
    async fn list(&self, prefix: &str) -> Res<Vec<FileInfo>> {
        validate_prefix(prefix)?;
        let root = Arc::clone(&self.root);
        let prefix = prefix.to_owned();
        tokio::task::spawn_blocking(move || walk(root.as_ref(), &prefix))
            .await
            .map_err(|e| Error::backend(LIST_FS, e))?
            .map_err(|e| Error::backend(LIST_FS, e))
    }
    async fn head(&self, key: &str) -> Res<Option<u64>> {
        validate_key(key)?;
        let metadata = map_not_found(fs::metadata(self.path_for(key)).await, INSPECT_FILE)?;
        Ok(metadata.filter(|m| m.is_file()).map(|m| m.len()))
    }
    async fn put_verified(&self, key: &str, mut body: Stream<'_>, expect: Expected) -> Res<()> {
        validate_key(key)?;
        validate_expected(&expect)?;
        let path = self.path_for(key);
        let parent = path
            .parent()
            .ok_or_else(|| Error::backend(WRITE_FS, invalid(NO_PARENT)))?;
        fs::create_dir_all(parent)
            .await
            .map_err(|e| Error::backend(CREATE_DIR, e))?;
        let (temp_path, mut file) = create_temp_file(parent)
            .await
            .map_err(|e| Error::backend(TEMP_CREATE, e))?;
        let mut hasher = Sha256::new();
        let mut total = 0u64;
        let result = async {
            while let Some(chunk) = body.next().await {
                let chunk = chunk.map_err(|error| Error::backend(READ_BODY, error))?;
                total = total
                    .checked_add(chunk.len() as u64)
                    .ok_or_else(|| size_mismatch(expect.size, u64::MAX))?;
                if total > expect.size {
                    return Err(size_mismatch(expect.size, total));
                }
                file.write_all(&chunk)
                    .await
                    .map_err(|error| Error::backend(WRITE_FS, error))?;
                hasher.update(&chunk);
            }
            if total != expect.size {
                return Err(size_mismatch(expect.size, total));
            }
            file.flush()
                .await
                .map_err(|error| Error::backend(FLUSH_FILE, error))?;
            let actual = hex::encode(hasher.finalize());
            if actual == expect.sha256 {
                Ok(())
            } else {
                Err(hash_mismatch(expect.sha256.clone(), actual))
            }
        }
        .await;
        if let Err(error) = result {
            return fail_temp(&temp_path, file, error).await;
        }
        drop(file);
        fs::rename(&temp_path, &path)
            .await
            .map_err(|error| Error::backend(RENAME_FILE, error))?;
        Ok(())
    }
    fn presign(&self, request: Presign) -> Res<Option<PresignedRequest>> {
        request.validate(false, false)?;
        Ok(None)
    }
    async fn multipart_create(&self, key: &str, expect: Expected) -> Res<MultipartUpload> {
        validate_key(key)?;
        validate_expected(&expect)?;
        Err(unsupported())
    }
    fn presign_part(&self, upload: &MultipartUpload, part: PartSpec) -> Res<PresignedRequest> {
        validate_key(&upload.key)?;
        validate_part_number(part.part_number)?;
        validate_sha256(&part.sha256)?;
        Err(unsupported())
    }
    async fn multipart_complete(&self, u: &MultipartUpload, _p: &[UploadedPart]) -> Res<()> {
        validate_key(&u.key)?;
        Err(unsupported())
    }
    async fn multipart_abort(&self, upload: &MultipartUpload) -> Res<()> {
        validate_key(&upload.key)?;
        Err(unsupported())
    }
    async fn delete_prefix(&self, prefix: &str) -> Res<()> {
        validate_prefix(prefix)?;
        if prefix.is_empty() {
            let mut entries = match fs::read_dir(self.root.as_ref()).await {
                Ok(entries) => entries,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(Error::backend(LIST_DIR, error)),
            };
            while let Some(entry) = entries
                .next_entry()
                .await
                .map_err(|e| Error::backend(LIST_DIR, e))?
            {
                let path = entry.path();
                let metadata = fs::metadata(&path)
                    .await
                    .map_err(|e| Error::backend(INSPECT_ENTRY, e))?;
                remove_tree(&path, metadata.is_dir()).await?;
            }
            return Ok(());
        }
        let path = self.path_for(prefix.strip_suffix('/').unwrap_or(prefix));
        if !path.starts_with(self.root.as_ref()) {
            return Err(Error::InvalidKey {
                field: "prefix",
                reason: "must resolve within the storage root",
            });
        }
        match fs::metadata(&path).await {
            Ok(metadata) => remove_tree(&path, metadata.is_dir()).await,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(Error::backend(INSPECT_PREFIX, error)),
        }
    }
}
async fn remove_tree(path: &Path, is_dir: bool) -> Res<()> {
    let result = if is_dir {
        fs::remove_dir_all(path).await
    } else {
        fs::remove_file(path).await
    };
    if let Err(error) = result {
        if error.kind() != io::ErrorKind::NotFound {
            return Err(Error::backend(DELETE_PREFIX, error));
        }
    }
    Ok(())
}
async fn create_temp_file(directory: &Path) -> io::Result<(PathBuf, fs::File)> {
    for _ in 0..100 {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!("{TEMP_PREFIX}{}-{counter}", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        let opened = options.open(&path).await;
        match opened {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, TEMP_ERROR))
}
async fn fail_temp<T>(path: &Path, file: fs::File, error: Error) -> Res<T> {
    drop(file);
    let _ = fs::remove_file(path).await;
    Err(error)
}
fn walk(root: &Path, prefix: &str) -> io::Result<Vec<FileInfo>> {
    let mut files = Vec::new();
    let mut directories = vec![(String::new(), root.to_path_buf())];
    while let Some((relative, directory)) = directories.pop() {
        for entry in std::fs::read_dir(&directory)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            let name = entry.file_name().into_string().map_err(invalid_name)?;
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
    use super::FsStorage;
    use bytes::Bytes;
    use mttx_storage::{Error, Expected, Storage};
    use sha2::{Digest, Sha256};
    use std::io;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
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
            FsStorage::from_url(&format!("fs://{}", self.path.display())).expect("initialize")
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
    fn expected(data: &[u8]) -> Expected {
        Expected {
            size: data.len() as u64,
            sha256: hash(data),
        }
    }
    fn stream(chunks: Vec<&'static [u8]>) -> impl futures_util::Stream<Item = io::Result<Bytes>> {
        futures_util::stream::iter(
            chunks
                .into_iter()
                .map(|c| Ok(Bytes::from_static(c)))
                .collect::<Vec<_>>(),
        )
    }
    async fn put_verified(
        storage: &FsStorage,
        key: &str,
        chunks: Vec<&'static [u8]>,
        expect: Expected,
    ) -> Result<(), Error> {
        storage
            .put_verified(key, Box::pin(stream(chunks)), expect)
            .await
    }
    fn has_temp_files(root: &std::path::Path) -> bool {
        let mut directories = vec![root.to_path_buf()];
        while let Some(directory) = directories.pop() {
            let Ok(entries) = std::fs::read_dir(&directory) else {
                continue;
            };
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".mttx-tmp-")
                {
                    return true;
                }
                if entry.file_type().map(|k| k.is_dir()).unwrap_or(false) {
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
        put_verified(&storage, key, vec![b"hello ", b"world"], expected(data))
            .await
            .unwrap();
        assert_eq!(storage.get(key).await.unwrap(), Some(data.to_vec()));
        assert_eq!(storage.head(key).await.unwrap(), Some(data.len() as u64));
        assert_eq!(
            storage
                .head("tenants/t1/files/sha256/missing")
                .await
                .unwrap(),
            None
        );
    }
    #[tokio::test]
    async fn keys_that_escape_and_malformed_hashes_are_rejected() {
        let root = TempRoot::new();
        let storage = root.storage();
        let outside = root.path.with_extension("outside");
        let escape = format!("../{}", outside.file_name().unwrap().to_string_lossy());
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
            put_verified(
                &storage,
                &escape,
                vec![b"x"],
                Expected {
                    size: 1,
                    sha256: hash(b"x")
                }
            )
            .await,
            Err(Error::InvalidKey { .. })
        ));
        assert!(matches!(
            storage.list("../").await,
            Err(Error::InvalidKey { .. })
        ));
        assert!(!outside.exists());
        let key = "tenants/t1/files/sha256/x";
        for sha256 in [hash(b"x").to_uppercase(), "abc".to_owned(), String::new()] {
            let error = put_verified(&storage, key, vec![b"x"], Expected { size: 1, sha256 })
                .await
                .unwrap_err();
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
            .unwrap_err();
        assert!(matches!(error, Error::Backend { .. }));
        assert_eq!(storage.get(key).await.unwrap(), None);
        assert!(!has_temp_files(root.path.as_path()));
    }
}
