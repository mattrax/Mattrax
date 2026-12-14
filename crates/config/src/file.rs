//! Paths written in the config document.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::Error;

/// A path the document points at, kept exactly as written.
///
/// `logo: ./brand/logo.png` and `logo: !File ./brand/logo.png` both work; the
/// tag is there for documents that want to be explicit. Relative paths resolve
/// against the directory holding the config file.
///
/// Use [`FileRef::validate`] to check the path exists before handing it to
/// something that will read it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct FileRef {
    path: PathBuf,
}

impl FileRef {
    /// A reference to `path`, written as given.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The path exactly as written in the document.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Check that the path exists and points at a regular file.
    ///
    /// `field` is the dotted path of the config field being resolved, e.g.
    /// `org.logo`, so errors say where the bad path came from.
    pub fn validate(&self, field: &'static str, base: &Path) -> Result<ValidatedFile, Error> {
        let joined = if self.path.is_absolute() {
            self.path.clone()
        } else {
            base.join(&self.path)
        };

        let path = fs::canonicalize(&joined).map_err(|source| {
            Error::field(
                field,
                Error::Read {
                    path: joined,
                    source,
                },
            )
        })?;

        let metadata = fs::metadata(&path).map_err(|source| {
            Error::field(
                field,
                Error::Read {
                    path: path.clone(),
                    source,
                },
            )
        })?;

        if !metadata.is_file() {
            return Err(Error::field(field, Error::NotAFile { path }));
        }

        Ok(ValidatedFile {
            path,
            len: metadata.len(),
        })
    }
}

/// A [`FileRef`] that was found on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedFile {
    path: PathBuf,
    len: u64,
}

impl ValidatedFile {
    /// The absolute path, with symlinks resolved.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Size in bytes.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether the file is empty.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}
