//! Filesystem implementation of Mattrax file storage.

use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mttx_storage::{Error, FileInfo, Storage, validate_key, validate_prefix};
use tokio::fs;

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

impl Storage for FsStorage {
    fn kind(&self) -> &'static str {
        "fs"
    }

    fn health(&self) -> impl Future<Output = Result<(), Error>> + Send {
        let root = Arc::clone(&self.root);

        async move {
            let metadata = fs::metadata(root.as_ref())
                .await
                .map_err(|error| Error::backend("check filesystem storage", error))?;

            if !metadata.is_dir() {
                return Err(Error::backend(
                    "check filesystem storage",
                    io::Error::new(
                        io::ErrorKind::NotADirectory,
                        format!("'{}' is not a directory", root.display()),
                    ),
                ));
            }

            Ok(())
        }
    }

    fn get(&self, key: &str) -> impl Future<Output = Result<Option<Vec<u8>>, Error>> + Send {
        let key = key.to_owned();
        let path = self.path_for(&key);

        async move {
            validate_key(&key)?;

            match fs::read(&path).await {
                Ok(bytes) => Ok(Some(bytes)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(Error::backend("read from filesystem storage", error)),
            }
        }
    }

    fn put(&self, key: &str, bytes: &[u8]) -> impl Future<Output = Result<(), Error>> + Send {
        let key = key.to_owned();
        let bytes = bytes.to_vec();
        let path = self.path_for(&key);

        async move {
            validate_key(&key)?;

            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).await.map_err(|error| {
                    Error::backend("create filesystem storage directory", error)
                })?;
            }

            fs::write(&path, &bytes)
                .await
                .map_err(|error| Error::backend("write to filesystem storage", error))?;

            Ok(())
        }
    }

    fn delete(&self, key: &str) -> impl Future<Output = Result<bool, Error>> + Send {
        let key = key.to_owned();
        let path = self.path_for(&key);

        async move {
            validate_key(&key)?;

            match fs::remove_file(&path).await {
                Ok(()) => Ok(true),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
                Err(error) => Err(Error::backend("delete from filesystem storage", error)),
            }
        }
    }

    fn list(&self, prefix: &str) -> impl Future<Output = Result<Vec<FileInfo>, Error>> + Send {
        let prefix = prefix.to_owned();
        let root = Arc::clone(&self.root);

        async move {
            validate_prefix(&prefix)?;

            tokio::task::spawn_blocking(move || walk(root.as_ref(), &prefix))
                .await
                .map_err(|error| Error::backend("list filesystem storage", error))?
                .map_err(|error| Error::backend("list filesystem storage", error))
        }
    }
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
