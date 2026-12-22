//! Background maintenance worker for Android device management.

use std::sync::Arc;
use std::time::Duration;

use crate::state::ApiState;

const INTERVAL: Duration = Duration::from_secs(30 * 60);
const PENDING_CERT_CUTOFF_DAYS: i64 = 7;

/// Runs one maintenance pass now, then one every 30 minutes until the task is dropped.
pub async fn run(state: Arc<ApiState>) {
    loop {
        run_once(&state).await;
        tokio::time::sleep(INTERVAL).await;
    }
}

/// Ensure the management key exists and clean expired enrollment material.
pub async fn run_once(state: &ApiState) {
    if let Err(error) = state.management_key.info().await {
        tracing::error!(%error, "android management key: could not ensure key");
    }
    // The cleanup below bounds expired enrollments and old manifests and
    // finishes unconfirmed unenrolls.
    let now = state.now();
    let pending_cutoff = now.add_days(-PENDING_CERT_CUTOFF_DAYS);
    let unenroll_cutoff =
        now.add_minutes(-(state.mdm.unenroll_unconfirmed_hours.clamp(1, 24 * 365) * 60));
    match state
        .depot
        .android_cleanup(now, pending_cutoff, unenroll_cutoff)
        .await
    {
        Ok(counts) => {
            if counts != mttx_depot::CleanupCounts::default() {
                tracing::info!(
                    sessions = counts.enrollment_sessions,
                    tokens = counts.enrollment_tokens,
                    pending_certificates = counts.pending_certificates,
                    manifests = counts.manifests,
                    "android cleanup"
                );
            }
        }
        Err(error) => tracing::error!(%error, "android cleanup failed"),
    }
}
