//! Apple Push Notification service (APNs) delivery.
//!
//! Each server talks to Apple directly over HTTP/2 using the APNs certificate
//! and key from the tenant's active deployment.

use std::time::Duration;

use mttx_config_schema::ResolvedConfig;
use mttx_depot::{AppleDeviceFilter, AppleDeviceRecord};
use mttx_domain::{DeploymentVersion, SecretRef, TenantId, Timestamp};
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};

use crate::deployment_secrets::load_secret_map;
use crate::state::ApiState;

#[derive(Clone, Debug)]
pub struct ApnsCredentials {
    pub topic: String,
    pub fingerprint: String,
    pub not_before: Timestamp,
    pub not_after: Timestamp,
    pub cert_pem: String,
    pub key_pem: String,
    pub certificate_ref: Option<SecretRef>,
    pub private_key_ref: Option<SecretRef>,
}

pub async fn credentials_from_config(
    state: &ApiState,
    tenant: &TenantId,
    version: DeploymentVersion,
    config: &ResolvedConfig,
) -> Result<Option<ApnsCredentials>, String> {
    let Some(apns) = &config
        .tenant
        .apple
        .as_ref()
        .and_then(|apple| apple.apns.as_ref())
    else {
        return Ok(None);
    };
    let cert_ref = apns.certificate.to_domain();
    let key_ref = apns.private_key.to_domain();
    let secrets = load_secret_map(state, tenant, version).await?;
    let cert_pem = secrets
        .get(&cert_ref)
        .cloned()
        .ok_or_else(|| format!("APNs certificate secret '{cert_ref}' is missing"))?;
    let key_pem = secrets
        .get(&key_ref)
        .cloned()
        .ok_or_else(|| format!("APNs private key secret '{key_ref}' is missing"))?;
    let cert = apple_certs::Certificate::from_pem(&cert_pem)
        .map_err(|error| format!("invalid APNs certificate: {error}"))?;
    let key = apple_certs::PrivateKey::from_pem(&key_pem)
        .map_err(|error| format!("invalid APNs private key: {error}"))?;
    if !cert.matches_private_key(&key) {
        return Err("APNs certificate and private key do not match".to_owned());
    }
    let topic = cert
        .subject()
        .user_id
        .ok_or_else(|| "APNs certificate is missing its topic".to_owned())?;
    if !topic.starts_with("com.apple.mgmt.") {
        return Err(format!(
            "APNs certificate topic '{topic}' is not a com.apple.mgmt topic"
        ));
    }
    let now = Timestamp::now().unix_timestamp();
    if cert.not_before() > now || cert.not_after() <= now {
        return Err("APNs certificate is outside its validity period".to_owned());
    }
    Ok(Some(ApnsCredentials {
        topic,
        fingerprint: cert.fingerprint_sha256(),
        not_before: Timestamp::from_unix_timestamp(cert.not_before())
            .map_err(|error| error.to_string())?,
        not_after: Timestamp::from_unix_timestamp(cert.not_after())
            .map_err(|error| error.to_string())?,
        cert_pem,
        key_pem,
        certificate_ref: Some(cert_ref),
        private_key_ref: Some(key_ref),
    }))
}

pub async fn active_credentials(
    state: &ApiState,
    tenant: &TenantId,
) -> Result<Option<ApnsCredentials>, String> {
    let Some(record) = state
        .depot
        .tenant_get(tenant)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    let Some(version) = record.active_deployment else {
        return Ok(None);
    };
    let Some(config) = state.active_config(tenant, version).await? else {
        return Ok(None);
    };
    credentials_from_config(state, tenant, version, &config).await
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
) -> Result<reqwest::StatusCode, String> {
    let url = format!("{apns_url}/3/device/{}", hex::encode(token));
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert("apns-push-type", HeaderValue::from_static("mdm"));
    headers.insert("apns-priority", HeaderValue::from_static("10"));
    if let Ok(value) = HeaderValue::from_str(topic) {
        headers.insert("apns-topic", value);
    }
    let body = serde_json::json!({"mdm": push_magic}).to_string();
    let response = client
        .post(url)
        .headers(headers)
        .body(body)
        .send()
        .await
        .map_err(|error| format!("APNs request failed: {error}"))?;
    let status = response.status();
    if status.is_success() {
        return Ok(status);
    }
    let text = response.text().await.unwrap_or_default();
    if status == reqwest::StatusCode::GONE
        || text.contains("BadDeviceToken")
        || text.contains("Unregistered")
        || text.contains("DeviceTokenNotForTopic")
    {
        return Err(format!("APNS_TOKEN_REJECTED:{status}:{text}"));
    }
    Err(format!("APNs rejected push ({status}): {text}"))
}

async fn send_with_retries(
    state: &ApiState,
    credentials: &ApnsCredentials,
    token: &[u8],
    push_magic: &str,
) -> Result<(), String> {
    let client = client_with_identity(credentials)?;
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
            Ok(_) => return Ok(()),
            Err(error) => {
                if error.starts_with("APNS_TOKEN_REJECTED:") {
                    return Err(error);
                }
                last_error = error;
                if attempt < 2 {
                    tokio::time::sleep(Duration::from_millis(250 * (1 << attempt))).await;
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
        Err(error) if error.starts_with("APNS_TOKEN_REJECTED:") => {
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
            Err(error)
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
        Err(error) if error.starts_with("APNS_TOKEN_REJECTED:") => {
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
