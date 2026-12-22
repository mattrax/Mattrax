//! Tenant links to Mattrax Services, their key, and the service outbox worker.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use mttx_depot::{
    NewServiceOutboxRow, ServiceOutboxKind, ServiceOutboxRow, ServiceOutboxState,
    TenantServiceLink, TenantServiceLinkStatus,
};
use mttx_domain::{Email, TenantId, Timestamp};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use mttx_services_sdk::{ErrorCode, SignedClient, SignedError, SigningKey, types};

use crate::apple_push::active_record;
use crate::state::ApiState;

pub(crate) const OUTBOX_TTL_HOURS: i64 = 24;
pub(crate) const OUTBOX_LEASE_SECONDS: i64 = 120;

/// Encryption purpose for a tenant's link private key.
pub(crate) fn link_key_purpose(tenant: &TenantId, link_id: &str) -> String {
    format!("mattrax tenant service link {tenant} {link_id}")
}

/// Encryption purpose for one outbox row's payload.
pub fn outbox_payload_purpose(id: &str) -> String {
    format!("mattrax service outbox {id}")
}

pub(crate) fn encrypt_link_key(
    state: &ApiState,
    tenant: &TenantId,
    link_id: &str,
    key: &SigningKey,
) -> Result<Vec<u8>, String> {
    let der = key.to_pkcs8_der().map_err(|error| error.to_string())?;
    let encrypted = state
        .crypto
        .encrypt_bytes(&link_key_purpose(tenant, link_id), &der)
        .map_err(|error| error.to_string())?;
    Ok(encrypted.into_bytes())
}

pub(crate) fn decrypt_link_key(
    state: &ApiState,
    link: &TenantServiceLink,
) -> Result<SigningKey, String> {
    let encrypted = link
        .encrypted_private_key
        .as_deref()
        .ok_or_else(|| "the link has no private key".to_owned())?;
    let encoded = std::str::from_utf8(encrypted)
        .map_err(|_| "the link private key is not UTF-8".to_owned())?;
    let der = state
        .crypto
        .decrypt_bytes(&link_key_purpose(&link.tenant_id, &link.link_id), encoded)
        .map_err(|error| format!("could not decrypt the link private key: {error}"))?;
    SigningKey::from_pkcs8_der(&der).map_err(|error| error.to_string())
}

pub(crate) fn server_version() -> Option<String> {
    Some(mttx_version::version!().to_owned())
}

pub(crate) fn signer_for_link(
    state: &ApiState,
    link: &TenantServiceLink,
    key: SigningKey,
) -> SignedClient {
    SignedClient::for_link(
        &state.services_url,
        key,
        link.link_id.clone(),
        server_version(),
    )
}

pub(crate) fn signer_for_new_key(state: &ApiState, key: SigningKey) -> SignedClient {
    SignedClient::for_new_key(&state.services_url, key, server_version())
}

pub(crate) fn random_outbox_id() -> String {
    format!("so_{}", ulid::Ulid::generate())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct EmailPayload {
    pub template_id: String,
    pub to: String,
    pub params: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ApnsSignPayload {
    pub csr_der: String,
    pub apns_request_id: String,
}

pub(crate) fn encrypt_payload<T: Serialize>(
    state: &ApiState,
    id: &str,
    payload: &T,
) -> Result<String, String> {
    let json = serde_json::to_vec(payload).map_err(|error| error.to_string())?;
    state
        .crypto
        .encrypt_bytes(&outbox_payload_purpose(id), &json)
        .map_err(|error| error.to_string())
}

fn decrypt_payload<T: DeserializeOwned>(
    state: &ApiState,
    id: &str,
    payload: &str,
) -> Result<T, String> {
    let bytes = state
        .crypto
        .decrypt_bytes(&outbox_payload_purpose(id), payload)
        .map_err(|error| format!("could not decrypt the outbox payload: {error}"))?;
    serde_json::from_slice(&bytes).map_err(|error| format!("invalid outbox payload: {error}"))
}

pub(crate) async fn enqueue_email(
    state: &ApiState,
    tenant: &TenantId,
    to: &Email,
    template_id: &str,
    params: Value,
    now: Timestamp,
) -> Result<ServiceOutboxRow, String> {
    let id = random_outbox_id();
    let payload = encrypt_payload(
        state,
        &id,
        &EmailPayload {
            template_id: template_id.to_owned(),
            to: to.as_str().to_owned(),
            params,
        },
    )?;
    state
        .depot
        .service_outbox_insert(NewServiceOutboxRow {
            id,
            tenant_id: tenant.clone(),
            kind: ServiceOutboxKind::Email,
            payload,
            next_attempt_at: now,
            expires_at: now.add_seconds(OUTBOX_TTL_HOURS * 3600),
            created_at: now,
        })
        .await
        .map_err(|error| error.to_string())
}

pub(crate) async fn enqueue_apns_sign(
    state: &ApiState,
    tenant: &TenantId,
    csr_der: &str,
    apns_request_id: &str,
    now: Timestamp,
) -> Result<ServiceOutboxRow, String> {
    let id = random_outbox_id();
    let payload = encrypt_payload(
        state,
        &id,
        &ApnsSignPayload {
            csr_der: csr_der.to_owned(),
            apns_request_id: apns_request_id.to_owned(),
        },
    )?;
    state
        .depot
        .service_outbox_insert(NewServiceOutboxRow {
            id,
            tenant_id: tenant.clone(),
            kind: ServiceOutboxKind::ApnsSign,
            payload,
            next_attempt_at: now,
            expires_at: now.add_seconds(OUTBOX_TTL_HOURS * 3600),
            created_at: now,
        })
        .await
        .map_err(|error| error.to_string())
}

/// Update the cached billing status from a Worker response.
pub(crate) fn set_billing_status(link: &mut TenantServiceLink, status: Option<&str>) -> bool {
    let Some(status) = status.filter(|status| !status.is_empty()) else {
        return false;
    };
    if link.billing_status.as_deref() == Some(status) {
        return false;
    }
    link.billing_status = Some(status.to_owned());
    true
}

pub(crate) fn clear_link_error(link: &mut TenantServiceLink) {
    link.last_error_code = None;
    link.last_error_message = None;
    link.last_error_at = None;
}

pub(crate) fn record_link_error(
    link: &mut TenantServiceLink,
    code: &str,
    message: &str,
    now: Timestamp,
) {
    link.last_error_code = Some(code.to_owned());
    link.last_error_message = Some(message.to_owned());
    link.last_error_at = Some(now);
}

pub(crate) fn error_details(error: &SignedError) -> (String, String, Option<String>) {
    match error {
        SignedError::Api { code, message, .. } => (
            code.as_str().to_owned(),
            message.clone(),
            error.billing_status().map(str::to_owned),
        ),
        SignedError::Transport(error) => ("network_error".to_owned(), error.to_string(), None),
        SignedError::Decode(error) => ("invalid_response".to_owned(), error.to_string(), None),
        SignedError::Signing(error) => ("signing_error".to_owned(), error.to_string(), None),
    }
}

pub(crate) fn rate_limit_delay(error: &SignedError, fallback: i64) -> i64 {
    error
        .retry_after()
        .and_then(|value| value.parse::<u64>().ok())
        .and_then(|value| i64::try_from(value).ok())
        .filter(|value| *value > 0)
        .unwrap_or(fallback)
}

pub(crate) fn retry_delay_seconds(attempts: u32) -> i64 {
    let exponent = attempts.saturating_sub(1).min(10);
    (30_i64 << exponent).min(3600)
}

/// Mark a pending link's Apple signing request expired after a terminal failure.
async fn expire_apple_request(
    state: &ApiState,
    tenant: &TenantId,
    id: &str,
    payload: &str,
    now: Timestamp,
) {
    let Ok(parsed) = decrypt_payload::<ApnsSignPayload>(state, id, payload) else {
        return;
    };
    let _ = state
        .depot
        .apple_apns_request_set_state(tenant, &parsed.apns_request_id, "expired", None, now)
        .await;
}

async fn fail_pending_outbox(
    state: &ApiState,
    tenant: &TenantId,
    message: &str,
    now: Timestamp,
) -> Result<(), String> {
    let rows = state
        .depot
        .service_outbox_list_for_tenant(tenant)
        .await
        .map_err(|error| error.to_string())?;
    for row in &rows {
        if row.state == ServiceOutboxState::Pending && row.kind == ServiceOutboxKind::ApnsSign {
            // The request id lives inside the encrypted payload.
            if let Ok(parsed) = decrypt_payload::<ApnsSignPayload>(state, &row.id, &row.payload) {
                let _ = state
                    .depot
                    .apple_apns_request_set_state(
                        tenant,
                        &parsed.apns_request_id,
                        "expired",
                        None,
                        now,
                    )
                    .await;
            }
        }
    }
    state
        .depot
        .service_outbox_fail_pending(tenant, message, now)
        .await
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// Poll a pending link once with `GET /tenants/me`.
pub enum PendingPoll {
    Active,
    Pending,
    Removed,
    Revoked,
    Replaced,
    Failed(String),
}

pub async fn poll_pending_link(
    state: &ApiState,
    mut link: TenantServiceLink,
) -> Result<PendingPoll, String> {
    let now = state.now();
    let key = match decrypt_link_key(state, &link) {
        Ok(key) => key,
        Err(error) => return Ok(PendingPoll::Failed(error)),
    };
    let client = signer_for_link(state, &link, key);
    match client.get_tenant(None).await {
        Ok(response) => {
            set_billing_status(&mut link, response.billing_status.as_deref());
            link.status = TenantServiceLinkStatus::Active;
            link.last_success_at = Some(now);
            clear_link_error(&mut link);
            state
                .depot
                .tenant_service_link_save(&link)
                .await
                .map_err(|error| error.to_string())?;
            Ok(PendingPoll::Active)
        }
        Err(error) => {
            let (code, message, billing) = error_details(&error);
            let mut changed = set_billing_status(&mut link, billing.as_deref());
            match error.code() {
                Some(ErrorCode::LinkNotActive) => {
                    if changed {
                        state
                            .depot
                            .tenant_service_link_save(&link)
                            .await
                            .map_err(|error| error.to_string())?;
                    }
                    Ok(PendingPoll::Pending)
                }
                Some(ErrorCode::LinkNotFound) => {
                    if link.status == TenantServiceLinkStatus::Pending {
                        state
                            .depot
                            .tenant_service_link_delete(&link.tenant_id)
                            .await
                            .map_err(|error| error.to_string())?;
                        Ok(PendingPoll::Removed)
                    } else {
                        record_link_error(&mut link, &code, &message, now);
                        state
                            .depot
                            .tenant_service_link_save(&link)
                            .await
                            .map_err(|error| error.to_string())?;
                        Ok(PendingPoll::Failed(message))
                    }
                }
                Some(ErrorCode::LinkRevoked) => {
                    link.status = TenantServiceLinkStatus::Revoked;
                    record_link_error(&mut link, &code, &message, now);
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(|error| error.to_string())?;
                    fail_pending_outbox(state, &link.tenant_id, &message, now).await?;
                    Ok(PendingPoll::Revoked)
                }
                Some(ErrorCode::LinkKeyReplaced) => {
                    link.status = TenantServiceLinkStatus::Replaced;
                    link.encrypted_private_key = None;
                    link.next_private_key = None;
                    record_link_error(&mut link, &code, &message, now);
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(|error| error.to_string())?;
                    fail_pending_outbox(state, &link.tenant_id, &message, now).await?;
                    Ok(PendingPoll::Replaced)
                }
                Some(ErrorCode::SignatureInvalid) => {
                    record_link_error(&mut link, &code, &message, now);
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(|error| error.to_string())?;
                    Ok(PendingPoll::Failed(message))
                }
                _ => {
                    if error.code().is_none()
                        || matches!(error.code(), Some(ErrorCode::ServicesUnavailable))
                    {
                        record_link_error(&mut link, &code, &message, now);
                        changed = true;
                    }
                    if changed {
                        state
                            .depot
                            .tenant_service_link_save(&link)
                            .await
                            .map_err(|error| error.to_string())?;
                    }
                    Ok(PendingPoll::Failed(message))
                }
            }
        }
    }
}

pub async fn poll_pending_links(state: &ApiState) -> Result<(), String> {
    let links = state
        .depot
        .tenant_service_link_list()
        .await
        .map_err(|error| error.to_string())?;
    for link in links {
        if link.status != TenantServiceLinkStatus::Pending || !link.link_id.starts_with("tl_") {
            // Only Worker-assigned links can be polled; Cloud provisioning rows
            // have a local placeholder until POST /internal/cloud/tenants succeeds.
            continue;
        }
        match poll_pending_link(state, link).await {
            Ok(PendingPoll::Failed(message)) => {
                eprintln!("services pending link poll failed: {message}");
            }
            Ok(_) => {}
            Err(error) => eprintln!("services pending link poll failed: {error}"),
        }
    }
    Ok(())
}

/// Make a signed `GET /tenants/me` for an active link and apply the result.
///
/// Returns the updated link and Worker response on success, or `None` when the
/// call failed (its error or status change is still recorded on the link).
pub(crate) async fn refresh_active_link(
    state: &ApiState,
    mut link: TenantServiceLink,
) -> Result<Option<(TenantServiceLink, types::TenantResponse)>, String> {
    let now = state.now();
    let key = decrypt_link_key(state, &link)?;
    let client = signer_for_link(state, &link, key);
    match client.get_tenant(None).await {
        Ok(response) => {
            set_billing_status(&mut link, response.billing_status.as_deref());
            link.last_success_at = Some(now);
            clear_link_error(&mut link);
            state
                .depot
                .tenant_service_link_save(&link)
                .await
                .map_err(|error| error.to_string())?;
            let tenant = response.value;
            return Ok(Some((link, tenant)));
        }
        Err(error) => {
            let (code, message, billing) = error_details(&error);
            set_billing_status(&mut link, billing.as_deref());
            match error.code() {
                Some(ErrorCode::LinkRevoked) => {
                    link.status = TenantServiceLinkStatus::Revoked;
                    record_link_error(&mut link, &code, &message, now);
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(|error| error.to_string())?;
                    fail_pending_outbox(state, &link.tenant_id, &message, now).await?;
                }
                Some(ErrorCode::LinkKeyReplaced) => {
                    link.status = TenantServiceLinkStatus::Replaced;
                    link.encrypted_private_key = None;
                    link.next_private_key = None;
                    record_link_error(&mut link, &code, &message, now);
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(|error| error.to_string())?;
                    fail_pending_outbox(state, &link.tenant_id, &message, now).await?;
                }
                _ => {
                    record_link_error(&mut link, &code, &message, now);
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(|error| error.to_string())?;
                }
            }
        }
    }
    Ok(None)
}

fn fail_row(row: &mut ServiceOutboxRow, now: Timestamp, error: String) {
    row.state = ServiceOutboxState::Failed;
    row.last_error = Some(error);
    row.completed_at = Some(now);
    row.locked_until = None;
}

fn retry_row(row: &mut ServiceOutboxRow, now: Timestamp, delay: i64, error: String) {
    row.state = ServiceOutboxState::Pending;
    row.next_attempt_at = now.add_seconds(delay);
    row.last_error = Some(error);
    row.locked_until = None;
}

pub async fn process_outbox_due(state: &ApiState) -> Result<(), String> {
    let now = state.now();
    let expired = state
        .depot
        .service_outbox_expire(now)
        .await
        .map_err(|error| error.to_string())?;
    for row in expired {
        if row.kind == ServiceOutboxKind::ApnsSign {
            expire_apple_request(state, &row.tenant_id, &row.id, &row.payload, now).await;
        }
    }
    loop {
        let claimed = state
            .depot
            .service_outbox_claim_due(now, now.add_seconds(OUTBOX_LEASE_SECONDS), 20)
            .await
            .map_err(|error| error.to_string())?;
        if claimed.is_empty() {
            break;
        }
        for row in claimed {
            if let Err(error) = process_outbox_row(state, row).await {
                eprintln!("services outbox row failed unexpectedly: {error}");
            }
        }
    }
    let _ = state.depot.service_outbox_prune(now).await;
    Ok(())
}

async fn process_outbox_row(state: &ApiState, mut row: ServiceOutboxRow) -> Result<(), String> {
    let now = state.now();
    let Some(mut link) = state
        .depot
        .tenant_service_link_get(&row.tenant_id)
        .await
        .map_err(|error| error.to_string())?
    else {
        fail_row(&mut row, now, "not linked".to_owned());
        let _ = state.depot.service_outbox_save(&row).await;
        return Ok(());
    };
    if link.status != TenantServiceLinkStatus::Active {
        fail_row(&mut row, now, format!("link is {}", link.status.as_str()));
        if row.kind == ServiceOutboxKind::ApnsSign {
            expire_apple_request(state, &row.tenant_id, &row.id, &row.payload, now).await;
        }
        let _ = state.depot.service_outbox_save(&row).await;
        return Ok(());
    }
    let key = match decrypt_link_key(state, &link) {
        Ok(key) => key,
        Err(error) => {
            fail_row(&mut row, now, error);
            let _ = state.depot.service_outbox_save(&row).await;
            return Ok(());
        }
    };
    enum ParsedRequest {
        Email(EmailPayload),
        ApnsSign(ApnsSignPayload),
    }
    let parsed = match row.kind {
        ServiceOutboxKind::Email => {
            decrypt_payload::<EmailPayload>(state, &row.id, &row.payload).map(ParsedRequest::Email)
        }
        ServiceOutboxKind::ApnsSign => {
            decrypt_payload::<ApnsSignPayload>(state, &row.id, &row.payload)
                .map(ParsedRequest::ApnsSign)
        }
    };
    let parsed = match parsed {
        Ok(parsed) => parsed,
        Err(error) => {
            fail_row(&mut row, now, error);
            if row.kind == ServiceOutboxKind::ApnsSign {
                expire_apple_request(state, &row.tenant_id, &row.id, &row.payload, now).await;
            }
            state
                .depot
                .service_outbox_save(&row)
                .await
                .map_err(|error| error.to_string())?;
            return Ok(());
        }
    };
    row.attempts = row.attempts.saturating_add(1);
    let client = signer_for_link(state, &link, key);
    let result = match parsed {
        ParsedRequest::Email(payload) => {
            let params = match payload.params {
                Value::Object(map) => map,
                _ => serde_json::Map::new(),
            };
            let body = types::SendEmailRequest {
                template_id: payload.template_id,
                to: payload.to,
                params,
            };
            client
                .send_email(Some(&row.id), &body)
                .await
                .map(|response| (response.billing_status, response.value.message_id))
        }
        ParsedRequest::ApnsSign(payload) => {
            let body = types::SignApnsCsrRequest {
                csr_der: payload.csr_der,
            };
            client
                .sign_apns_csr(&row.id, &body)
                .await
                .map(|response| (response.billing_status, response.value.plist))
        }
    };
    match result {
        Ok((billing, outcome)) => {
            set_billing_status(&mut link, billing.as_deref());
            link.last_success_at = Some(now);
            clear_link_error(&mut link);
            state
                .depot
                .tenant_service_link_save(&link)
                .await
                .map_err(|error| error.to_string())?;
            if row.kind == ServiceOutboxKind::ApnsSign
                && let Ok(payload) =
                    decrypt_payload::<ApnsSignPayload>(state, &row.id, &row.payload)
                && let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(&outcome)
            {
                let _ = state
                    .depot
                    .apple_apns_request_set_state(
                        &row.tenant_id,
                        &payload.apns_request_id,
                        "signed",
                        Some(&bytes),
                        now,
                    )
                    .await;
            }
            row.state = ServiceOutboxState::Done;
            row.result = Some(outcome);
            row.last_error = None;
            row.completed_at = Some(now);
            row.locked_until = None;
            state
                .depot
                .service_outbox_save(&row)
                .await
                .map_err(|error| error.to_string())?;
        }
        Err(error) => {
            let (code, message, billing) = error_details(&error);
            set_billing_status(&mut link, billing.as_deref());
            let combined = format!("{code}: {message}");
            match error.code() {
                Some(ErrorCode::BillingRequired | ErrorCode::ServicesUnavailable) => {
                    record_link_error(&mut link, &code, &message, now);
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(|error| error.to_string())?;
                    let delay = retry_delay_seconds(row.attempts);
                    retry_row(&mut row, now, delay, combined);
                    state
                        .depot
                        .service_outbox_save(&row)
                        .await
                        .map_err(|error| error.to_string())?;
                }
                Some(ErrorCode::RateLimited | ErrorCode::RequestInProgress) => {
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(|error| error.to_string())?;
                    let fallback = if error.code() == Some(&ErrorCode::RateLimited) {
                        60
                    } else {
                        120
                    };
                    let delay = rate_limit_delay(&error, fallback);
                    retry_row(&mut row, now, delay, combined);
                    state
                        .depot
                        .service_outbox_save(&row)
                        .await
                        .map_err(|error| error.to_string())?;
                }
                Some(ErrorCode::LinkNotActive) => {
                    record_link_error(&mut link, &code, &message, now);
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(|error| error.to_string())?;
                    let delay = retry_delay_seconds(row.attempts);
                    retry_row(&mut row, now, delay, combined);
                    state
                        .depot
                        .service_outbox_save(&row)
                        .await
                        .map_err(|error| error.to_string())?;
                }
                Some(ErrorCode::LinkNotFound) => {
                    record_link_error(&mut link, &code, &message, now);
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(|error| error.to_string())?;
                    let delay = retry_delay_seconds(row.attempts);
                    retry_row(&mut row, now, delay, combined);
                    state
                        .depot
                        .service_outbox_save(&row)
                        .await
                        .map_err(|error| error.to_string())?;
                }
                Some(ErrorCode::LinkRevoked) => {
                    link.status = TenantServiceLinkStatus::Revoked;
                    record_link_error(&mut link, &code, &message, now);
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(|error| error.to_string())?;
                    fail_pending_outbox(state, &row.tenant_id, &combined, now).await?;
                }
                Some(ErrorCode::LinkKeyReplaced) => {
                    link.status = TenantServiceLinkStatus::Replaced;
                    link.encrypted_private_key = None;
                    link.next_private_key = None;
                    record_link_error(&mut link, &code, &message, now);
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(|error| error.to_string())?;
                    fail_pending_outbox(state, &row.tenant_id, &combined, now).await?;
                }
                Some(ErrorCode::SignatureInvalid) => {
                    record_link_error(&mut link, &code, &message, now);
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(|error| error.to_string())?;
                    fail_row(&mut row, now, combined);
                    if row.kind == ServiceOutboxKind::ApnsSign {
                        expire_apple_request(state, &row.tenant_id, &row.id, &row.payload, now)
                            .await;
                    }
                    state
                        .depot
                        .service_outbox_save(&row)
                        .await
                        .map_err(|error| error.to_string())?;
                }
                Some(
                    ErrorCode::RequestIdReused
                    | ErrorCode::InvalidTemplateParams
                    | ErrorCode::InvalidRequest
                    | ErrorCode::PublicKeyInUse
                    | ErrorCode::CodeInvalid
                    | ErrorCode::TooLarge
                    | ErrorCode::KeyMismatch
                    | ErrorCode::Unauthenticated
                    | ErrorCode::Forbidden,
                ) => {
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(|error| error.to_string())?;
                    fail_row(&mut row, now, combined);
                    if row.kind == ServiceOutboxKind::ApnsSign {
                        expire_apple_request(state, &row.tenant_id, &row.id, &row.payload, now)
                            .await;
                    }
                    state
                        .depot
                        .service_outbox_save(&row)
                        .await
                        .map_err(|error| error.to_string())?;
                }
                _ => {
                    // Transport, decoding and unknown Worker errors are retried until expiry.
                    record_link_error(&mut link, &code, &message, now);
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(|error| error.to_string())?;
                    let delay = retry_delay_seconds(row.attempts);
                    retry_row(&mut row, now, delay, combined);
                    state
                        .depot
                        .service_outbox_save(&row)
                        .await
                        .map_err(|error| error.to_string())?;
                }
            }
        }
    }
    Ok(())
}

/// Queue `apns_certificate_expiring` emails at 30 and 7 days before expiry.
pub async fn check_apns_expiry_notices(state: &ApiState) -> Result<(), String> {
    let now = state.now();
    let links = state
        .depot
        .tenant_service_link_list()
        .await
        .map_err(|error| error.to_string())?;
    for mut link in links {
        if link.status != TenantServiceLinkStatus::Active || link.encrypted_private_key.is_none() {
            continue;
        }
        let records = state
            .depot
            .apple_apns_request_list(&link.tenant_id)
            .await
            .map_err(|error| error.to_string())?;
        let Some(record) = active_record(&records) else {
            continue;
        };
        let Some(not_after) = record.not_after else {
            continue;
        };
        if not_after <= now {
            continue;
        }
        let threshold = if not_after <= now.add_days(7) {
            7
        } else if not_after <= now.add_days(30) {
            30
        } else {
            continue;
        };
        let notice = format!("{}:{threshold}", not_after.unix_timestamp());
        if link.apns_expiry_notice.as_deref() == Some(notice.as_str()) {
            continue;
        }
        let accounts = state
            .depot
            .tenant_accounts_list(&link.tenant_id)
            .await
            .map_err(|error| error.to_string())?;
        if accounts.is_empty() {
            continue;
        }
        if let Some(mailer) = state.mailer.clone() {
            let tenant_name = state
                .depot
                .tenant_get(&link.tenant_id)
                .await
                .map_err(|error| error.to_string())?
                .map(|tenant| tenant.name)
                .unwrap_or_else(|| link.tenant_id.to_string());
            let origin = state
                .public_url
                .clone()
                .unwrap_or_else(|| "this server".to_owned());
            let expires_at = not_after.unix_timestamp();
            let date = format_iso_date(expires_at);
            let subject = "Your Apple push certificate expires soon";
            let body = format!(
                "The Apple push (APNs) certificate for {tenant_name} expires on {date}.\n\nApple devices stop receiving management commands once it expires. Renew it from the same Apple ID that created it, using your Mattrax server at {origin}.\n"
            );
            let mut failed = None;
            for account in accounts {
                if let Err(error) = mailer.send_raw(&account, subject, &body).await {
                    failed = Some(error.to_string());
                    break;
                }
            }
            if let Some(error) = failed {
                eprintln!("services: could not send APNs expiry email: {error}");
                continue;
            }
        } else {
            for account in accounts {
                enqueue_email(
                    state,
                    &link.tenant_id,
                    &account,
                    "apns_certificate_expiring",
                    json!({ "expires_at": not_after.unix_timestamp() }),
                    now,
                )
                .await?;
            }
        }
        link.apns_expiry_notice = Some(notice);
        state
            .depot
            .tenant_service_link_save(&link)
            .await
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn format_iso_date(unix_seconds: i64) -> String {
    let days = unix_seconds.div_euclid(86_400);
    // Civil date from Unix days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    format!("{year:04}-{month:02}-{day:02}")
}

pub(crate) async fn send_login_code_via_services(
    state: &ApiState,
    tenant: &TenantId,
    link: &TenantServiceLink,
    to: &Email,
    code: &str,
) -> Result<(), String> {
    let now = state.now();
    let mut link = link.clone();
    let key = decrypt_link_key(state, &link)?;
    let client = signer_for_link(state, &link, key);
    let request = types::SendEmailRequest {
        template_id: "login_code".to_owned(),
        to: to.as_str().to_owned(),
        params: serde_json::Map::from_iter([("code".to_owned(), Value::String(code.to_owned()))]),
    };
    match client.send_email(None, &request).await {
        Ok(response) => {
            set_billing_status(&mut link, response.billing_status.as_deref());
            link.last_success_at = Some(now);
            clear_link_error(&mut link);
            state
                .depot
                .tenant_service_link_save(&link)
                .await
                .map_err(|error| error.to_string())?;
            Ok(())
        }
        Err(error) => {
            let (code, message, billing) = error_details(&error);
            set_billing_status(&mut link, billing.as_deref());
            match error.code() {
                Some(ErrorCode::LinkRevoked) => {
                    link.status = TenantServiceLinkStatus::Revoked;
                    record_link_error(&mut link, &code, &message, now);
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(|error| error.to_string())?;
                    let _ = fail_pending_outbox(state, tenant, &message, now).await;
                }
                Some(ErrorCode::LinkKeyReplaced) => {
                    link.status = TenantServiceLinkStatus::Replaced;
                    link.encrypted_private_key = None;
                    link.next_private_key = None;
                    record_link_error(&mut link, &code, &message, now);
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(|error| error.to_string())?;
                    let _ = fail_pending_outbox(state, tenant, &message, now).await;
                }
                Some(ErrorCode::RateLimited | ErrorCode::RequestInProgress) => {
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(|error| error.to_string())?;
                }
                _ => {
                    record_link_error(&mut link, &code, &message, now);
                    state
                        .depot
                        .tenant_service_link_save(&link)
                        .await
                        .map_err(|error| error.to_string())?;
                }
            }
            Err(error.to_string())
        }
    }
}

/// Find an active linked tenant whose configuration lists this account email.
pub(crate) async fn active_link_for_account(
    state: &ApiState,
    email: &Email,
) -> Result<Option<(TenantId, TenantServiceLink)>, String> {
    let tenants = state
        .depot
        .tenant_list_for(email, false)
        .await
        .map_err(|error| error.to_string())?;
    for tenant in tenants {
        if let Some(link) = state
            .depot
            .tenant_service_link_get(&tenant.id)
            .await
            .map_err(|error| error.to_string())?
            && link.status == TenantServiceLinkStatus::Active
            && link.encrypted_private_key.is_some()
        {
            return Ok(Some((tenant.id, link)));
        }
    }
    Ok(None)
}

/// Whether any tenant has an active link that can carry login codes.
pub(crate) async fn has_active_link(state: &ApiState) -> Result<bool, String> {
    let links = state
        .depot
        .tenant_service_link_list()
        .await
        .map_err(|error| error.to_string())?;
    Ok(links.iter().any(|link| {
        link.status == TenantServiceLinkStatus::Active && link.encrypted_private_key.is_some()
    }))
}

/// Background loop: pending link polling, outbox draining and expiry notices.
pub async fn run(state: Arc<ApiState>) {
    loop {
        tick(&state).await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

pub async fn tick(state: &ApiState) {
    if let Err(error) = poll_pending_links(state).await {
        eprintln!("services pending link poll: {error}");
    }
    if let Err(error) = process_outbox_due(state).await {
        eprintln!("services outbox: {error}");
    }
    if let Err(error) = check_apns_expiry_notices(state).await {
        eprintln!("services expiry notices: {error}");
    }
    #[cfg(feature = "cloud")]
    crate::cloud::tick(state).await;
}
