//! The filesystem seam. The client reads and writes files only through `Files`:
//! the application supplies the disk, and tests and simulations supply memory.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How a file is created when it is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The default permissions for a new file.
    Shared,
    /// Readable and writable by the owner only.
    Private,
}

pub trait Files: Send + Sync {
    /// The file's bytes. A missing file is `ErrorKind::NotFound`.
    fn read(&self, path: &Path) -> io::Result<Vec<u8>>;

    /// Replaces the file's contents atomically, creating parent directories.
    fn write(&self, path: &Path, bytes: &[u8], mode: Mode) -> io::Result<()>;

    /// Creates an empty file, returning `false` when it already exists.
    fn create_new(&self, path: &Path) -> io::Result<bool>;

    /// Removes a file. A file that does not exist is not an error.
    fn remove(&self, path: &Path) -> io::Result<()>;

    fn is_file(&self, path: &Path) -> bool;

    fn is_dir(&self, path: &Path) -> bool;

    /// The absolute path with symbolic links resolved.
    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf>;

    /// How long ago the file was last written, or `None` if it does not exist.
    fn age(&self, path: &Path) -> io::Result<Option<Duration>>;
}
