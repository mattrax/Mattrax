//! Background maintenance worker for Android device management.

use std::sync::Arc;
use std::time::Duration;

use mttx_domain::Timestamp;

use crate::management::ManagementTls;
use crate::state::ApiState;

const INTERVAL: Duration = Duration::from_secs(30 * 60);
const PENDING_CERT_CUTOFF_DAYS: i64 = 7;

/// Run one maintenance pass then repeat until dropped.
pub async fn run(state: Arc<ApiState>, tls: Option<ManagementTls>) {
    loop {
        worker_once(&state, tls.as_ref()).await;
        tokio::time::sleep(INTERVAL).await;
    }
}

/// Initialise missing PKI, rotate the server certificate before its threshold,
/// reload listener TLS configurations, and clean expired enrollment material.
pub async fn worker_once(state: &ApiState, tls: Option<&ManagementTls>) {
    if let Err(error) = state.pki.ensure_root().await {
        eprintln!("android pki: could not ensure root CA: {error}");
    }
    match state.pki.ensure_server_certificate().await {
        Ok(_) => {
            if let Some(tls) = tls
                && let Err(error) = crate::management::reload_tls(state, tls).await
            {
                eprintln!("android pki: could not reload listener TLS: {error}");
            }
        }
        Err(error) => {
            eprintln!("android pki: could not ensure server certificate: {error}");
        }
    }
    // Renew tenant issuing CAs before two thirds of their life while old
    // issuers remain in history until their last leaf expires.
    match state.depot.tenant_list_active().await {
        Ok(tenants) => {
            for tenant in tenants {
                if let Err(error) = state.pki.ensure_tenant_issuer(&tenant.id).await {
                    eprintln!(
                        "android pki: could not ensure issuer for {}: {error}",
                        tenant.id
                    );
                }
            }
        }
        Err(error) => eprintln!("android pki: could not list tenants for issuer renewal: {error}"),
    }
    // The cleanup below bounds expired enrollments, pending certificates and
    // old manifests and finishes unconfirmed unenrolls.
    let now = Timestamp::now();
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
                eprintln!(
                    "android cleanup: {} sessions, {} tokens, {} pending certificates, {} manifests",
                    counts.enrollment_sessions,
                    counts.enrollment_tokens,
                    counts.pending_certificates,
                    counts.manifests
                );
            }
        }
        Err(error) => eprintln!("android cleanup failed: {error}"),
    }
}
