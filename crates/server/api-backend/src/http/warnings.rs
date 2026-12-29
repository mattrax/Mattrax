//! Warnings an administrator should act on, shown on `GET /tenants/:tenant` behind
//! tenant authentication, never in the public health check.

use mttx_api::Issue;
use mttx_domain::{TenantId, Timestamp};

use crate::jobs::apple_push::active_record;
use crate::state::ApiState;

/// Warn this many days before the APNs certificate expires.
const APNS_EXPIRY_WARNING_DAYS: i64 = 30;

/// The warning for an APNs certificate that expires at `not_after`, if any.
pub(crate) fn apns_expiry_warning(not_after: Timestamp, now: Timestamp) -> Option<Issue> {
    if not_after <= now {
        return Some(Issue::warning(
            "apns-certificate-expired",
            "",
            format!(
                "The APNs certificate expired on {not_after}. Apple devices no longer receive pushes. Renew it with the same Apple ID using `mttx apple apns setup`."
            ),
        ));
    }
    if not_after >= now.add_days(APNS_EXPIRY_WARNING_DAYS) {
        return None;
    }
    let days_remaining = (not_after.unix_timestamp() - now.unix_timestamp()) / 86_400;
    let when = match days_remaining {
        0 => "in less than a day".to_owned(),
        1 => "in 1 day".to_owned(),
        days => format!("in {days} days"),
    };
    Some(Issue::warning(
        "apns-certificate-expiring",
        "",
        format!(
            "The APNs certificate expires {when}, on {not_after}. Renew it with the same Apple ID using `mttx apple apns setup`."
        ),
    ))
}

/// The warning for changing a tenant's management host while devices are enrolled: Apple
/// devices keep the URL they enrolled with, so they stay on the old host.
pub(crate) fn management_host_changed(enrolled: u32) -> Issue {
    Issue::warning(
        "management-host-changed",
        "/tenant/management_host",
        format!(
            "{enrolled} enrolled devices would be left on the old management host: Apple devices keep the management URL they enrolled with and can't move without re-enrolling. Approve with force to continue."
        ),
    )
}

/// The warnings for a tenant: the APNs certificate's expiry.
pub(crate) async fn warnings(state: &ApiState, tenant: &TenantId) -> Result<Vec<Issue>, String> {
    let mut warnings = Vec::new();
    let records = state
        .store
        .depot
        .apple_apns_request_list(tenant)
        .await
        .map_err(|error| error.to_string())?;
    if let Some((_, certificate)) = active_record(&records)
        && let Some(warning) = apns_expiry_warning(certificate.not_after, state.now())
    {
        warnings.push(warning);
    }
    Ok(warnings)
}
