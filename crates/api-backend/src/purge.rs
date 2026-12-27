//! Background purge of expired ephemeral values and deleted tenants.

use std::sync::Arc;
use std::time::Duration;

use mttx_depot::machines::tenant::Event;
use mttx_domain::Timestamp;

use crate::handlers_files::UPLOAD_LIFETIME_DAYS;
use crate::lease;
use crate::state::ApiState;

const CLAIM_LIMIT: u32 = 10;
const INTERVAL: Duration = Duration::from_secs(60 * 60);
const TENANT_PURGE_LEASE: &str = "tenants/purge";
const TENANT_PURGE_EVERY_SECONDS: i64 = 60 * 60;

/// Runs one purge pass now, then hourly until the task is dropped.
pub async fn run(state: Arc<ApiState>) {
    loop {
        run_once(&state).await;
        tokio::time::sleep(INTERVAL).await;
    }
}

/// Deletes expired ephemeral values (sessions included), then purges the
/// tenants whose restore window has passed.
pub async fn run_once(state: &ApiState) {
    let now = state.now();
    if let Err(error) = state.depot.ephemeral_purge(now).await {
        tracing::error!(%error, "purge: could not delete expired ephemeral values");
    }
    if let Err(error) = state
        .storage
        .cleanup_pending(now.add_days(-UPLOAD_LIFETIME_DAYS))
        .await
    {
        tracing::error!(%error, "purge: could not abort expired multipart uploads");
    }
    purge_due(state, now).await;
}

/// Purges the tenants whose restore window has passed at `now`, one replica at a time.
///
/// A purge that stops partway is retried by the next pass: beginning a purge and
/// deleting its storage are both idempotent.
pub async fn purge_due(state: &ApiState, now: Timestamp) {
    match lease::try_acquire(
        &state.depot,
        &*state.clock,
        &*state.entropy,
        "tenant-purge",
        TENANT_PURGE_LEASE,
        TENANT_PURGE_EVERY_SECONDS,
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => return,
        Err(error) => {
            tracing::error!(%error, "purge: could not take the tenant purge lease");
            return;
        }
    }

    let tenants = match state.depot.tenant_purge_due(now, CLAIM_LIMIT).await {
        Ok(tenants) => tenants,
        Err(error) => {
            tracing::error!(%error, "purge: could not list tenants due for purge");
            return;
        }
    };

    for tenant in tenants {
        match state
            .depot
            .tenant_transition(&tenant, Event::BeginPurge, now)
            .await
        {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => {
                tracing::error!(%tenant, ?error, "purge: machine refused to begin the purge");
                continue;
            }
            Err(error) => {
                tracing::error!(%tenant, %error, "purge: could not begin the purge");
                continue;
            }
        }
        let prefix = format!("tenants/{tenant}/");
        if let Err(error) = state.storage.delete_prefix(&prefix).await {
            tracing::error!(%tenant, %error, "purge: could not delete storage");
            continue;
        }
        match state
            .depot
            .tenant_transition(&tenant, Event::FinishPurge, now)
            .await
        {
            Ok(Ok(None)) => crate::services::purged(state, &tenant),
            Ok(Ok(Some(_))) => tracing::error!(%tenant, "purge: the tenant survived finishing"),
            Ok(Err(error)) => {
                tracing::error!(%tenant, ?error, "purge: machine refused to finish the purge")
            }
            Err(error) => tracing::error!(%tenant, %error, "purge: could not delete depot rows"),
        }
    }
}
