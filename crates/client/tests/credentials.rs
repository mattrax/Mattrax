#![allow(
    clippy::unwrap_used,
    reason = "tests fail loudly when their setup is wrong"
)]

mod support;

use std::path::PathBuf;
use std::sync::Arc;

use mttx_client::credentials::LockGuard;
use support::{MemoryFiles, TestClock, context};

#[tokio::test]
async fn a_lock_left_by_a_crashed_process_is_taken_over() {
    let clock = TestClock::at(0);
    let files = Arc::new(MemoryFiles::new(clock.clone()));
    let lock = PathBuf::from("/virtual/mattrax/refresh-https___mttx.lock");
    assert!(mttx_client::Files::create_new(files.as_ref(), &lock).unwrap());

    clock.set(91);
    let context = context(files.clone(), clock);
    let guard = LockGuard::acquire(&context, "https://mttx").await;
    assert!(guard.is_ok(), "a stale lock should be replaced");
}
