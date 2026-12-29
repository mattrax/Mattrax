//! Apple Push Notification service (APNs) delivery.
//!
//! Each server talks to Apple directly over HTTP/2 using the tenant's most
//! recently imported APNs certificate. Certificates are managed with
//! `mttx apple apns`, not configuration, so renewing one takes effect
//! immediately.

use std::time::Duration;

use android_dm_protocol::{CommandId, DeviceId};
use bytes::Bytes;
use http::header::CONTENT_TYPE;
use http::{HeaderName, HeaderValue, Method, StatusCode};
use mttx_depot::{
    ApnsCertificate, ApnsState, AppleApnsRecord, Depot, Device, DeviceChange, DeviceListFilter,
    DevicePlatform, DeviceState,
};
use mttx_domain::{TenantId, Timestamp};

use crate::crypto::SecretCrypto;
use crate::state::ApiState;
use mttx_egress::{ClientIdentity, Policy, Request};

#[derive(Clone, Debug)]
pub struct ApnsCredentials {
    pub topic: String,
    pub cert_pem: String,
    pub key_pem: String,
}

/// Encryption purpose for the private key of an APNs request.
pub fn key_purpose(tenant: &TenantId, id: &str) -> String {
    format!("mattrax apple apns request {tenant} {id}")
}

/// The certificate the server pushes with: the most recently imported one.
pub(crate) fn active_record(
    records: &[AppleApnsRecord],
) -> Option<(&AppleApnsRecord, &ApnsCertificate)> {
    records
        .iter()
        .filter_map(|record| match &record.state {
            ApnsState::Signed { .. } => None,
            ApnsState::Imported(certificate) => Some((record, certificate)),
        })
        .max_by_key(|(_, certificate)| certificate.imported_at)
}

pub async fn active_credentials(
    depot: &Depot,
    crypto: &SecretCrypto,
    now: Timestamp,
    tenant: &TenantId,
) -> Result<Option<ApnsCredentials>, String> {
    let records = depot
        .apple_apns_request_list(tenant)
        .await
        .map_err(|error| error.to_string())?;
    let Some((record, certificate)) = active_record(&records) else {
        return Ok(None);
    };
    let key_pem = crypto
        .decrypt_bytes(
            &key_purpose(tenant, record.id.as_str()),
            &record.encrypted_key,
        )
        .map_err(|error| format!("decrypt APNs private key: {error}"))?;
    let key_pem =
        String::from_utf8(key_pem).map_err(|_| "APNs private key is not UTF-8".to_owned())?;
    if certificate.not_after <= now {
        return Err("APNs certificate has expired".to_owned());
    }
    Ok(Some(ApnsCredentials {
        topic: certificate.topic.clone(),
        cert_pem: certificate.certificate_pem.clone(),
        key_pem,
    }))
}

fn client_identity(credentials: &ApnsCredentials) -> ClientIdentity {
    ClientIdentity::from_pem(format!("{}\n{}", credentials.cert_pem, credentials.key_pem))
}

/// Why a push was not delivered.
#[derive(Debug)]
enum PushError {
    /// Apple rejected the device token, so it should be cleared and not retried.
    Rejected(String),
    /// Any other failure, which is worth retrying.
    Failed(String),
}

impl std::fmt::Display for PushError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Rejected(detail) => write!(f, "APNS_TOKEN_REJECTED:{detail}"),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ApnsOutcome {
    Delivered,
    Rejected,
    Retryable,
}

fn classify_apns_response(status: StatusCode, body: &str) -> ApnsOutcome {
    if status.is_success() {
        return ApnsOutcome::Delivered;
    }
    if status == StatusCode::GONE
        || body.contains("BadDeviceToken")
        || body.contains("Unregistered")
        || body.contains("DeviceTokenNotForTopic")
    {
        return ApnsOutcome::Rejected;
    }
    ApnsOutcome::Retryable
}

const PUSH_ATTEMPTS: u32 = 3;

fn retry_delay(attempt: u32) -> Option<Duration> {
    (attempt + 1 < PUSH_ATTEMPTS).then(|| Duration::from_millis(250 * (1 << attempt.min(16))))
}

async fn send_once(
    state: &ApiState,
    identity: &ClientIdentity,
    apns_url: &str,
    topic: &str,
    token: &[u8],
    push_magic: &str,
) -> Result<StatusCode, PushError> {
    let url = url::Url::parse(&format!("{apns_url}/3/device/{}", hex::encode(token)))
        .map_err(|error| PushError::Failed(format!("invalid APNs URL: {error}")))?;
    let mut request = Request::new(Method::POST, url);
    request.client_identity = Some(identity.clone());
    request
        .headers
        .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    request.headers.insert(
        HeaderName::from_static("apns-push-type"),
        HeaderValue::from_static("mdm"),
    );
    request.headers.insert(
        HeaderName::from_static("apns-priority"),
        HeaderValue::from_static("10"),
    );
    if let Ok(value) = HeaderValue::from_str(topic) {
        request
            .headers
            .insert(HeaderName::from_static("apns-topic"), value);
    }
    request.body = Bytes::from(serde_json::json!({"mdm": push_magic}).to_string());
    let response = state
        .net
        .egress
        .send(Policy::Trusted, request)
        .await
        .map_err(|error| PushError::Failed(format!("APNs request failed: {error}")))?;
    let status = response.status;
    let text = String::from_utf8_lossy(&response.body).into_owned();
    match classify_apns_response(status, &text) {
        ApnsOutcome::Delivered => Ok(status),
        ApnsOutcome::Rejected => Err(PushError::Rejected(format!("{status}:{text}"))),
        ApnsOutcome::Retryable => Err(PushError::Failed(format!(
            "APNs rejected push ({status}): {text}"
        ))),
    }
}

async fn send_with_retries(
    state: &ApiState,
    credentials: &ApnsCredentials,
    token: &[u8],
    push_magic: &str,
) -> Result<(), PushError> {
    let identity = client_identity(credentials);
    let mut last_error = PushError::Failed(String::new());
    for attempt in 0..PUSH_ATTEMPTS {
        match send_once(
            state,
            &identity,
            &state.server.apns_url,
            &credentials.topic,
            token,
            push_magic,
        )
        .await
        {
            Ok(_) => return Ok(()),
            Err(error @ PushError::Rejected(_)) => return Err(error),
            Err(error) => {
                last_error = error;
                if let Some(delay) = retry_delay(attempt) {
                    tokio::time::sleep(delay).await;
                }
            }
        }
    }
    Err(last_error)
}

/// Send a push to one device, clearing its token when Apple rejects it.
///
/// Errors are logged and returned so callers waiting on a check-in can
/// record why the device was not woken.
pub async fn push_device(
    state: &ApiState,
    tenant: &TenantId,
    device: &Device,
) -> Result<(), String> {
    let Some((token, push_magic)) = device.apple().and_then(|apple| apple.push()) else {
        return Err("the device has not registered an APNs push token".to_owned());
    };
    let credentials = match active_credentials(
        &state.store.depot,
        &state.secrets.crypto,
        state.now(),
        tenant,
    )
    .await
    {
        Ok(Some(credentials)) => credentials,
        Ok(None) => {
            tracing::warn!(%tenant, "apple push: tenant has no active APNs certificate");
            return Err("the tenant has no active APNs certificate".to_owned());
        }
        Err(error) => {
            tracing::error!(%tenant, %error, "apple push: APNs certificate is unusable");
            return Err(format!("the tenant APNs certificate is unusable: {error}"));
        }
    };
    match send_with_retries(state, &credentials, token, push_magic).await {
        Ok(()) => {
            let now = state.now();
            if let Err(error) = state
                .store
                .depot
                .device_change(tenant, &device.id, DeviceChange::Woken, now)
                .await
            {
                tracing::error!(%tenant, device = %device.id, %error, "apple push: could not record wake time");
            }
            Ok(())
        }
        Err(error @ PushError::Rejected(_)) => {
            tracing::warn!(%tenant, device = %device.id, %error, "apple push: clearing rejected token");
            let now = state.now();
            if let Err(error) = state
                .store
                .depot
                .device_change(tenant, &device.id, DeviceChange::ClearPush, now)
                .await
            {
                tracing::error!(%tenant, device = %device.id, %error, "apple push: could not clear push token");
            }
            Err("APNs rejected the device push token".to_owned())
        }
        Err(error) => {
            tracing::error!(%tenant, device = %device.id, %error, "apple push: could not push to device");
            Err(error.to_string())
        }
    }
}

/// Wake a device for an administrator sync: push the device channel and its
/// user channels, then record whether the device-channel push was accepted.
pub async fn push_sync(
    state: &ApiState,
    tenant: &TenantId,
    device: &Device,
    action_id: &CommandId,
) {
    let result = push_device(state, tenant, device).await;
    let now = state.now();
    let recorded = match &result {
        Ok(()) => {
            state
                .store
                .depot
                .device_action_mark_delivered(tenant, &device.id, action_id, now)
                .await
        }
        Err(error) => {
            state
                .store
                .depot
                .device_action_fail(
                    tenant,
                    &device.id,
                    action_id,
                    &format!("could not wake the device: {error}"),
                    now,
                )
                .await
        }
    };
    if let Err(error) = recorded {
        tracing::error!(action = %action_id, %error, "apple push: could not record sync delivery");
    }
    if result.is_err() {
        return;
    }
    push_user_channels(state, tenant, &device.id).await;
}

/// Push every user channel on a device.
async fn push_user_channels(state: &ApiState, tenant: &TenantId, device_id: &DeviceId) {
    let Ok(channels) = state
        .store
        .depot
        .apple_user_channel_list(tenant, device_id)
        .await
    else {
        return;
    };
    for channel in channels {
        push_user_channel(
            state,
            tenant,
            device_id,
            &channel.user_id,
            channel.push_token.as_deref(),
            channel.push_magic.as_deref(),
        )
        .await;
    }
}

pub async fn push_user_channel(
    state: &ApiState,
    tenant: &TenantId,
    device_id: &DeviceId,
    user_id: &str,
    token: Option<&[u8]>,
    push_magic: Option<&str>,
) {
    let (Some(token), Some(push_magic)) = (token, push_magic) else {
        return;
    };
    let credentials = match active_credentials(
        &state.store.depot,
        &state.secrets.crypto,
        state.now(),
        tenant,
    )
    .await
    {
        Ok(Some(credentials)) => credentials,
        _ => return,
    };
    match send_with_retries(state, &credentials, token, push_magic).await {
        Ok(()) => {}
        Err(error @ PushError::Rejected(_)) => {
            tracing::warn!(%tenant, device = %device_id, user = %user_id, %error, "apple push: clearing rejected user token");
            let _ = state
                .store
                .depot
                .apple_user_channel_clear_push(tenant, device_id, user_id)
                .await;
        }
        Err(error) => {
            tracing::error!(%tenant, device = %device_id, user = %user_id, %error, "apple push: could not push to user channel")
        }
    }
}

/// Push every enrolled Apple device (and its user channels) in a tenant.
pub async fn push_all(state: std::sync::Arc<ApiState>, tenant: TenantId) {
    let mut cursor = None;
    loop {
        let filter = DeviceListFilter {
            platform: Some(DevicePlatform::Apple),
            mode: None,
            state: Some(DeviceState::Enrolled),
            search: None,
            limit: 100,
            cursor: cursor.clone(),
        };
        let page = match state.store.depot.device_list_all(&tenant, filter).await {
            Ok(page) => page,
            Err(error) => {
                tracing::error!(%tenant, %error, "apple push: could not list devices");
                return;
            }
        };
        for device in &page.items {
            if device.apple().is_none() {
                continue;
            }
            let _ = push_device(&state, &tenant, device).await;
            push_user_channels(&state, &tenant, &device.id).await;
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tear_pbt::test]
    fn every_successful_apns_response_is_delivered(body: String) {
        assert_eq!(
            classify_apns_response(StatusCode::OK, &body),
            ApnsOutcome::Delivered
        );
        assert_eq!(
            classify_apns_response(StatusCode::ACCEPTED, &body),
            ApnsOutcome::Delivered
        );
    }

    #[tear_pbt::test]
    fn gone_and_rejected_tokens_are_rejected_while_other_failures_retry(status: u16, body: String) {
        let Ok(status) = StatusCode::from_u16(status) else {
            return;
        };
        let outcome = classify_apns_response(status, &body);
        if status.is_success() {
            assert_eq!(outcome, ApnsOutcome::Delivered);
        } else if status == StatusCode::GONE || body.contains("BadDeviceToken") {
            assert_eq!(outcome, ApnsOutcome::Rejected);
        }
    }

    #[test]
    fn retries_are_delayed_twice_then_stopped() {
        assert_eq!(retry_delay(0), Some(Duration::from_millis(250)));
        assert_eq!(retry_delay(1), Some(Duration::from_millis(500)));
        assert_eq!(retry_delay(2), None);
        assert_eq!(retry_delay(100), None);
    }
}
