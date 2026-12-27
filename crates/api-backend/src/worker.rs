//! Background maintenance worker: Android device management and usage for Mattrax Cloud.

use std::sync::Arc;
use std::time::Duration;

use crate::state::ApiState;

const INTERVAL: Duration = Duration::from_secs(30 * 60);

/// Runs one maintenance pass now, then one every 30 minutes until the task is dropped.
pub async fn run(state: Arc<ApiState>) {
    loop {
        run_once(&state).await;
        tokio::time::sleep(INTERVAL).await;
    }
}

/// Ensure the management key exists, finish stalled unenrolls and report usage.
pub async fn run_once(state: &ApiState) {
    crate::services::report_all(state).await;
    if let Err(error) = state.management_key.info().await {
        tracing::error!(%error, "android management key: could not ensure key");
    }
    let now = state.now();
    let unenroll_cutoff =
        now.add_minutes(-(state.mdm.unenroll_unconfirmed_hours.clamp(1, 24 * 365) * 60));
    if let Err(error) = state.depot.android_cleanup(now, unenroll_cutoff).await {
        tracing::error!(%error, "android cleanup failed");
    }
}
