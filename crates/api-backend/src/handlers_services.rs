//! Tenant links to Mattrax Cloud Services: start, unlink and the browser callback.
//!
//! Warnings are per-tenant, so they're shown on `GET /tenants/:tenant` behind
//! tenant authentication, never in the public health check.

use std::sync::Arc;

use mttx_api::{
    Issue, START_TENANT_SERVICES_LINK, Services, StartTenantLinkRequest, StartTenantLinkResponse,
    TenantCaller, TenantPath, TenantsWrite, UNLINK_TENANT_SERVICES,
};
use mttx_depot::{TenantServiceLink, TenantServiceLinkStatus};
use mttx_domain::{Tenant, TenantId, Timestamp};
use ruse::{
    Body, Endpoint, ErasedEndpoint, Errors, Group, Handled, Input, Responses, StatusCode, status,
};
use ruse_openapi::OpenAPI;

use crate::apple_push::active_record;
use crate::auth::{TenantPermissionLayer, internal, problem, tenant_not_found};
use crate::http_util::{OrInternal as _, build};
use crate::services::{self, Finish, Purpose};
use crate::state::ApiState;

/// Warn this many days before the APNs certificate expires.
const APNS_EXPIRY_WARNING_DAYS: i64 = 30;
/// The longest tenant name Cloud Services accepts for a link.
const LINK_NAME_LIMIT: usize = 64;

pub fn services(state: Arc<ApiState>) -> Group<Services> {
    Group::<Services>::new()
        .annotate(OpenAPI::Description(
            "A tenant's link to Mattrax Cloud Services.",
        ))
        .with(start_link(Arc::clone(&state)))
        .with(unlink(state))
}

fn issue(code: &str, message: impl Into<String>) -> Issue {
    Issue {
        code: code.to_owned(),
        pointer: String::new(),
        message: message.into(),
    }
}

/// The warning for an APNs certificate that expires at `not_after`, if any.
pub(crate) fn apns_expiry_warning(not_after: Timestamp, now: Timestamp) -> Option<Issue> {
    if not_after <= now {
        return Some(issue(
            "apns-certificate-expired",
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
    Some(issue(
        "apns-certificate-expiring",
        format!(
            "The APNs certificate expires {when}, on {not_after}. Renew it with the same Apple ID using `mttx apple apns setup`."
        ),
    ))
}

/// The warnings an administrator should act on: the link's state and billing,
/// its last failed call, and the APNs certificate's expiry.
pub(crate) async fn warnings(
    state: &ApiState,
    tenant: &TenantId,
    link: Option<&TenantServiceLink>,
) -> Result<Vec<Issue>, String> {
    let mut warnings = Vec::new();
    if let Some(link) = link {
        let info = services::link_info(link);
        if link.status == TenantServiceLinkStatus::Revoked {
            warnings.push(issue(
                "services-link-revoked",
                "Mattrax Cloud Services revoked this tenant's link. Link the tenant again to use Cloud Services.",
            ));
        }
        if let Some(status) = link.billing_status.as_deref()
            && matches!(status, "none" | "lapsed")
        {
            let fix = link
                .billing_url
                .as_deref()
                .map(|url| format!(" Fix billing at {url}."))
                .unwrap_or_default();
            warnings.push(issue(
                "services-billing",
                format!("Mattrax Cloud Services billing needs attention ({status}).{fix}"),
            ));
        }
        if let Some(error) = info.last_error {
            warnings.push(issue(
                "services-error",
                format!(
                    "The last call to Mattrax Cloud Services failed ({}): {}",
                    error.code, error.message
                ),
            ));
        }
    }
    let records = state
        .depot
        .apple_apns_request_list(tenant)
        .await
        .map_err(|error| error.to_string())?;
    if let Some(not_after) = active_record(&records).and_then(|record| record.not_after)
        && let Some(warning) = apns_expiry_warning(not_after, state.now())
    {
        warnings.push(warning);
    }
    Ok(warnings)
}

fn start_link(state: Arc<ApiState>) -> Handled<Services> {
    let layer = TenantPermissionLayer::<TenantsWrite>::new(&state);
    START_TENANT_SERVICES_LINK.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &TenantCaller = req.provided.get();
            let TenantPath { tenant } = &req.path;
            let StartTenantLinkRequest { return_to } = req.payload;
            if !state.services_enabled() {
                return Err(problem(
                    StatusCode::CONFLICT,
                    "services-off",
                    "Mattrax Cloud Services is off on this server",
                ));
            }
            let record = state
                .depot
                .tenant_get(tenant)
                .await
                .or_internal()?
                .ok_or_else(tenant_not_found)?;
            if let Some(link) = state.depot.tenant_service_link_get(tenant).await.or_internal()?
                && link.status == TenantServiceLinkStatus::Active
            {
                return Err(problem(
                    StatusCode::CONFLICT,
                    "services-link-active",
                    "this tenant is already linked to Mattrax Cloud Services",
                ));
            }
            if record.name.chars().count() > LINK_NAME_LIMIT {
                return Err(problem(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "invalid-tenant",
                    "a tenant linked to Mattrax Cloud Services can be named with at most 64 characters",
                ));
            }
            let return_to = match return_to {
                Some(path) if services::same_origin_path(&path) => path,
                Some(_) => {
                    return Err(problem(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "invalid-return-to",
                        "return_to must be a path on this server",
                    ));
                }
                None => format!("/t/{tenant}"),
            };
            let approval = services::start(
                &state,
                Purpose::Link,
                tenant,
                &record.name,
                caller.actor(),
                &return_to,
            )
            .map_err(internal)?;
            Ok::<_, Errors<()>>(Responses::new(StartTenantLinkResponse {
                approve_url: approval.approve_url,
                expires_at: approval.expires_at,
            }))
        }
    })
}

fn unlink(state: Arc<ApiState>) -> Handled<Services> {
    let layer = TenantPermissionLayer::<TenantsWrite>::new(&state);
    UNLINK_TENANT_SERVICES.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let TenantPath { tenant } = &req.path;
            if state.cloud.is_some() {
                return Err(problem(
                    StatusCode::CONFLICT,
                    "cloud-tenant-always-linked",
                    "On Mattrax Cloud, tenants stay linked until they are purged. Delete the tenant to end its link.",
                ));
            }
            let record: Tenant = state
                .depot
                .tenant_get_any(tenant)
                .await
                .or_internal()?
                .ok_or_else(tenant_not_found)?;
            match services::unlink(&state, tenant).await {
                Ok(services::UnlinkOutcome::NotLinked) => Err(problem(
                    StatusCode::NOT_FOUND,
                    "services-not-linked",
                    "the tenant is not linked to Mattrax Cloud Services",
                )),
                Ok(_) => Ok::<_, Errors<()>>(Responses::new(record)),
                Err(error) => {
                    tracing::error!(%tenant, %error, "services: unlink failed");
                    Err(problem(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "services-unavailable",
                        "Mattrax Cloud Services is having an issue, try again",
                    ))
                }
            }
        }
    })
}

/// The root routes a browser reaches from Cloud Services, outside `/api/v1`.
pub fn callback_routes(state: Arc<ApiState>) -> Vec<ErasedEndpoint> {
    let callback = Endpoint::<Input, ruse::Response<status::Code<200>, Body>>::get(
        "servicesLinkCallback",
        services::LINK_CALLBACK_PATH,
    )
    .handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let uri = req.raw().uri.clone();
            Ok::<_, Errors<()>>(Responses::raw(link_callback(&state, &uri).await))
        }
    });
    vec![callback]
}

/// `GET /services/link/callback`: completes a link approval, then redirects the browser
/// to the tenant page it came from. A refused result redirects with `link_error` set to
/// the reason, so the page can say why.
pub async fn link_callback(state: &ApiState, uri: &http::Uri) -> http::Response<Body> {
    let mut code = None;
    let mut sealed = None;
    for (name, value) in url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()) {
        match name.as_ref() {
            "code" => code = Some(value.into_owned()),
            "state" => sealed = Some(value.into_owned()),
            _ => {}
        }
    }
    let (Some(code), Some(sealed)) = (code, sealed) else {
        return build(
            StatusCode::BAD_REQUEST,
            &[],
            "this link is missing its code or state",
        );
    };
    match services::finish(state, &code, &sealed).await {
        Ok(completion) => {
            let location = match completion.finish {
                Finish::Linked => completion.return_to,
                Finish::Refused(reason) => {
                    let separator = if completion.return_to.contains('?') {
                        '&'
                    } else {
                        '?'
                    };
                    format!("{}{separator}link_error={reason}", completion.return_to)
                }
            };
            build(
                StatusCode::SEE_OTHER,
                &[("location", location.as_str())],
                Vec::new(),
            )
        }
        Err(error) => {
            tracing::error!(%error, "services: link callback failed");
            build(StatusCode::BAD_REQUEST, &[], error)
        }
    }
}
