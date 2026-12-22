use std::io;
use std::path::{Path, PathBuf};

/// The file names a configuration may have, in the order they are tried.
pub const CONFIG_NAMES: &[&str] = &["mattrax.yaml", "mattrax.yml", "mattrax.json"];

/// The nearest configuration file in `start` or one of its ancestors.
pub fn discover(files: &dyn ConfigFiles, start: &Path) -> Option<PathBuf> {
    start.ancestors().find_map(|directory| {
        CONFIG_NAMES
            .iter()
            .map(|name| directory.join(name))
            .find(|candidate| matches!(files.is_file(candidate), Ok(true)))
    })
}

/// The files a configuration is resolved from. The CLI passes [`DiskFiles`].
pub trait ConfigFiles {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>>;
    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf>;
    fn is_file(&self, path: &Path) -> io::Result<bool>;
}

/// The local disk, where a tenant repository lives.
#[derive(Clone, Copy, Debug, Default)]
pub struct DiskFiles;

impl ConfigFiles for DiskFiles {
    #[expect(
        clippy::disallowed_methods,
        reason = "the tenant repository is read from the local disk"
    )]
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        std::fs::read(path)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        std::fs::canonicalize(path)
    }

    fn is_file(&self, path: &Path) -> io::Result<bool> {
        Ok(std::fs::metadata(path)?.is_file())
    }
}
