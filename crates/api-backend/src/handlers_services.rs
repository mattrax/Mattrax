//! Tenant Services status: the tenant's link to Mattrax Services and the
//! warnings an administrator should act on.
//!
//! Warnings are per-tenant, so they live here behind tenant authentication and
//! never in the public health check.

use std::sync::Arc;

use mttx_api::{
    GET_TENANT_SERVICES, Services, TenantPath, TenantServices, TenantWarning, TenantsRead,
};
use mttx_domain::{TenantId, Timestamp};
use ruse::{Group, Handled, Responses};
use ruse_openapi::OpenAPI;

use crate::apple_push::active_record;
use crate::auth::{TenantScopeLayer, internal};
use crate::state::ApiState;

/// Warn this many days before the APNs certificate expires.
const APNS_EXPIRY_WARNING_DAYS: i64 = 30;

pub fn services(state: Arc<ApiState>) -> Group<Services> {
    Group::<Services>::new()
        .annotate(OpenAPI::Description(
            "The tenant's link to Mattrax Services and warnings that need an administrator.",
        ))
        .with(get_tenant_services(state))
}

fn get_tenant_services(state: Arc<ApiState>) -> Handled<Services> {
    let layer = TenantScopeLayer::<TenantsRead>::new(&state);
    GET_TENANT_SERVICES.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let TenantPath { tenant } = &req.path;
            let warnings = tenant_warnings(&state, tenant).await.map_err(internal)?;
            Ok(Responses::new(TenantServices {
                link: None,
                warnings,
            }))
        }
    })
}

async fn tenant_warnings(
    state: &ApiState,
    tenant: &TenantId,
) -> Result<Vec<TenantWarning>, mttx_depot::Error> {
    let records = state.depot.apple_apns_request_list(tenant).await?;
    let now = state.now();
    Ok(active_record(&records)
        .and_then(|record| record.not_after)
        .and_then(|not_after| apns_expiry_warning(not_after, now))
        .into_iter()
        .collect())
}

/// The warning for an APNs certificate that expires at `not_after`, if any.
fn apns_expiry_warning(not_after: Timestamp, now: Timestamp) -> Option<TenantWarning> {
    if not_after <= now {
        return Some(TenantWarning {
            code: TenantWarning::APNS_CERTIFICATE_EXPIRED.to_owned(),
            message: format!(
                "The APNs certificate expired on {not_after}. Apple devices no longer receive pushes. Renew it with the same Apple ID using `mttx apple apns setup`."
            ),
            not_after: Some(not_after),
            days_remaining: None,
        });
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
    Some(TenantWarning {
        code: TenantWarning::APNS_CERTIFICATE_EXPIRING.to_owned(),
        message: format!(
            "The APNs certificate expires {when}, on {not_after}. Renew it with the same Apple ID using `mttx apple apns setup`."
        ),
        not_after: Some(not_after),
        days_remaining: Some(days_remaining),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn apns_expiry_warning_thresholds() {
        let now = Timestamp::from_unix_timestamp(1_800_000_000).unwrap();
        let code = |not_after: Timestamp| apns_expiry_warning(not_after, now).map(|w| w.code);

        assert_eq!(code(now.add_days(30)), None);
        let expiring = apns_expiry_warning(now.add_days(30).add_seconds(-1), now).unwrap();
        assert_eq!(expiring.code, TenantWarning::APNS_CERTIFICATE_EXPIRING);
        assert_eq!(expiring.days_remaining, Some(29));
        assert_eq!(
            apns_expiry_warning(now.add_seconds(60), now)
                .unwrap()
                .days_remaining,
            Some(0)
        );
        assert_eq!(
            code(now).as_deref(),
            Some(TenantWarning::APNS_CERTIFICATE_EXPIRED)
        );
    }
}
