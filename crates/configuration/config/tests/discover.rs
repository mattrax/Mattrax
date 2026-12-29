use std::io;
use std::path::{Path, PathBuf};

use mttx_config::{ConfigFiles, discover};

struct Files(Vec<PathBuf>);

impl ConfigFiles for Files {
    fn read(&self, _path: &Path) -> io::Result<Vec<u8>> {
        Err(io::ErrorKind::NotFound.into())
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        Ok(path.to_path_buf())
    }

    fn is_file(&self, path: &Path) -> io::Result<bool> {
        Ok(self.0.iter().any(|file| file == path))
    }
}

#[test]
fn the_nearest_directory_wins_and_yaml_is_preferred() {
    let files = Files(vec![
        "/work/mattrax.json".into(),
        "/work/app/mattrax.yml".into(),
        "/work/app/mattrax.yaml".into(),
    ]);
    assert_eq!(
        discover(&files, Path::new("/work/app/src")),
        Some(PathBuf::from("/work/app/mattrax.yaml"))
    );
    assert_eq!(
        discover(&files, Path::new("/work/other")),
        Some(PathBuf::from("/work/mattrax.json"))
    );
    assert_eq!(discover(&files, Path::new("/elsewhere")), None);
}
