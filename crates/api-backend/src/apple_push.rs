//! Apple Push Notification service (APNs) delivery.
//!
//! Each server talks to Apple directly over HTTP/2 using the tenant's most
//! recently imported APNs certificate. Certificates are managed with
//! `mttx apple apns`, not configuration, so renewing one takes effect
//! immediately.

use std::fmt;
use std::time::Duration;

use mttx_depot::{AppleApnsRequestRecord, AppleDeviceFilter, AppleDeviceRecord};
use mttx_domain::{TenantId, Timestamp};
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};

use crate::state::ApiState;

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
pub(crate) fn active_record(records: &[AppleApnsRequestRecord]) -> Option<&AppleApnsRequestRecord> {
    records
        .iter()
        .filter(|record| record.state == "imported")
        .max_by_key(|record| record.completed_at)
}

pub async fn active_credentials(
    state: &ApiState,
    tenant: &TenantId,
) -> Result<Option<ApnsCredentials>, String> {
    let records = state
        .depot
        .apple_apns_request_list(tenant)
        .await
        .map_err(|error| error.to_string())?;
    let Some(record) = active_record(&records) else {
        return Ok(None);
    };
    let cert_pem = record
        .certificate_pem
        .clone()
        .ok_or_else(|| "imported APNs certificate is missing".to_owned())?;
    let key_pem = state
        .crypto
        .decrypt_bytes(&key_purpose(tenant, &record.id), &record.encrypted_key)
        .map_err(|error| format!("decrypt APNs private key: {error}"))?;
    let key_pem =
        String::from_utf8(key_pem).map_err(|_| "APNs private key is not UTF-8".to_owned())?;
    let topic = record
        .topic
        .clone()
        .ok_or_else(|| "imported APNs certificate has no topic".to_owned())?;
    if record
        .not_after
        .is_some_and(|not_after| not_after <= Timestamp::now())
    {
        return Err("APNs certificate has expired".to_owned());
    }
    Ok(Some(ApnsCredentials {
        topic,
        cert_pem,
        key_pem,
    }))
}

enum PushError {
    Rejected(String),
    Failed(String),
}

impl fmt::Display for PushError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rejected(detail) => write!(f, "APNS_TOKEN_REJECTED:{detail}"),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

fn client_with_identity(credentials: &ApnsCredentials) -> Result<reqwest::Client, String> {
    crate::install_tls_provider();
    let pem = format!("{}\n{}", credentials.cert_pem, credentials.key_pem);
    let identity = reqwest::Identity::from_pem(pem.as_bytes())
        .map_err(|error| format!("could not build APNs identity: {error}"))?;
    reqwest::Client::builder()
        .identity(identity)
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|error| format!("could not build APNs client: {error}"))
}

async fn send_once(
    client: &reqwest::Client,
    apns_url: &str,
    topic: &str,
    token: &[u8],
    push_magic: &str,
) -> Result<(), PushError> {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert("apns-push-type", HeaderValue::from_static("mdm"));
    headers.insert("apns-priority", HeaderValue::from_static("10"));
    if let Ok(value) = HeaderValue::from_str(topic) {
        headers.insert("apns-topic", value);
    }
    let response = client
        .post(format!("{apns_url}/3/device/{}", hex::encode(token)))
        .headers(headers)
        .body(serde_json::json!({ "mdm": push_magic }).to_string())
        .send()
        .await
        .map_err(|error| PushError::Failed(format!("APNs request failed: {error}")))?;
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let text = response.text().await.unwrap_or_default();
    if status == reqwest::StatusCode::GONE
        || text.contains("BadDeviceToken")
        || text.contains("Unregistered")
        || text.contains("DeviceTokenNotForTopic")
    {
        return Err(PushError::Rejected(format!("{status}:{text}")));
    }
    Err(PushError::Failed(format!(
        "APNs rejected push ({status}): {text}"
    )))
}

async fn send_with_retries(
    state: &ApiState,
    credentials: &ApnsCredentials,
    token: &[u8],
    push_magic: &str,
) -> Result<(), PushError> {
    let client = client_with_identity(credentials).map_err(PushError::Failed)?;
    let mut last_error = String::new();
    for attempt in 0..3u32 {
        match send_once(
            &client,
            &state.apns_url,
            &credentials.topic,
            token,
            push_magic,
        )
        .await
        {
            Ok(()) => return Ok(()),
            Err(PushError::Rejected(detail)) => return Err(PushError::Rejected(detail)),
            Err(PushError::Failed(error)) => {
                last_error = error;
                if attempt < 2 {
                    tokio::time::sleep(Duration::from_millis(250 * (1 << attempt))).await;
                }
            }
        }
    }
    Err(PushError::Failed(last_error))
}

/// Send a push to one device, clearing its token when Apple rejects it.
pub async fn push_device(
    state: &ApiState,
    tenant: &TenantId,
    device: &AppleDeviceRecord,
) -> Result<(), String> {
    let (Some(token), Some(push_magic)) =
        (device.push_token.as_deref(), device.push_magic.as_deref())
    else {
        return Err("the device has not registered an APNs push token".to_owned());
    };
    let credentials = match active_credentials(state, tenant).await {
        Ok(Some(credentials)) => credentials,
        Ok(None) => {
            eprintln!("apple push: tenant {tenant} has no active APNs certificate");
            return Err("the tenant has no active APNs certificate".to_owned());
        }
        Err(error) => {
            eprintln!("apple push: tenant {tenant} APNs certificate error: {error}");
            return Err(format!("the tenant APNs certificate is unusable: {error}"));
        }
    };
    match send_with_retries(state, &credentials, token, push_magic).await {
        Ok(()) => Ok(()),
        Err(error @ PushError::Rejected(_)) => {
            eprintln!(
                "apple push: clearing rejected token for device {}: {error}",
                device.id
            );
            if let Err(error) = state
                .depot
                .apple_device_clear_push(tenant, &device.id)
                .await
            {
                eprintln!("apple push: could not clear push token: {error}");
            }
            Err("APNs rejected the device push token".to_owned())
        }
        Err(error) => {
            eprintln!(
                "apple push: could not push to device {}: {error}",
                device.id
            );
            Err(error.to_string())
        }
    }
}

/// Wake a device for an administrator sync: push the device channel and its
/// user channels, then record whether the device-channel push was accepted.
pub async fn push_sync(
    state: &ApiState,
    tenant: &TenantId,
    device: &AppleDeviceRecord,
    action_id: &str,
) {
    let result = push_device(state, tenant, device).await;
    let now = Timestamp::now();
    let recorded = match &result {
        Ok(()) => {
            state
                .depot
                .device_action_mark_delivered(tenant, &device.id, action_id, now)
                .await
        }
        Err(error) => {
            state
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
        eprintln!("apple push: could not record sync delivery for {action_id}: {error}");
    }
    if result.is_err() {
        return;
    }
    if let Ok(channels) = state
        .depot
        .apple_user_channel_list(tenant, &device.id)
        .await
    {
        for channel in channels {
            push_user_channel(
                state,
                tenant,
                &device.id,
                &channel.user_id,
                channel.push_token.as_deref(),
                channel.push_magic.as_deref(),
            )
            .await;
        }
    }
}

/// Send a push to one user channel.
pub async fn push_user_channel(
    state: &ApiState,
    tenant: &TenantId,
    device_id: &str,
    user_id: &str,
    token: Option<&[u8]>,
    push_magic: Option<&str>,
) {
    let (Some(token), Some(push_magic)) = (token, push_magic) else {
        return;
    };
    let credentials = match active_credentials(state, tenant).await {
        Ok(Some(credentials)) => credentials,
        _ => return,
    };
    match send_with_retries(state, &credentials, token, push_magic).await {
        Ok(()) => {}
        Err(error @ PushError::Rejected(_)) => {
            eprintln!(
                "apple push: clearing rejected user token for device {device_id} user {user_id}: {error}"
            );
            let _ = state
                .depot
                .apple_user_channel_clear_push(tenant, device_id, user_id)
                .await;
        }
        Err(error) => {
            eprintln!("apple push: could not push to device {device_id} user {user_id}: {error}")
        }
    }
}

/// Push every enrolled Apple device (and its user channels) in a tenant.
pub async fn push_all(state: std::sync::Arc<ApiState>, tenant: TenantId) {
    let mut cursor = None;
    loop {
        let filter = AppleDeviceFilter {
            state: None,
            search: None,
            limit: 100,
            cursor: cursor.clone(),
        };
        let page = match state.depot.apple_device_list(&tenant, filter).await {
            Ok(page) => page,
            Err(error) => {
                eprintln!("apple push: could not list devices for {tenant}: {error}");
                return;
            }
        };
        for device in &page.items {
            if device.state != mttx_depot::AppleDeviceState::Enrolled {
                continue;
            }
            let _ = push_device(&state, &tenant, device).await;
            if let Ok(channels) = state
                .depot
                .apple_user_channel_list(&tenant, &device.id)
                .await
            {
                for channel in channels {
                    push_user_channel(
                        &state,
                        &tenant,
                        &device.id,
                        &channel.user_id,
                        channel.push_token.as_deref(),
                        channel.push_magic.as_deref(),
                    )
                    .await;
                }
            }
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
}
