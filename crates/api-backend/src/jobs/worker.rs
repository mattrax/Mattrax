//! Background maintenance worker: Android device management and usage for Mattrax Cloud.

use std::sync::Arc;
use std::time::Duration;

use mttx_authz::{Background, Server, Sweep};

use crate::lease;
use crate::state::ApiState;

const INTERVAL: Duration = Duration::from_secs(30 * 60);
const ANDROID_CLEANUP_LEASE: &str = "android/cleanup";
const ANDROID_CLEANUP_SECONDS: i64 = 20 * 60;

/// Runs one maintenance pass now, then one every 30 minutes until the task is dropped.
pub async fn run(state: Arc<ApiState>, background: Background) {
    loop {
        run_once(&state, &background).await;
        tokio::time::sleep(INTERVAL).await;
    }
}

/// Ensure the management key exists, finish stalled unenrolls and report usage.
pub async fn run_once(state: &ApiState, background: &Background) {
    crate::jobs::services::report_all(state, background).await;
    if let Err(error) = state.secrets.management_key.info().await {
        tracing::error!(%error, "android management key: could not ensure key");
    }
    let now = state.now();
    let unenroll_cutoff = now.add_minutes(
        -(state
            .server
            .mdm
            .unenroll_unconfirmed_hours
            .clamp(1, 24 * 365)
            * 60),
    );
    let cleanup = lease::while_held(
        &state.store.depot,
        &*state.time.clock,
        &*state.time.entropy,
        "android-cleanup",
        ANDROID_CLEANUP_LEASE,
        ANDROID_CLEANUP_SECONDS,
        || async {
            let grant = background.system::<Sweep, _>(Server);
            state
                .store
                .depot
                .android_cleanup(&grant, now, unenroll_cutoff)
                .await
        },
    )
    .await;
    if let Err(error) = cleanup {
        tracing::error!(%error, "android cleanup failed");
    }
}
