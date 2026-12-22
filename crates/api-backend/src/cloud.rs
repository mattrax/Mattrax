//! Hosted Mattrax Cloud support: provisioning, billing status refresh, usage
//! metering and the free-tier device-limit warning/email.
//!
//! Everything here is inactive unless `MATTRAX_CLOUD_PLATFORM_KEY` is set, which
//! only the hosted deployment does. Core Mattrax only knows about tenant service links, the outbox and
//! warnings; this module adds a platform-signed client for `/internal/cloud/*`.
//!
//! Decisions:
//! - The platform private key comes from `MATTRAX_CLOUD_PLATFORM_KEY` (base64
//!   PKCS#8 DER) and its ID from `MATTRAX_CLOUD_PLATFORM_KEY_ID` (default
//!   `platform:1`). `MATTRAX_PUBLIC_URL` is the `server_origin`.
//! - Tenant provisioning saves a pending local row with the generated link key
//!   before calling the Worker. If the call fails, the tenant is still created;
//!   the key is kept encrypted in that row and the cloud tick retries with
//!   backoff. The row uses a local `cloud-pending:` link ID until the Worker
//!   returns the real `tl_...` ID, and core pending polling ignores it.
//! - Per-process state tracks known hosted links, last usage report/period,
//!   provisioning backoff and the one-time device-limit email.
//! - A hosted link is discovered as hosted from the Worker's `GET /tenants/me`
//!   `kind` field (and remembered in memory). Its free-tier warning/email uses
//!   the trailing 30-day active device count.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use mttx_api::TenantWarning;
use mttx_depot::{TenantServiceLink, TenantServiceLinkStatus};
use mttx_domain::{Tenant, TenantId, Timestamp};
use mttx_services_sdk::{ErrorCode, SignedClient, SigningKey, types};
use ruse::StatusCode;
use serde_json::json;

use crate::handlers_services::HandlerError;
use crate::services;
use crate::state::ApiState;

/// Devices per hosted tenant that are always free.
pub const FREE_DEVICE_LIMIT: u32 = 5;
/// How often the usage/metering cycle runs.
const CYCLE_SECONDS: i64 = 3600;
/// How often to report ongoing-period usage.
const USAGE_REPORT_INTERVAL_SECONDS: i64 = 3600;
/// Report once in this window before a period ends.
const PERIOD_END_WINDOW_SECONDS: i64 = 300;
/// Window used to count active devices for the free-tier warning and email.
const ACTIVE_DEVICE_WINDOW_SECONDS: i64 = 30 * 24 * 3600;
/// Bootstrap period start before the Worker tells us the Stripe period. Stripe
/// accepts meter events up to 35 days back, and monthly period starts are at
/// most 31 days old, so 34 days is always inside the Worker's accepted range.
const BOOTSTRAP_LOOKBACK_SECONDS: i64 = 34 * 24 * 3600;
const PENDING_PREFIX: &str = "cloud-pending:";

/// The Cloud platform key and per-process scheduling state.
pub struct Cloud {
    key: SigningKey,
    key_id: String,
    runtime: Mutex<Runtime>,
}

impl std::fmt::Debug for Cloud {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cloud")
            .field("key_id", &self.key_id)
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct Runtime {
    hosted_links: HashSet<String>,
    last_cycle_at: Option<i64>,
    provisioning: HashMap<TenantId, Backoff>,
    usage: HashMap<String, UsageState>,
    limit_notified: HashSet<String>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Backoff {
    attempts: u32,
    next_attempt_at: Option<i64>,
}

#[derive(Clone, Debug, Default)]
struct UsageState {
    period_start: Option<i64>,
    period_end: Option<i64>,
    last_report_at: Option<i64>,
    next_attempt_at: Option<i64>,
    attempts: u32,
}

impl Cloud {
    /// Cloud mode from the environment, or `None` when
    /// `MATTRAX_CLOUD_PLATFORM_KEY` is unset (a self-hosted server).
    pub(crate) fn from_env() -> Result<Option<Self>, String> {
        let Some(encoded) = std::env::var("MATTRAX_CLOUD_PLATFORM_KEY")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
        else {
            return Ok(None);
        };
        let key_id = std::env::var("MATTRAX_CLOUD_PLATFORM_KEY_ID")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "platform:1".to_owned());
        Self::from_pkcs8_base64(&encoded, key_id).map(Some)
    }

    pub fn from_pkcs8_base64(encoded: &str, key_id: impl Into<String>) -> Result<Self, String> {
        let key_id = key_id.into();
        if !key_id.starts_with("platform:") || key_id.len() <= "platform:".len() {
            return Err(format!(
                "MATTRAX_CLOUD_PLATFORM_KEY_ID must look like platform:1, got '{key_id}'"
            ));
        }
        let key = SigningKey::from_pkcs8_base64(encoded).map_err(|error| {
            format!("MATTRAX_CLOUD_PLATFORM_KEY is not a valid base64 ML-DSA-65 PKCS#8 private key: {error}")
        })?;
        Ok(Self {
            key,
            key_id,
            runtime: Mutex::new(Runtime::default()),
        })
    }
}

fn runtime(cloud: &Cloud) -> std::sync::MutexGuard<'_, Runtime> {
    cloud
        .runtime
        .lock()
        .unwrap_or_else(|error| error.into_inner())
}

fn platform_client(state: &ApiState, cloud: &Cloud) -> SignedClient {
    SignedClient::for_platform(
        &state.services_url,
        cloud.key.clone(),
        cloud.key_id.clone(),
        services::server_version(),
    )
}

fn is_hosted(cloud: &Cloud, link: &TenantServiceLink) -> bool {
    runtime(cloud).hosted_links.contains(&link.link_id)
        || link.billing_status.as_deref() == Some("free")
}

fn is_paid(status: Option<&str>) -> bool {
    matches!(status, Some("active" | "past_due"))
}

fn is_subscription(status: Option<&str>) -> bool {
    matches!(status, Some("active" | "past_due" | "trialing"))
}

async fn save_billing_status(
    state: &ApiState,
    tenant: &TenantId,
    status: Option<&str>,
) -> Result<(), String> {
    let Some(status) = status.filter(|status| !status.is_empty()) else {
        return Ok(());
    };
    let Some(mut link) = state
        .depot
        .tenant_service_link_get(tenant)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Ok(());
    };
    if services::set_billing_status(&mut link, Some(status)) {
        state
            .depot
            .tenant_service_link_save(&link)
            .await
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Provision a hosted link for a freshly created Cloud tenant.
pub(crate) async fn provision_tenant(
    state: &ApiState,
    tenant: &Tenant,
    server_origin: String,
) -> Result<(), String> {
    let Some(cloud) = state.cloud.clone() else {
        return Ok(());
    };
    let key = SigningKey::generate().map_err(|error| error.to_string())?;
    let placeholder = format!("{PENDING_PREFIX}{}", key.fingerprint());
    let encrypted = services::encrypt_link_key(state, &tenant.id, &placeholder, &key)?;
    let now = state.now();
    let link = TenantServiceLink {
        tenant_id: tenant.id.clone(),
        link_id: placeholder,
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
        .tenant_service_link_save(&link)
        .await
        .map_err(|error| error.to_string())?;
    create_hosted_link(state, &cloud, tenant, &link, &key, &server_origin).await
}

async fn create_hosted_link(
    state: &ApiState,
    cloud: &Cloud,
    tenant: &Tenant,
    link: &TenantServiceLink,
    key: &SigningKey,
    server_origin: &str,
) -> Result<(), String> {
    let client = platform_client(state, cloud);
    let now = state.now();
    let body = types::CreateHostedLinkRequest {
        public_key: key.public_key_base64(),
        local_tenant_id: tenant.id.to_string(),
        tenant_name: tenant.name.clone(),
        server_origin: server_origin.trim_end_matches('/').to_owned(),
        server_version: mttx_version::version!().to_owned(),
    };
    match client.create_hosted_link(None, &body).await {
        Ok(response) => {
            let link_id = response.value.link_id;
            let reencrypted = services::encrypt_link_key(state, &tenant.id, &link_id, key)?;
            let mut updated = link.clone();
            updated.link_id = link_id.clone();
            updated.status = TenantServiceLinkStatus::Active;
            updated.encrypted_private_key = Some(reencrypted);
            services::set_billing_status(&mut updated, response.billing_status.as_deref());
            updated.last_success_at = Some(now);
            updated.last_error_code = None;
            updated.last_error_message = None;
            updated.last_error_at = None;
            state
                .depot
                .tenant_service_link_save(&updated)
                .await
                .map_err(|error| error.to_string())?;
            let mut state = runtime(cloud);
            state.hosted_links.insert(link_id);
            state.provisioning.remove(&tenant.id);
            Ok(())
        }
        Err(error) => {
            let (code, message, _) = services::error_details(&error);
            let mut updated = link.clone();
            services::record_link_error(&mut updated, &code, &message, now);
            state
                .depot
                .tenant_service_link_save(&updated)
                .await
                .map_err(|error| error.to_string())?;
            let mut state = runtime(cloud);
            let entry = state.provisioning.entry(tenant.id.clone()).or_default();
            entry.attempts = entry.attempts.saturating_add(1);
            let delay = services::retry_delay_seconds(entry.attempts);
            entry.next_attempt_at = Some(now.unix_timestamp().saturating_add(delay));
            Err(format!("{code}: {message}"))
        }
    }
}

/// Retry hosted link provisioning rows left pending by a failed Worker call.
pub async fn retry_provisioning(state: &ApiState) -> Result<(), String> {
    let Some(cloud) = state.cloud.clone() else {
        return Ok(());
    };
    let links = state
        .depot
        .tenant_service_link_list()
        .await
        .map_err(|error| error.to_string())?;
    let now_sec = state.now().unix_timestamp();
    for link in links {
        if link.status != TenantServiceLinkStatus::Pending
            || !link.link_id.starts_with(PENDING_PREFIX)
            || link.encrypted_private_key.is_none()
        {
            continue;
        }
        let due = {
            let state = runtime(&cloud);
            state
                .provisioning
                .get(&link.tenant_id)
                .and_then(|entry| entry.next_attempt_at)
                .is_none_or(|next| now_sec >= next)
        };
        if !due {
            continue;
        }
        let result = async {
            let key = services::decrypt_link_key(state, &link)?;
            let tenant = state
                .depot
                .tenant_get(&link.tenant_id)
                .await
                .map_err(|error| error.to_string())?
                .ok_or_else(|| "tenant no longer exists".to_owned())?;
            let origin = state
                .public_url
                .clone()
                .ok_or_else(|| "MATTRAX_PUBLIC_URL is not configured".to_owned())?;
            create_hosted_link(state, &cloud, &tenant, &link, &key, &origin).await
        }
        .await;
        if let Err(error) = result {
            eprintln!(
                "cloud: hosted link provisioning retry failed for {}: {error}",
                link.tenant_id
            );
        }
    }
    Ok(())
}

/// Called from the services tick every few seconds; runs provisioning retries
/// and starts the hourly refresh/metering cycle when due.
pub async fn tick(state: &ApiState) {
    let Some(cloud) = state.cloud.clone() else {
        return;
    };
    if let Err(error) = retry_provisioning(state).await {
        eprintln!("cloud provisioning: {error}");
    }
    let now_sec = state.now().unix_timestamp();
    let due = {
        let state = runtime(&cloud);
        state
            .last_cycle_at
            .is_none_or(|last| now_sec >= last.saturating_add(CYCLE_SECONDS))
    };
    if !due {
        return;
    }
    {
        let mut state = runtime(&cloud);
        state.last_cycle_at = Some(now_sec);
    }
    if let Err(error) = run_cycle(state).await {
        eprintln!("cloud cycle: {error}");
    }
}

/// Refresh hosted links from `GET /tenants/me`, report usage and send limit notices.
pub async fn run_cycle(state: &ApiState) -> Result<(), String> {
    let Some(cloud) = state.cloud.clone() else {
        return Ok(());
    };
    let now = state.now();
    let links = state
        .depot
        .tenant_service_link_list()
        .await
        .map_err(|error| error.to_string())?;
    for link in links {
        if link.status != TenantServiceLinkStatus::Active || link.encrypted_private_key.is_none() {
            continue;
        }
        if let Some((updated, tenant)) = services::refresh_active_link(state, link.clone()).await? {
            let mut state = runtime(&cloud);
            match tenant.kind {
                types::TenantResponseKind::Hosted => {
                    state.hosted_links.insert(updated.link_id);
                }
                types::TenantResponseKind::SelfHosted => {
                    state.hosted_links.remove(&updated.link_id);
                }
            }
        }
    }
    let links = state
        .depot
        .tenant_service_link_list()
        .await
        .map_err(|error| error.to_string())?;
    for link in &links {
        if link.status != TenantServiceLinkStatus::Active
            || link.encrypted_private_key.is_none()
            || !is_hosted(&cloud, link)
            || !is_subscription(link.billing_status.as_deref())
        {
            continue;
        }
        if let Err(error) = report_usage(state, &cloud, link, now).await {
            eprintln!("cloud: usage report for {}: {error}", link.tenant_id);
        }
    }
    for link in &links {
        if link.status != TenantServiceLinkStatus::Active
            || link.encrypted_private_key.is_none()
            || !is_hosted(&cloud, link)
            || is_paid(link.billing_status.as_deref())
        {
            continue;
        }
        if let Err(error) = maybe_queue_device_limit_email(state, &cloud, link, now).await {
            eprintln!("cloud: device limit email for {}: {error}", link.tenant_id);
        }
    }
    Ok(())
}

fn decide_usage_report(usage: &UsageState, now_sec: i64) -> Option<(i64, i64)> {
    if usage.next_attempt_at.is_some_and(|next| now_sec < next) {
        return None;
    }
    match (usage.period_start, usage.period_end) {
        (Some(start), Some(end)) => {
            let window_start = end.saturating_sub(PERIOD_END_WINDOW_SECONDS);
            let closeout = now_sec >= window_start
                && usage.last_report_at.is_none_or(|last| last < window_start);
            let hourly = usage
                .last_report_at
                .is_none_or(|last| now_sec >= last.saturating_add(USAGE_REPORT_INTERVAL_SECONDS));
            // After the period end, one more report picks up the new period from the Worker.
            let rolled = now_sec >= end;
            if closeout || hourly || rolled {
                Some((start, end))
            } else {
                None
            }
        }
        _ => Some((
            now_sec.saturating_sub(BOOTSTRAP_LOOKBACK_SECONDS),
            now_sec.saturating_add(1),
        )),
    }
}

async fn report_usage(
    state: &ApiState,
    cloud: &Cloud,
    link: &TenantServiceLink,
    now: Timestamp,
) -> Result<(), String> {
    let now_sec = now.unix_timestamp();
    let snapshot = {
        let state = runtime(cloud);
        state.usage.get(&link.link_id).cloned().unwrap_or_default()
    };
    let Some((period_start, period_end)) = decide_usage_report(&snapshot, now_sec) else {
        return Ok(());
    };
    let start = Timestamp::from_unix_timestamp(period_start)
        .map_err(|error| format!("invalid period start: {error}"))?;
    let end = Timestamp::from_unix_timestamp(period_end)
        .map_err(|error| format!("invalid period end: {error}"))?;
    let active_devices = state
        .depot
        .tenant_active_device_count(&link.tenant_id, start, end)
        .await
        .map_err(|error| error.to_string())?;
    let client = platform_client(state, cloud);
    let body = types::ReportHostedUsageRequest {
        period_start,
        active_devices: i64::from(active_devices),
    };
    match client.report_hosted_usage(&link.link_id, None, &body).await {
        Ok(response) => {
            {
                let mut state = runtime(cloud);
                let usage = state.usage.entry(link.link_id.clone()).or_default();
                usage.period_start = Some(response.value.period_start);
                usage.period_end = Some(response.value.period_end);
                usage.last_report_at = Some(now_sec);
                usage.next_attempt_at = None;
                usage.attempts = 0;
            }
            save_billing_status(state, &link.tenant_id, response.billing_status.as_deref()).await?;
            Ok(())
        }
        Err(error) => {
            let (code, message, billing) = services::error_details(&error);
            if billing.is_some() {
                let _ = save_billing_status(state, &link.tenant_id, billing.as_deref()).await;
            }
            let delay = if matches!(
                error.code(),
                Some(ErrorCode::RateLimited | ErrorCode::RequestInProgress)
            ) {
                services::rate_limit_delay(&error, 60)
            } else {
                services::retry_delay_seconds(snapshot.attempts.saturating_add(1))
            };
            {
                let mut state = runtime(cloud);
                let usage = state.usage.entry(link.link_id.clone()).or_default();
                usage.attempts = usage.attempts.saturating_add(1);
                usage.next_attempt_at = Some(now_sec.saturating_add(delay));
            }
            Err(format!("{code}: {message}"))
        }
    }
}

async fn active_devices_recent(
    state: &ApiState,
    tenant: &TenantId,
    now_sec: i64,
) -> Result<u32, String> {
    let start =
        Timestamp::from_unix_timestamp(now_sec.saturating_sub(ACTIVE_DEVICE_WINDOW_SECONDS))
            .map_err(|error| format!("invalid device count start: {error}"))?;
    let end = Timestamp::from_unix_timestamp(now_sec.saturating_add(1))
        .map_err(|error| format!("invalid device count end: {error}"))?;
    state
        .depot
        .tenant_active_device_count(tenant, start, end)
        .await
        .map_err(|error| error.to_string())
}

/// The warning shown when a hosted free-tier tenant is over the device limit.
pub async fn device_limit_warning(
    state: &ApiState,
    tenant: &TenantId,
    link: &TenantServiceLink,
) -> Result<Option<TenantWarning>, String> {
    let Some(cloud) = state.cloud.as_ref() else {
        return Ok(None);
    };
    if link.status != TenantServiceLinkStatus::Active
        || is_paid(link.billing_status.as_deref())
        || !is_hosted(cloud, link)
    {
        return Ok(None);
    }
    let count = active_devices_recent(state, tenant, state.now().unix_timestamp()).await?;
    if count <= FREE_DEVICE_LIMIT {
        return Ok(None);
    }
    Ok(Some(TenantWarning {
        code: TenantWarning::CLOUD_DEVICE_LIMIT.to_owned(),
        message: format!(
            "This tenant has {count} active devices. The first {FREE_DEVICE_LIMIT} devices are free and each device after that costs $3 per month. Add billing to cover them."
        ),
        not_after: None,
        days_remaining: None,
    }))
}

async fn maybe_queue_device_limit_email(
    state: &ApiState,
    cloud: &Cloud,
    link: &TenantServiceLink,
    now: Timestamp,
) -> Result<(), String> {
    let count = active_devices_recent(state, &link.tenant_id, now.unix_timestamp()).await?;
    if count <= FREE_DEVICE_LIMIT {
        return Ok(());
    }
    if runtime(cloud).limit_notified.contains(&link.link_id) {
        return Ok(());
    }
    let accounts = state
        .depot
        .tenant_accounts_list(&link.tenant_id)
        .await
        .map_err(|error| error.to_string())?;
    if accounts.is_empty() {
        return Ok(());
    }
    for account in &accounts {
        services::enqueue_email(
            state,
            &link.tenant_id,
            account,
            "cloud_device_limit",
            json!({ "active_devices": count }),
            now,
        )
        .await?;
    }
    runtime(cloud).limit_notified.insert(link.link_id.clone());
    Ok(())
}

pub(crate) async fn checkout_url(
    state: &ApiState,
    tenant: &TenantId,
) -> Result<String, HandlerError> {
    cloud_redirect(state, tenant, CloudRedirect::Checkout).await
}

pub(crate) async fn portal_url(
    state: &ApiState,
    tenant: &TenantId,
) -> Result<String, HandlerError> {
    cloud_redirect(state, tenant, CloudRedirect::Portal).await
}

enum CloudRedirect {
    Checkout,
    Portal,
}

async fn cloud_redirect(
    state: &ApiState,
    tenant: &TenantId,
    action: CloudRedirect,
) -> Result<String, HandlerError> {
    let Some(cloud) = state.cloud.clone() else {
        return Err(HandlerError::new(
            StatusCode::NOT_IMPLEMENTED,
            "cloud-not-enabled",
            "Mattrax Cloud is not enabled on this server",
        ));
    };
    let link = state
        .depot
        .tenant_service_link_get(tenant)
        .await
        .map_err(HandlerError::from_depot)?;
    let Some(link) = link.filter(|link| {
        link.status == TenantServiceLinkStatus::Active && link.encrypted_private_key.is_some()
    }) else {
        return Err(HandlerError::new(
            StatusCode::CONFLICT,
            "services-not-linked",
            "the tenant has no active Mattrax Services link",
        ));
    };
    let client = platform_client(state, &cloud);
    let result = match action {
        CloudRedirect::Checkout => client
            .create_hosted_checkout(&link.link_id, None)
            .await
            .map(|response| (response.billing_status, response.value.checkout_url)),
        CloudRedirect::Portal => client
            .create_hosted_portal(&link.link_id, None)
            .await
            .map(|response| (response.billing_status, response.value.url)),
    };
    match result {
        Ok((billing, url)) => {
            let _ = save_billing_status(state, tenant, billing.as_deref()).await;
            Ok(url)
        }
        Err(error) => {
            let billing = error.billing_status().map(str::to_owned);
            let _ = save_billing_status(state, tenant, billing.as_deref()).await;
            Err(HandlerError::from_signed(error))
        }
    }
}
