//! Background tenant purge worker.

use std::sync::Arc;
use std::time::Duration;

use mttx_domain::Timestamp;

use crate::state::ApiState;

const PURGE_AFTER_DAYS: i64 = 30;
const CLAIM_LIMIT: u32 = 10;
const INTERVAL: Duration = Duration::from_secs(60 * 60);

/// Run one purge pass now, then hourly until the task is dropped.
pub async fn run(state: Arc<ApiState>) {
    loop {
        purge_once(&state).await;
        tokio::time::sleep(INTERVAL).await;
    }
}

/// Claim and purge due tenants once.
pub async fn purge_once(state: &ApiState) {
    let cutoff = Timestamp::now().add_days(-PURGE_AFTER_DAYS);
    let tenants = match state.depot.tenant_claim_purge(cutoff, CLAIM_LIMIT).await {
        Ok(tenants) => tenants,
        Err(error) => {
            eprintln!("purge: could not claim tenants: {error}");
            return;
        }
    };

    for tenant in tenants {
        let prefix = format!("tenants/{tenant}/");
        if let Err(error) = state.storage.delete_prefix(&prefix).await {
            eprintln!("purge: could not delete storage for {tenant}: {error}");
            continue;
        }
        if let Err(error) = state.depot.tenant_purge_finish(&tenant).await {
            eprintln!("purge: could not delete depot rows for {tenant}: {error}");
        }
    }
}
