//! Tenant Services status, linking, outbox inspection, retry and unlinking.
//!
//! Warnings are per-tenant, so they live here behind tenant authentication and
//! never in the public health check.

use std::sync::Arc;

use mttx_api::{
    CloudRedirectResponse, GET_TENANT_SERVICES, GET_TENANT_SERVICES_OUTBOX, RETRY_TENANT_SERVICES,
    START_TENANT_CLOUD_CHECKOUT, START_TENANT_CLOUD_PORTAL, START_TENANT_SERVICES_LINK,
    ServiceOutboxItem, ServiceOutboxPath, ServiceOutboxState, Services, StartTenantLinkRequest,
    StartTenantLinkResponse, TenantLinkError, TenantLinkInfo, TenantLinkStatus, TenantPath,
    TenantServices, TenantWarning, TenantsRead, TenantsWrite, UNLINK_TENANT_SERVICES,
};
use mttx_depot::{
    ServiceOutboxRow, ServiceOutboxState as DepotOutboxState, TenantServiceLink,
    TenantServiceLinkStatus,
};
use mttx_domain::{Tenant, TenantId, Timestamp};
use mttx_services_sdk::{ErrorCode, SignedError, SigningKey, types};
use ruse::{Errors, Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;

use crate::apple_push::active_record;
use crate::auth::{TenantScopeLayer, internal, problem, problem_with, tenant_not_found};
use crate::services;
use crate::state::ApiState;

/// Warn this many days before the APNs certificate expires.
const APNS_EXPIRY_WARNING_DAYS: i64 = 30;

pub fn services(state: Arc<ApiState>) -> Group<Services> {
    Group::<Services>::new()
        .annotate(OpenAPI::Description(
            "The tenant's link to Mattrax Services, its queued requests and warnings that need an administrator.",
        ))
        .with(get_tenant_services(Arc::clone(&state)))
        .with(start_link(Arc::clone(&state)))
        .with(get_outbox(Arc::clone(&state)))
        .with(retry(Arc::clone(&state)))
        .with(unlink(Arc::clone(&state)))
        .with(cloud_checkout(state.clone()))
        .with(cloud_portal(state))
}

#[derive(Debug)]
pub(crate) struct HandlerError {
    status: StatusCode,
    code: String,
    detail: String,
    retry_after: Option<String>,
}

impl HandlerError {
    pub(crate) fn new(status: StatusCode, code: &str, detail: impl Into<String>) -> Self {
        Self {
            status,
            code: code.to_owned(),
            detail: detail.into(),
            retry_after: None,
        }
    }

    pub(crate) fn from_signed(error: SignedError) -> Self {
        match error {
            SignedError::Api {
                status,
                code,
                message,
                retry_after,
                ..
            } => Self {
                status: StatusCode::from_u16(status.as_u16())
                    .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                code: code.as_str().to_owned(),
                detail: message,
                retry_after,
            },
            other => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "services_unavailable",
                other.to_string(),
            ),
        }
    }

    pub(crate) fn from_depot(error: mttx_depot::Error) -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal-error",
            error.to_string(),
        )
    }
}

fn handler_error<L: ruse::ResponseSet>(error: HandlerError) -> Errors<L> {
    let problem = mttx_api::Problem::new(error.status, error.code, error.detail);
    match error.retry_after {
        Some(retry) => problem_with(problem, &[("retry-after", retry.as_str())]),
        None => problem_with(problem, &[]),
    }
}

fn decrypt_key_bytes(
    state: &ApiState,
    tenant: &TenantId,
    link_id: &str,
    bytes: &[u8],
) -> Result<SigningKey, HandlerError> {
    let encoded = std::str::from_utf8(bytes).map_err(|_| {
        HandlerError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal-error",
            "the link private key is not UTF-8",
        )
    })?;
    let der = state
        .crypto
        .decrypt_bytes(&services::link_key_purpose(tenant, link_id), encoded)
        .map_err(|error| {
            HandlerError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal-error",
                format!("could not decrypt the link private key: {error}"),
            )
        })?;
    SigningKey::from_pkcs8_der(&der).map_err(|error| {
        HandlerError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal-error",
            error.to_string(),
        )
    })
}

fn status_of(status: TenantServiceLinkStatus) -> TenantLinkStatus {
    match status {
        TenantServiceLinkStatus::Pending => TenantLinkStatus::Pending,
        TenantServiceLinkStatus::Active => TenantLinkStatus::Active,
        TenantServiceLinkStatus::Revoked => TenantLinkStatus::Revoked,
        TenantServiceLinkStatus::Replaced => TenantLinkStatus::Replaced,
    }
}

fn outbox_state(state: DepotOutboxState) -> ServiceOutboxState {
    match state {
        DepotOutboxState::Pending => ServiceOutboxState::Pending,
        DepotOutboxState::Done => ServiceOutboxState::Done,
        DepotOutboxState::Failed => ServiceOutboxState::Failed,
    }
}

fn link_info(link: &TenantServiceLink, outbox_pending: u32) -> TenantLinkInfo {
    let last_error = link.last_error_code.as_ref().map(|code| TenantLinkError {
        code: code.clone(),
        message: link.last_error_message.clone().unwrap_or_default(),
        at: link
            .last_error_at
            .unwrap_or(link.last_success_at.unwrap_or(link.created_at)),
    });
    TenantLinkInfo {
        id: link.link_id.clone(),
        status: status_of(link.status),
        billing_status: link.billing_status.clone(),
        last_success_at: link.last_success_at,
        last_error,
        outbox_pending,
    }
}

async fn tenant_services_state(
    state: &ApiState,
    tenant: &TenantId,
) -> Result<TenantServices, HandlerError> {
    let link = state
        .depot
        .tenant_service_link_get(tenant)
        .await
        .map_err(HandlerError::from_depot)?;
    let outbox = match &link {
        Some(_) => state
            .depot
            .service_outbox_list_for_tenant(tenant)
            .await
            .map_err(HandlerError::from_depot)?,
        None => Vec::new(),
    };
    let outbox_pending = outbox
        .iter()
        .filter(|row| row.state == DepotOutboxState::Pending)
        .count();
    let outbox_pending = u32::try_from(outbox_pending).unwrap_or(u32::MAX);
    let failed = outbox
        .iter()
        .filter(|row| row.state == DepotOutboxState::Failed)
        .count();
    let retrying = outbox.iter().any(|row| {
        row.state == DepotOutboxState::Pending && (row.attempts > 0 || row.last_error.is_some())
    });
    let mut warnings = Vec::new();
    if let Some(link) = &link {
        if link.status == TenantServiceLinkStatus::Revoked
            && link.last_error_code.as_deref() == Some("link_revoked")
        {
            warnings.push(TenantWarning {
                code: TenantWarning::SERVICES_LINK_REVOKED.to_owned(),
                message: "Mattrax Services revoked this tenant link. Unlink and link again to use Services.".to_owned(),
                not_after: None,
                days_remaining: None,
            });
        }
        if link.status == TenantServiceLinkStatus::Replaced {
            warnings.push(TenantWarning {
                code: TenantWarning::SERVICES_LINK_REPLACED.to_owned(),
                message: "Another server re-keyed this tenant link and now holds it. This server's link is no longer valid; unlink and link again if needed.".to_owned(),
                not_after: None,
                days_remaining: None,
            });
        }
        if link.last_error_code.as_deref() == Some("signature_invalid") {
            warnings.push(TenantWarning {
                code: TenantWarning::SERVICES_SIGNATURE_INVALID.to_owned(),
                message: link.last_error_message.clone().unwrap_or_else(|| {
                    "Mattrax Services rejected this server's request signature.".to_owned()
                }),
                not_after: None,
                days_remaining: None,
            });
        }
        let billing_bad = link
            .billing_status
            .as_deref()
            .is_some_and(|status| !matches!(status, "trialing" | "active" | "past_due"))
            || link.last_error_code.as_deref() == Some("billing_required");
        if link.status == TenantServiceLinkStatus::Active && billing_bad {
            let detail = link
                .last_error_message
                .clone()
                .or_else(|| link.billing_status.clone())
                .unwrap_or_else(|| "no active subscription".to_owned());
            warnings.push(TenantWarning {
                code: TenantWarning::SERVICES_BILLING_REQUIRED.to_owned(),
                message: format!(
                    "Mattrax Services billing needs attention ({detail}). Fix billing on the tenant's page at https://mattrax.app/services/account/tenants/{}, then retry.",
                    link.link_id
                ),
                not_after: None,
                days_remaining: None,
            });
        }
        if let Some(code) = link.last_error_code.as_deref()
            && !matches!(
                code,
                "link_revoked" | "link_key_replaced" | "signature_invalid" | "billing_required"
            )
        {
            warnings.push(TenantWarning {
                code: TenantWarning::SERVICES_LINK_ERROR.to_owned(),
                message: format!(
                    "Mattrax Services call failed ({code}): {}",
                    link.last_error_message
                        .as_deref()
                        .unwrap_or("see the link error")
                ),
                not_after: None,
                days_remaining: None,
            });
        }
        if link.status == TenantServiceLinkStatus::Active && (failed > 0 || retrying) {
            let detail = outbox
                .iter()
                .find(|row| row.last_error.is_some())
                .and_then(|row| row.last_error.clone())
                .unwrap_or_else(|| "requests are waiting to retry".to_owned());
            warnings.push(TenantWarning {
                code: TenantWarning::SERVICES_OUTBOX_STUCK.to_owned(),
                message: if failed > 0 {
                    format!("{failed} queued Mattrax Services request(s) failed: {detail}")
                } else {
                    format!("Queued Mattrax Services requests are retrying: {detail}")
                },
                not_after: None,
                days_remaining: None,
            });
        }
        #[cfg(feature = "cloud")]
        if let Some(warning) = crate::cloud::device_limit_warning(state, tenant, link)
            .await
            .map_err(|error| {
                HandlerError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal-error", error)
            })?
        {
            warnings.push(warning);
        }
    }
    let records = state
        .depot
        .apple_apns_request_list(tenant)
        .await
        .map_err(HandlerError::from_depot)?;
    let now = state.now();
    if let Some(warning) = active_record(&records)
        .and_then(|record| record.not_after)
        .and_then(|not_after| apns_expiry_warning(not_after, now))
    {
        warnings.push(warning);
    }
    Ok(TenantServices {
        link: link.as_ref().map(|link| link_info(link, outbox_pending)),
        warnings,
    })
}

fn get_tenant_services(state: Arc<ApiState>) -> Handled<Services> {
    let layer = TenantScopeLayer::<TenantsRead>::new(&state);
    GET_TENANT_SERVICES.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let TenantPath { tenant } = &req.path;
            Ok::<_, Errors<()>>(Responses::new(
                tenant_services_state(&state, tenant)
                    .await
                    .map_err(handler_error)?,
            ))
        }
    })
}

fn get_outbox(state: Arc<ApiState>) -> Handled<Services> {
    let layer = TenantScopeLayer::<TenantsRead>::new(&state);
    GET_TENANT_SERVICES_OUTBOX.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let ServiceOutboxPath { tenant, id } = &req.path;
            let row = state
                .depot
                .service_outbox_get(tenant, id)
                .await
                .map_err(internal)?
                .ok_or_else(|| {
                    problem(
                        StatusCode::NOT_FOUND,
                        "services-outbox-not-found",
                        "that queued Mattrax Services request does not exist",
                    )
                })?;
            Ok::<_, Errors<()>>(Responses::new(outbox_item(&row)))
        }
    })
}

fn outbox_item(row: &ServiceOutboxRow) -> ServiceOutboxItem {
    ServiceOutboxItem {
        id: row.id.clone(),
        state: outbox_state(row.state),
        attempts: row.attempts,
        created_at: row.created_at,
        expires_at: row.expires_at,
        result: row.result.clone(),
        last_error: row.last_error.clone(),
    }
}

fn start_link(state: Arc<ApiState>) -> Handled<Services> {
    let layer = TenantScopeLayer::<TenantsWrite>::new(&state);
    START_TENANT_SERVICES_LINK.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant_id = req.path.tenant.clone();
            let headers = req.raw().headers.clone();
            let server_origin = state.base_url(&headers).trim_end_matches('/').to_owned();
            let tenant = state
                .depot
                .tenant_get(&tenant_id)
                .await
                .map_err(internal)?
                .ok_or_else(tenant_not_found)?;
            let StartTenantLinkRequest { rekey_of, code } = req.payload;
            let response = match (rekey_of, code) {
                (Some(link_id), Some(code)) => {
                    rekey(&state, &tenant, server_origin, link_id, code).await
                }
                (None, None) => start_new(&state, &tenant, server_origin).await,
                _ => Err(HandlerError::new(
                    StatusCode::BAD_REQUEST,
                    "services-invalid-request",
                    "rekey_of and code must be provided together",
                )),
            }
            .map_err(handler_error)?;
            Ok::<_, Errors<()>>(Responses::new(response))
        }
    })
}

fn link_response(
    link: &TenantServiceLink,
    fingerprint: String,
    authorize_url: Option<String>,
    user_code: Option<String>,
    expires_at: Option<Timestamp>,
) -> StartTenantLinkResponse {
    StartTenantLinkResponse {
        link_id: link.link_id.clone(),
        status: status_of(link.status),
        fingerprint,
        authorize_url,
        user_code,
        expires_at,
    }
}

async fn start_new(
    state: &ApiState,
    tenant: &Tenant,
    server_origin: String,
) -> Result<StartTenantLinkResponse, HandlerError> {
    let now = state.now();
    let existing = state
        .depot
        .tenant_service_link_get(&tenant.id)
        .await
        .map_err(HandlerError::from_depot)?;
    if let Some(mut link) = existing {
        match link.status {
            TenantServiceLinkStatus::Active => {
                return Err(HandlerError::new(
                    StatusCode::CONFLICT,
                    "services-link-active",
                    "this tenant is already linked to Mattrax Services; unlink it before linking again",
                ));
            }
            TenantServiceLinkStatus::Pending => {
                if let Ok(key) = services::decrypt_link_key(state, &link) {
                    let fingerprint = key.fingerprint();
                    let client = services::signer_for_link(state, &link, key);
                    match client.get_tenant(None).await {
                        Ok(response) => {
                            services::set_billing_status(
                                &mut link,
                                response.billing_status.as_deref(),
                            );
                            link.status = TenantServiceLinkStatus::Active;
                            link.last_success_at = Some(now);
                            services::clear_link_error(&mut link);
                            state
                                .depot
                                .tenant_service_link_save(&link)
                                .await
                                .map_err(HandlerError::from_depot)?;
                            return Ok(link_response(&link, fingerprint, None, None, None));
                        }
                        Err(error) => {
                            if let Some(status) = error.billing_status()
                                && services::set_billing_status(&mut link, Some(status))
                            {
                                state
                                    .depot
                                    .tenant_service_link_save(&link)
                                    .await
                                    .map_err(HandlerError::from_depot)?;
                            }
                            match error.code() {
                                Some(ErrorCode::LinkNotActive) => {
                                    // Replace the pending row by starting over below.
                                }
                                Some(ErrorCode::LinkNotFound) => {
                                    state
                                        .depot
                                        .tenant_service_link_delete(&tenant.id)
                                        .await
                                        .map_err(HandlerError::from_depot)?;
                                }
                                Some(ErrorCode::LinkRevoked) => {
                                    link.status = TenantServiceLinkStatus::Revoked;
                                    services::record_link_error(
                                        &mut link,
                                        "link_revoked",
                                        &error.to_string(),
                                        now,
                                    );
                                    state
                                        .depot
                                        .tenant_service_link_save(&link)
                                        .await
                                        .map_err(HandlerError::from_depot)?;
                                    return Err(HandlerError::from_signed(error));
                                }
                                Some(ErrorCode::LinkKeyReplaced) => {
                                    link.status = TenantServiceLinkStatus::Replaced;
                                    link.encrypted_private_key = None;
                                    link.next_private_key = None;
                                    services::record_link_error(
                                        &mut link,
                                        "link_key_replaced",
                                        &error.to_string(),
                                        now,
                                    );
                                    state
                                        .depot
                                        .tenant_service_link_save(&link)
                                        .await
                                        .map_err(HandlerError::from_depot)?;
                                    return Err(HandlerError::from_signed(error));
                                }
                                _ => return Err(HandlerError::from_signed(error)),
                            }
                        }
                    }
                }
            }
            TenantServiceLinkStatus::Revoked | TenantServiceLinkStatus::Replaced => {}
        }
    }

    let key = SigningKey::generate().map_err(|error| {
        HandlerError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal-error",
            error.to_string(),
        )
    })?;
    let fingerprint = key.fingerprint();
    let body = types::CreateLinkRequest {
        public_key: key.public_key_base64(),
        local_tenant_id: tenant.id.to_string(),
        tenant_name: tenant.name.clone(),
        server_origin,
        server_version: mttx_version::version!().to_owned(),
    };
    let client = services::signer_for_new_key(state, key.clone());
    let response = client
        .create_link(None, &body)
        .await
        .map_err(HandlerError::from_signed)?;
    let created = response.value;
    let encrypted =
        services::encrypt_link_key(state, &tenant.id, &created.link_id, &key).map_err(|error| {
            HandlerError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal-error", error)
        })?;
    let expires_at = created
        .expires_at
        .and_then(|seconds| Timestamp::from_unix_timestamp(seconds).ok());
    let link = TenantServiceLink {
        tenant_id: tenant.id.clone(),
        link_id: created.link_id,
        status: TenantServiceLinkStatus::Pending,
        encrypted_private_key: Some(encrypted),
        next_private_key: None,
        billing_status: response.billing_status,
        last_success_at: None,
        last_error_code: None,
        last_error_message: None,
        last_error_at: None,
        apns_expiry_notice: None,
        created_at: now,
    };
    state
        .depot
        .tenant_service_link_save(&link)
        .await
        .map_err(HandlerError::from_depot)?;
    Ok(link_response(
        &link,
        fingerprint,
        created.authorize_url,
        created.user_code,
        expires_at,
    ))
}

async fn rekey(
    state: &ApiState,
    tenant: &Tenant,
    server_origin: String,
    link_id: String,
    code: String,
) -> Result<StartTenantLinkResponse, HandlerError> {
    let now = state.now();
    let existing = state
        .depot
        .tenant_service_link_get(&tenant.id)
        .await
        .map_err(HandlerError::from_depot)?;
    if let Some(link) = &existing
        && link.status == TenantServiceLinkStatus::Active
        && link.link_id != link_id
    {
        return Err(HandlerError::new(
            StatusCode::CONFLICT,
            "services-link-active",
            "this tenant already has an active link with a different link ID",
        ));
    }

    let in_place = existing
        .as_ref()
        .is_some_and(|link| link.status == TenantServiceLinkStatus::Active);
    let previous = existing.clone();
    let generate_key = || {
        SigningKey::generate().map_err(|error| {
            HandlerError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal-error",
                error.to_string(),
            )
        })
    };
    let key = if in_place {
        let Some(mut link) = existing else {
            return Err(HandlerError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal-error",
                "service link disappeared while re-keying",
            ));
        };
        if let Some(bytes) = link.next_private_key.as_deref() {
            // Reuse the saved key so a retry after a lost response can finish.
            decrypt_key_bytes(state, &tenant.id, &link_id, bytes)?
        } else {
            let key = generate_key()?;
            let encrypted =
                services::encrypt_link_key(state, &tenant.id, &link_id, &key).map_err(|error| {
                    HandlerError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal-error", error)
                })?;
            link.next_private_key = Some(encrypted);
            state
                .depot
                .tenant_service_link_save(&link)
                .await
                .map_err(HandlerError::from_depot)?;
            key
        }
    } else {
        let key = generate_key()?;
        let encrypted =
            services::encrypt_link_key(state, &tenant.id, &link_id, &key).map_err(|error| {
                HandlerError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal-error", error)
            })?;
        let pending = TenantServiceLink {
            tenant_id: tenant.id.clone(),
            link_id: link_id.clone(),
            status: TenantServiceLinkStatus::Pending,
            encrypted_private_key: Some(encrypted),
            next_private_key: None,
            billing_status: None,
            last_success_at: None,
            last_error_code: None,
            last_error_message: None,
            last_error_at: None,
            apns_expiry_notice: None,
            created_at: now,
        };
        state
            .depot
            .tenant_service_link_save(&pending)
            .await
            .map_err(HandlerError::from_depot)?;
        key
    };
    let fingerprint = key.fingerprint();

    let body = types::RekeyLinkRequest {
        public_key: key.public_key_base64(),
        code,
        server_origin,
        local_tenant_id: tenant.id.to_string(),
    };
    let client = services::signer_for_new_key(state, key);
    let result = client.rekey_link(&link_id, None, &body).await;
    match result {
        Ok(response) => {
            let mut link = state
                .depot
                .tenant_service_link_get(&tenant.id)
                .await
                .map_err(HandlerError::from_depot)?
                .ok_or_else(|| {
                    HandlerError::new(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "internal-error",
                        "service link disappeared while re-keying",
                    )
                })?;
            link.status = TenantServiceLinkStatus::Active;
            if in_place {
                link.encrypted_private_key = link.next_private_key.take();
            }
            link.next_private_key = None;
            link.last_success_at = Some(now);
            services::set_billing_status(&mut link, response.billing_status.as_deref());
            services::clear_link_error(&mut link);
            state
                .depot
                .tenant_service_link_save(&link)
                .await
                .map_err(HandlerError::from_depot)?;
            Ok(link_response(&link, fingerprint, None, None, None))
        }
        Err(error) => {
            if let Some(status) = error.billing_status()
                && let Some(mut current) = state
                    .depot
                    .tenant_service_link_get(&tenant.id)
                    .await
                    .map_err(HandlerError::from_depot)?
                && services::set_billing_status(&mut current, Some(status))
            {
                state
                    .depot
                    .tenant_service_link_save(&current)
                    .await
                    .map_err(HandlerError::from_depot)?;
            }
            let discard = matches!(
                error.code(),
                Some(
                    ErrorCode::CodeInvalid
                        | ErrorCode::LinkNotFound
                        | ErrorCode::LinkRevoked
                        | ErrorCode::LinkKeyReplaced
                )
            );
            if in_place {
                if discard
                    && let Some(mut link) = state
                        .depot
                        .tenant_service_link_get(&tenant.id)
                        .await
                        .map_err(HandlerError::from_depot)?
                {
                    link.next_private_key = None;
                    if matches!(error.code(), Some(ErrorCode::LinkRevoked)) {
                        link.status = TenantServiceLinkStatus::Revoked;
                    } else if matches!(error.code(), Some(ErrorCode::LinkKeyReplaced)) {
                        link.status = TenantServiceLinkStatus::Replaced;
                        link.encrypted_private_key = None;
                    }
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(HandlerError::from_depot)?;
                }
            } else if discard {
                match previous {
                    Some(previous) => {
                        state
                            .depot
                            .tenant_service_link_save(&previous)
                            .await
                            .map_err(HandlerError::from_depot)?;
                    }
                    None => {
                        state
                            .depot
                            .tenant_service_link_delete(&tenant.id)
                            .await
                            .map_err(HandlerError::from_depot)?;
                    }
                }
            }
            Err(HandlerError::from_signed(error))
        }
    }
}

fn retry(state: Arc<ApiState>) -> Handled<Services> {
    let layer = TenantScopeLayer::<TenantsWrite>::new(&state);
    RETRY_TENANT_SERVICES.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let link = state
                .depot
                .tenant_service_link_get(&tenant)
                .await
                .map_err(internal)?;
            let Some(link) = link.filter(|link| {
                link.status == TenantServiceLinkStatus::Active
                    && link.encrypted_private_key.is_some()
            }) else {
                return Err(problem(
                    StatusCode::CONFLICT,
                    "services-not-linked",
                    "the tenant has no active Mattrax Services link",
                ));
            };
            let _ = services::refresh_active_link(&state, link)
                .await
                .map_err(internal)?;
            let now = state.now();
            state
                .depot
                .service_outbox_make_due(&tenant, now)
                .await
                .map_err(internal)?;
            services::process_outbox_due(&state)
                .await
                .map_err(internal)?;
            Ok::<_, Errors<()>>(Responses::new(
                tenant_services_state(&state, &tenant)
                    .await
                    .map_err(handler_error)?,
            ))
        }
    })
}

fn unlink(state: Arc<ApiState>) -> Handled<Services> {
    let layer = TenantScopeLayer::<TenantsWrite>::new(&state);
    UNLINK_TENANT_SERVICES.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let now = state.now();
            let Some(mut link) = state
                .depot
                .tenant_service_link_get(&tenant)
                .await
                .map_err(internal)?
            else {
                return Ok::<_, Errors<()>>(Responses::new(
                    tenant_services_state(&state, &tenant)
                        .await
                        .map_err(handler_error)?,
                ));
            };
            let mut extra_warnings = Vec::new();
            if link.status == TenantServiceLinkStatus::Active
                && link.encrypted_private_key.is_some()
            {
                match services::decrypt_link_key(&state, &link) {
                    Ok(key) => {
                        let client = services::signer_for_link(&state, &link, key);
                        match client.unlink_tenant(None).await {
                            Ok(response) => {
                                services::set_billing_status(
                                    &mut link,
                                    response.billing_status.as_deref(),
                                );
                            }
                            Err(error) => {
                                if let Some(status) = error.billing_status() {
                                    services::set_billing_status(&mut link, Some(status));
                                }
                                let ignore = matches!(
                                    error.code(),
                                    Some(
                                        ErrorCode::LinkRevoked
                                            | ErrorCode::LinkNotFound
                                            | ErrorCode::LinkKeyReplaced
                                    )
                                );
                                if !ignore {
                                    extra_warnings.push(TenantWarning {
                                        code: TenantWarning::SERVICES_UNLINK_FAILED.to_owned(),
                                        message: format!(
                                            "Mattrax Services could not be reached to revoke the link; it was unlinked locally only: {error}"
                                        ),
                                        not_after: None,
                                        days_remaining: None,
                                    });
                                }
                            }
                        }
                    }
                    Err(error) => {
                        extra_warnings.push(TenantWarning {
                            code: TenantWarning::SERVICES_UNLINK_FAILED.to_owned(),
                            message: format!(
                                "The link key could not be read; the tenant was unlinked locally only: {error}"
                            ),
                            not_after: None,
                            days_remaining: None,
                        });
                    }
                }
            }
            link.status = TenantServiceLinkStatus::Revoked;
            link.encrypted_private_key = None;
            link.next_private_key = None;
            services::clear_link_error(&mut link);
            state
                .depot
                .tenant_service_link_save(&link)
                .await
                .map_err(internal)?;
            let _ = state
                .depot
                .service_outbox_fail_pending(&tenant, "tenant unlinked", now)
                .await;
            let mut response = tenant_services_state(&state, &tenant)
                .await
                .map_err(handler_error)?;
            response.warnings.extend(extra_warnings);
            Ok::<_, Errors<()>>(Responses::new(response))
        }
    })
}

fn cloud_checkout(state: Arc<ApiState>) -> Handled<Services> {
    let layer = TenantScopeLayer::<TenantsWrite>::new(&state);
    START_TENANT_CLOUD_CHECKOUT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let url = cloud_redirect(&state, &tenant, CloudEndpoint::Checkout)
                .await
                .map_err(handler_error)?;
            Ok::<_, Errors<()>>(Responses::new(CloudRedirectResponse { url }))
        }
    })
}

fn cloud_portal(state: Arc<ApiState>) -> Handled<Services> {
    let layer = TenantScopeLayer::<TenantsWrite>::new(&state);
    START_TENANT_CLOUD_PORTAL.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let url = cloud_redirect(&state, &tenant, CloudEndpoint::Portal)
                .await
                .map_err(handler_error)?;
            Ok::<_, Errors<()>>(Responses::new(CloudRedirectResponse { url }))
        }
    })
}

enum CloudEndpoint {
    Checkout,
    Portal,
}

async fn cloud_redirect(
    state: &ApiState,
    tenant: &TenantId,
    endpoint: CloudEndpoint,
) -> Result<String, HandlerError> {
    #[cfg(feature = "cloud")]
    {
        match endpoint {
            CloudEndpoint::Checkout => crate::cloud::checkout_url(state, tenant).await,
            CloudEndpoint::Portal => crate::cloud::portal_url(state, tenant).await,
        }
    }
    #[cfg(not(feature = "cloud"))]
    {
        let _ = (state, tenant, endpoint);
        Err(HandlerError::new(
            StatusCode::NOT_IMPLEMENTED,
            "cloud-not-enabled",
            "Mattrax Cloud is not enabled on this server",
        ))
    }
}

/// The warning for an APNs certificate that expires at `not_after`, if any.
pub(crate) fn apns_expiry_warning(not_after: Timestamp, now: Timestamp) -> Option<TenantWarning> {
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
