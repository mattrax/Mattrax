//! Background maintenance worker: Android device management and usage for Mattrax Cloud.

use std::sync::Arc;
use std::time::Duration;

use crate::state::ApiState;

const INTERVAL: Duration = Duration::from_secs(30 * 60);
const MANIFEST_CUTOFF_DAYS: i64 = 7;

/// Runs one maintenance pass now, then one every 30 minutes until the task is dropped.
pub async fn run(state: Arc<ApiState>) {
    loop {
        run_once(&state).await;
        tokio::time::sleep(INTERVAL).await;
    }
}

/// Ensure the management key exists, clean expired enrollment material and report usage.
pub async fn run_once(state: &ApiState) {
    crate::services::report_all(state).await;
    if let Err(error) = state.management_key.info().await {
        tracing::error!(%error, "android management key: could not ensure key");
    }
    // The cleanup below bounds expired enrollments and old manifests and
    // finishes unconfirmed unenrolls.
    let now = state.now();
    let manifest_cutoff = now.add_days(-MANIFEST_CUTOFF_DAYS);
    let unenroll_cutoff =
        now.add_minutes(-(state.mdm.unenroll_unconfirmed_hours.clamp(1, 24 * 365) * 60));
    match state
        .depot
        .android_cleanup(now, manifest_cutoff, unenroll_cutoff)
        .await
    {
        Ok(counts) => {
            if counts != mttx_depot::CleanupCounts::default() {
                tracing::info!(manifests = counts.manifests, "android cleanup");
            }
        }
        Err(error) => tracing::error!(%error, "android cleanup failed"),
    }
}
