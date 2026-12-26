use mttx_domain::EntropyRng;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mttx_config_schema::ResolvedConfig;
use mttx_domain::{Clock, Email, Identifier, SystemClock, SystemEntropy, TenantId, Timestamp};
use ulid::Ulid;

/// The current time, read from the wall clock. Test code that needs a clock
/// the test controls should use `TestServerBuilder::clock` instead.
pub fn now() -> Timestamp {
    SystemClock.now()
}

/// A clock that starts at a given time and only moves with `advance`.
pub struct TestClock(Mutex<i64>);

impl TestClock {
    pub fn start() -> Arc<Self> {
        Self::at(now().unix_timestamp())
    }

    pub fn at(seconds: i64) -> Arc<Self> {
        Arc::new(Self(Mutex::new(seconds)))
    }

    pub fn advance(&self, seconds: i64) {
        *self.0.lock().expect("test clock lock") += seconds;
    }
}

impl Clock for TestClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_unix_timestamp(*self.0.lock().expect("test clock lock")).expect("test time")
    }
}

/// A fresh identifier of type `T`, from the operating system's clock and
/// entropy.
pub fn new_id<T: Identifier>() -> T {
    T::generate(&SystemClock, &SystemEntropy)
}

/// A fresh ULID, from the operating system's clock and entropy.
pub fn new_ulid() -> Ulid {
    mttx_domain::new_ulid(&SystemClock, &SystemEntropy)
}

/// A temporary directory removed when dropped. Every instance is unique, even
/// across tests running in parallel in the same process.
#[derive(Debug)]
pub struct TestDir(PathBuf);

impl TestDir {
    pub fn new(tag: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "mattrax-test-{tag}-{}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed),
            new_ulid()
        ));
        std::fs::create_dir_all(&path).expect("create test dir");
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn join(&self, path: impl AsRef<Path>) -> PathBuf {
        self.0.join(path)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The smallest valid resolved configuration for `tenant`, whose access grants
/// `owner` the administrator role through `mattrax`.
pub fn minimal_config(tenant: &TenantId, owner: &Email) -> ResolvedConfig {
    serde_json::from_value(serde_json::json!({
        "tenant": {
            "id": tenant.as_str(),
            "name": "Acme",
            "access": [{ "provider": "mattrax", "email": owner.as_str(), "role": "administrator" }],
        },
    }))
    .expect("minimal config")
}

/// Poll `check` until it returns `Some`, failing the test after five seconds.
/// Use this for work that finishes in a background task.
pub async fn eventually<T, F, Fut>(what: &str, mut check: F) -> T
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Option<T>>,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(value) = check().await {
            return value;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("timed out waiting for {what}");
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

static SYSTEM_ENTROPY: SystemEntropy = SystemEntropy;

/// A random number generator for key generation in tests.
pub fn test_rng() -> EntropyRng<'static> {
    EntropyRng::new(&SYSTEM_ENTROPY)
}
