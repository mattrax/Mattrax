//! Background purge of expired ephemeral values and deleted tenants.

use std::sync::Arc;
use std::time::Duration;

use mttx_domain::Timestamp;

use crate::state::ApiState;

const CLAIM_LIMIT: u32 = 10;
const INTERVAL: Duration = Duration::from_secs(60 * 60);

/// Runs one purge pass now, then hourly until the task is dropped.
pub async fn run(state: Arc<ApiState>) {
    loop {
        run_once(&state).await;
        tokio::time::sleep(INTERVAL).await;
    }
}

/// Deletes expired ephemeral values, then purges the tenants whose restore
/// window has passed.
pub async fn run_once(state: &ApiState) {
    let now = state.now();
    if let Err(error) = state.depot.ephemeral_purge(now).await {
        tracing::error!(%error, "purge: could not delete expired ephemeral values");
    }
    purge_due(state, now).await;
}

/// Claim and purge the tenants whose restore window has passed at `now`.
pub async fn purge_due(state: &ApiState, now: Timestamp) {
    // The depot applies the restore window itself, so it gets the current
    // time rather than a cutoff.
    let tenants = match state.depot.tenant_claim_purge(now, CLAIM_LIMIT).await {
        Ok(tenants) => tenants,
        Err(error) => {
            tracing::error!(%error, "purge: could not claim tenants");
            return;
        }
    };

    for tenant in tenants {
        let outcome = match crate::services::unlink(state, &tenant).await {
            Ok(crate::services::UnlinkOutcome::NotLinked) => mttx_depot::TenantPurgeOutcome::NoLink,
            Ok(crate::services::UnlinkOutcome::LinkRevoked) => {
                mttx_depot::TenantPurgeOutcome::LinkRevoked
            }
            Ok(crate::services::UnlinkOutcome::Unlinked) => {
                mttx_depot::TenantPurgeOutcome::Unlinked
            }
            Err(error) => {
                tracing::error!(%tenant, %error, "purge: could not unlink the tenant from Cloud Services; purging later");
                continue;
            }
        };
        let prefix = format!("tenants/{tenant}/");
        if let Err(error) = state.storage.delete_prefix(&prefix).await {
            tracing::error!(%tenant, %error, "purge: could not delete storage");
            continue;
        }
        match state
            .depot
            .tenant_purge_finish_with_outcome(&tenant, outcome)
            .await
        {
            Ok(true) => {}
            Ok(false) => {
                tracing::error!(%tenant, ?outcome, "purge: machine refused the purge");
            }
            Err(error) => tracing::error!(%tenant, %error, "purge: could not delete depot rows"),
        }
    }
}
