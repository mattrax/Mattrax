#![allow(
    clippy::unwrap_used,
    clippy::disallowed_types,
    dead_code,
    reason = "test support: in-memory files and a fixed clock"
)]

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mttx_client::{Context, Files, Mode};
use mttx_domain::{Clock, Entropy, Timestamp};
use mttx_egress::{Egress, Error as EgressError, Policy, Request, SendFuture};

pub struct FixedClock(pub Timestamp);

impl Clock for FixedClock {
    fn now(&self) -> Timestamp {
        self.0
    }
}

pub struct FixedEntropy(pub u8);

impl Entropy for FixedEntropy {
    fn fill_bytes(&self, dst: &mut [u8]) {
        dst.fill(self.0);
    }
}

pub fn clock_at(seconds: i64) -> Arc<dyn Clock> {
    Arc::new(FixedClock(Timestamp::from_unix_timestamp(seconds).unwrap()))
}

pub struct TestClock(Mutex<Timestamp>);

impl TestClock {
    pub fn at(seconds: i64) -> Arc<Self> {
        Arc::new(Self(Mutex::new(
            Timestamp::from_unix_timestamp(seconds).unwrap(),
        )))
    }

    pub fn set(&self, seconds: i64) {
        *self.0.lock().unwrap() = Timestamp::from_unix_timestamp(seconds).unwrap();
    }
}

impl Clock for TestClock {
    fn now(&self) -> Timestamp {
        *self.0.lock().unwrap()
    }
}

pub struct NoEgress;

impl Egress for NoEgress {
    fn send(&self, _policy: Policy, _request: Request) -> SendFuture<'_> {
        Box::pin(async { Err(EgressError::new("no network in this test")) })
    }
}

pub struct MemoryFiles {
    clock: Arc<dyn Clock>,
    files: Mutex<BTreeMap<PathBuf, (Vec<u8>, Timestamp)>>,
}

impl MemoryFiles {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            files: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn contents(&self, path: &Path) -> Option<Vec<u8>> {
        self.files
            .lock()
            .unwrap()
            .get(path)
            .map(|(bytes, _)| bytes.clone())
    }
}

impl Files for MemoryFiles {
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        self.contents(path).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("'{}' does not exist", path.display()),
            )
        })
    }

    fn write(&self, path: &Path, bytes: &[u8], _mode: Mode) -> io::Result<()> {
        self.files
            .lock()
            .unwrap()
            .insert(path.to_path_buf(), (bytes.to_vec(), self.clock.now()));
        Ok(())
    }

    fn create_new(&self, path: &Path) -> io::Result<bool> {
        let mut files = self.files.lock().unwrap();
        if files.contains_key(path) {
            return Ok(false);
        }
        files.insert(path.to_path_buf(), (Vec::new(), self.clock.now()));
        Ok(true)
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        self.files.lock().unwrap().remove(path);
        Ok(())
    }

    fn is_file(&self, path: &Path) -> bool {
        self.files.lock().unwrap().contains_key(path)
    }

    fn is_dir(&self, path: &Path) -> bool {
        let files = self.files.lock().unwrap();
        files
            .keys()
            .any(|file| file.starts_with(path) && file != path)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        Ok(path.to_path_buf())
    }

    fn age(&self, path: &Path) -> io::Result<Option<Duration>> {
        let now = self.clock.now().unix_millis();
        Ok(self.files.lock().unwrap().get(path).map(|(_, modified)| {
            Duration::from_millis(u64::try_from((now - modified.unix_millis()).max(0)).unwrap_or(0))
        }))
    }
}

pub fn context(files: Arc<MemoryFiles>, clock: Arc<dyn Clock>) -> Context {
    Context {
        clock,
        entropy: Arc::new(FixedEntropy(7)),
        egress: Arc::new(NoEgress),
        files,
        credentials_path: PathBuf::from("/virtual/mattrax/credentials.json"),
        oidc_token: None,
        github_oidc: None,
        services_url: None,
    }
}
