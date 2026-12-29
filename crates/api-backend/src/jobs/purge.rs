//! Background purge of expired ephemeral values and deleted tenants.

use std::sync::Arc;
use std::time::Duration;

use mttx_authz::{Background, Purge, Server, Sweep, Tenant};
use mttx_depot::{DraftExpiry, ObjectKind};
use mttx_domain::{Sha256, TenantId, Timestamp};

use crate::deploy::blob_token::UPLOAD_LIFETIME_DAYS;
use crate::deploy::keys::object_key;
use crate::lease;
use crate::state::ApiState;

const CLAIM_LIMIT: u32 = 10;
const DRAFT_CLAIM_LIMIT: u32 = 100;
const INTERVAL: Duration = Duration::from_secs(60 * 60);
const TENANT_PURGE_LEASE: &str = "tenants/purge";
const TENANT_PURGE_EVERY_SECONDS: i64 = 60 * 60;
const DRAFT_EXPIRY_LEASE: &str = "deployments/drafts";
const DRAFT_EXPIRY_EVERY_SECONDS: i64 = 60 * 60;
const DELETION_CLAIM_LIMIT: u32 = 1000;
const EPHEMERAL_PURGE_LEASE: &str = "ephemeral/purge";
const EPHEMERAL_PURGE_EVERY_SECONDS: i64 = 60 * 60;
const AUDIT_PURGE_LEASE: &str = "audit/purge";
const AUDIT_PURGE_EVERY_SECONDS: i64 = 60 * 60;
const AUDIT_PURGE_BATCH: u32 = 10_000;

/// Runs one purge pass now, then hourly until the task is dropped.
pub async fn run(state: Arc<ApiState>, background: Background) {
    loop {
        run_once(&state, &background).await;
        tokio::time::sleep(INTERVAL).await;
    }
}

/// Deletes expired ephemeral values (sessions included), then purges the
/// tenants whose restore window has passed, and the audit events past their
/// tenant's retention.
pub async fn run_once(state: &ApiState, background: &Background) {
    let now = state.now();
    purge_ephemeral(state, background, now).await;
    if let Err(error) = state
        .store
        .storage
        .cleanup_pending(now.add_days(-UPLOAD_LIFETIME_DAYS))
        .await
    {
        tracing::error!(%error, "purge: could not abort expired multipart uploads");
    }
    expire_drafts(state, background, now).await;
    purge_due(state, background, now).await;
    purge_audit(state, background, now).await;
}

/// Deletes the expired ephemeral values, one replica at a time. The purge grant is minted
/// inside the lease.
async fn purge_ephemeral(state: &ApiState, background: &Background, now: Timestamp) {
    let purged = lease::while_held(
        &state.store.depot,
        &*state.time.clock,
        &*state.time.entropy,
        "ephemeral-purge",
        EPHEMERAL_PURGE_LEASE,
        EPHEMERAL_PURGE_EVERY_SECONDS,
        || async {
            let grant = background.system::<Purge, _>(Server);
            state.store.depot.ephemeral_purge(&grant, now).await
        },
    )
    .await;
    if let Err(error) = purged {
        tracing::error!(%error, "purge: could not delete expired ephemeral values");
    }
}

/// Deletes the audit events and session markers past their tenant's retention, one replica at
/// a time. The purge grant is minted inside the lease, and purging records no event.
async fn purge_audit(state: &ApiState, background: &Background, now: Timestamp) {
    let purged = lease::while_held(
        &state.store.depot,
        &*state.time.clock,
        &*state.time.entropy,
        "audit-purge",
        AUDIT_PURGE_LEASE,
        AUDIT_PURGE_EVERY_SECONDS,
        || async {
            let grant = background.system::<Purge, _>(Server);
            state
                .store
                .depot
                .audit_purge_expired(&grant, now, AUDIT_PURGE_BATCH)
                .await
        },
    )
    .await;
    if let Err(error) = purged {
        tracing::error!(%error, "purge: could not delete expired audit events");
    }
}

/// Expires the drafts whose lifetime has passed, one replica at a time. Each expiry records the
/// objects it freed as pending deletions in its transaction. Pending deletions left by a crashed
/// pass are finished first, then each object freed here is deleted and its row cleared.
pub async fn expire_drafts(state: &ApiState, background: &Background, now: Timestamp) {
    match lease::try_acquire(
        &state.store.depot,
        &*state.time.clock,
        &*state.time.entropy,
        "draft-expiry",
        DRAFT_EXPIRY_LEASE,
        DRAFT_EXPIRY_EVERY_SECONDS,
    )
    .await
    {
        Ok(true) => {}
        Ok(false) => return,
        Err(error) => {
            tracing::error!(%error, "purge: could not take the draft expiry lease");
            return;
        }
    }

    match state
        .store
        .depot
        .deployment_object_deletions_pending(DELETION_CLAIM_LIMIT)
        .await
    {
        Ok(pending) => {
            for (tenant, kind, sha256) in pending {
                delete_recorded(state, background, &tenant, kind, &sha256).await;
            }
        }
        Err(error) => {
            tracing::error!(%error, "purge: could not list pending object deletions");
            return;
        }
    }

    let drafts = match state
        .store
        .depot
        .deployment_drafts_expired(now, DRAFT_CLAIM_LIMIT)
        .await
    {
        Ok(drafts) => drafts,
        Err(error) => {
            tracing::error!(%error, "purge: could not list expired drafts");
            return;
        }
    };

    for (tenant, deployment) in drafts {
        let sweep = background.system::<Sweep, _>(Tenant { id: tenant.clone() });
        match state
            .store
            .depot
            .deployment_draft_expire(&sweep, &deployment)
            .await
        {
            Ok(DraftExpiry::Expired(expired)) => {
                for (kind, sha256) in &expired.objects {
                    delete_recorded(state, background, &tenant, *kind, sha256).await;
                }
            }
            Ok(DraftExpiry::NotDue | DraftExpiry::NotFound) => {}
            Err(error) => {
                tracing::error!(%tenant, %deployment, %error, "purge: could not expire a draft");
            }
        }
    }
}

/// Deletes a pending object from storage, then clears its row. The row stays if the delete fails,
/// so the next pass retries it, and a row is cleared only once its object is gone.
async fn delete_recorded(
    state: &ApiState,
    background: &Background,
    tenant: &TenantId,
    kind: ObjectKind,
    sha256: &Sha256,
) {
    let key = object_key(tenant, kind, sha256);
    if kind == ObjectKind::File
        && let Err(error) = state.store.storage.multipart_abort_pending(&key).await
    {
        tracing::error!(%tenant, %sha256, %error, "purge: could not abort a draft's upload");
    }
    if let Err(error) = state.store.storage.delete(&key).await {
        tracing::error!(%tenant, key, %error, "purge: could not delete a pending object");
        return;
    }
    let sweep = background.system::<Sweep, _>(Tenant { id: tenant.clone() });
    if let Err(error) = state
        .store
        .depot
        .deployment_object_deletion_clear(&sweep, kind, sha256)
        .await
    {
        tracing::error!(%tenant, key, %error, "purge: could not clear a pending object deletion");
    }
}

/// Purges the tenants whose restore window has passed at `now`, one replica at a time.
///
/// A purge that stops partway is retried by the next pass: beginning a purge and
/// deleting its storage are both idempotent.
pub async fn purge_due(state: &ApiState, background: &Background, now: Timestamp) {
    match lease::try_acquire(
        &state.store.depot,
        &*state.time.clock,
        &*state.time.entropy,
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

    let tenants = match state.store.depot.tenant_purge_due(now, CLAIM_LIMIT).await {
        Ok(tenants) => tenants,
        Err(error) => {
            tracing::error!(%error, "purge: could not list tenants due for purge");
            return;
        }
    };

    for tenant in tenants {
        let purge = background.system::<Purge, _>(Tenant { id: tenant.clone() });
        match state.store.depot.tenant_purge_begin(&purge, now).await {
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
        if let Err(error) = state.store.storage.delete_prefix(&prefix).await {
            tracing::error!(%tenant, %error, "purge: could not delete storage");
            continue;
        }
        match state.store.depot.tenant_purge_finish(&purge, now).await {
            Ok(Ok(None)) => crate::jobs::services::purged(state, &tenant),
            Ok(Ok(Some(_))) => tracing::error!(%tenant, "purge: the tenant survived finishing"),
            Ok(Err(error)) => {
                tracing::error!(%tenant, ?error, "purge: machine refused to finish the purge")
            }
            Err(error) => tracing::error!(%tenant, %error, "purge: could not delete depot rows"),
        }
    }
}
