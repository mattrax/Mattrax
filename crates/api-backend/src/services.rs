//! Tenant links to Mattrax Cloud Services: the link flow, signed calls, the
//! hourly heartbeat, synchronous APNs signing and unlinking.
//!
//! The server keeps no state for a link until Cloud Services completes it. An
//! approval is a sealed `state` that carries the seed of the link's key, so the
//! callback can derive the key again.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use mttx_config_schema::ServerProviderKind;
use mttx_depot::{TenantServiceLink, TenantServiceLinkStatus};
use mttx_domain::{Actor, Sha256, TenantId, Timestamp};
use mttx_services_sdk::{ErrorCode, SignedClient, SignedError, SigningKey, Transport, types};
use serde::{Deserialize, Serialize};

use crate::apple_push::active_record;
use crate::handlers_tenants::{TenantCreated, create_genesis};
use crate::lease;
use crate::state::ApiState;

/// The root path Cloud Services redirects the browser back to.
pub const LINK_CALLBACK_PATH: &str = "/services/link/callback";
/// How long an approval stays valid after the server starts the link.
pub const APPROVAL_TTL_SECONDS: i64 = 30 * 60;
/// How often the heartbeat runs. Its lease lasts as long, so another replica waits.
pub const HEARTBEAT_INTERVAL_SECONDS: i64 = 3600;
const HEARTBEAT_LEASE: &str = "services/heartbeat";
/// Devices that checked in this recently count as active for billing.
const ACTIVE_DEVICE_WINDOW_SECONDS: i64 = 30 * 24 * 3600;
const STATE_PURPOSE: &str = "mattrax services link state";

/// Why a link is being made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    /// A new tenant, created when the approval completes.
    Create,
    /// An existing tenant that has no active link.
    Link,
}

/// What the approval's sealed `state` carries. Only this server can open it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LinkState {
    /// The 32-byte ML-DSA-65 seed of the link's key, base64.
    pub seed: String,
    pub purpose: Purpose,
    pub tenant_id: TenantId,
    pub name: String,
    pub requester: Actor,
    pub return_to: String,
    /// Unix seconds.
    pub exp: i64,
}

/// A started approval.
#[derive(Clone, Debug)]
pub struct Approval {
    pub approve_url: String,
    pub expires_at: Timestamp,
}

/// What Cloud Services said about a link's billing.
#[derive(Clone, Debug, Default)]
pub(crate) struct Billing {
    pub status: Option<String>,
    pub url: Option<String>,
}

/// The last error recorded on a link, as stored in the depot.
#[derive(Serialize, Deserialize)]
pub(crate) struct LastError {
    pub code: String,
    pub message: String,
    pub at: Timestamp,
}

/// How a callback ended once Cloud Services completed the link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Finish {
    /// The link is stored and the tenant exists.
    Linked,
    /// The result was refused and the link was revoked. The code says why.
    Refused(String),
}

pub(crate) fn server_version() -> Option<String> {
    Some(mttx_version::version!().to_owned())
}

pub(crate) fn transport(state: &ApiState) -> Transport {
    Transport {
        clock: Arc::clone(&state.clock),
        entropy: Arc::clone(&state.entropy),
        egress: Arc::clone(&state.egress),
    }
}

/// Encryption purpose for a link's private key.
pub(crate) fn link_key_purpose(tenant: &TenantId, link_id: &str) -> String {
    format!("mattrax tenant service link {tenant} {link_id}")
}

/// Whether `value` is a path on this server. Used for every `return_to`.
pub fn same_origin_path(value: &str) -> bool {
    value.starts_with('/')
        && !value.starts_with("//")
        && !value.contains('\\')
        && value.chars().all(|character| !character.is_control())
}

fn seal(state: &ApiState, link: &LinkState) -> Result<String, String> {
    let json = serde_json::to_vec(link).map_err(|error| error.to_string())?;
    state
        .crypto
        .encrypt_bytes(STATE_PURPOSE, &json)
        .map_err(|error| error.to_string())
}

fn open(state: &ApiState, sealed: &str) -> Result<LinkState, String> {
    let json = state
        .crypto
        .decrypt_bytes(STATE_PURPOSE, sealed)
        .map_err(|_| "this link approval is not valid".to_owned())?;
    serde_json::from_slice(&json).map_err(|_| "this link approval is not valid".to_owned())
}

/// Starts a link. Nothing is stored: the approval is sealed into its URL.
pub fn start(
    state: &ApiState,
    purpose: Purpose,
    tenant: &TenantId,
    name: &str,
    requester: &Actor,
    return_to: &str,
) -> Result<Approval, String> {
    let mut seed = [0u8; 32];
    state.entropy.fill_bytes(&mut seed);
    let key = SigningKey::from_seed(&seed).map_err(|error| error.to_string())?;
    let public_key = key.public_key_raw();
    let key_sha256 = Sha256::from_bytes(&public_key).as_hex().to_string();
    let now = state.now();
    let expires_at = now.add_seconds(APPROVAL_TTL_SECONDS);
    let sealed = seal(
        state,
        &LinkState {
            seed: base64::engine::general_purpose::STANDARD.encode(seed),
            purpose,
            tenant_id: tenant.clone(),
            name: name.to_owned(),
            requester: requester.clone(),
            return_to: return_to.to_owned(),
            exp: expires_at.unix_timestamp(),
        },
    )?;
    let requested_by = requester
        .email
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_else(|| requester.subject.clone());
    let mut url = url::Url::parse(&format!("{}/services/link", state.services_url))
        .map_err(|error| error.to_string())?;
    url.query_pairs_mut()
        .append_pair("origin", state.base_url())
        .append_pair("tenant_id", tenant.as_str())
        .append_pair("name", name)
        .append_pair("key_sha256", &key_sha256)
        .append_pair("requested_by", &requested_by)
        .append_pair("state", &sealed);
    Ok(Approval {
        approve_url: url.to_string(),
        expires_at,
    })
}

/// The link client for a stored link, signed by its key as `tl_...`.
pub(crate) fn link_client(
    state: &ApiState,
    link: &TenantServiceLink,
) -> Result<SignedClient, String> {
    let key = decrypt_key(state, link)?;
    Ok(SignedClient::for_link(
        &state.services_url,
        key,
        link.link_id.clone(),
        server_version(),
        transport(state),
    ))
}

fn decrypt_key(state: &ApiState, link: &TenantServiceLink) -> Result<SigningKey, String> {
    let encoded = std::str::from_utf8(&link.encrypted_private_key)
        .map_err(|_| "the link private key is not UTF-8".to_owned())?;
    let der = state
        .crypto
        .decrypt_bytes(&link_key_purpose(&link.tenant_id, &link.link_id), encoded)
        .map_err(|error| format!("could not decrypt the link private key: {error}"))?;
    SigningKey::from_pkcs8_der(&der).map_err(|error| error.to_string())
}

fn encrypt_key(
    state: &ApiState,
    tenant: &TenantId,
    link_id: &str,
    key: &SigningKey,
) -> Result<Vec<u8>, String> {
    let der = key.to_pkcs8_der().map_err(|error| error.to_string())?;
    state
        .crypto
        .encrypt_bytes(&link_key_purpose(tenant, link_id), &der)
        .map(String::into_bytes)
        .map_err(|error| error.to_string())
}

/// Records what a signed call said about a link. This is the only place a
/// signed result updates a link row: heartbeat, APNs signing and unlinking use it.
pub(crate) async fn apply_signed_result(
    state: &ApiState,
    link: &mut TenantServiceLink,
    result: Result<Billing, &SignedError>,
) -> Result<(), String> {
    match result {
        Ok(billing) => {
            if let Some(status) = billing.status {
                link.billing_status = Some(status);
            }
            link.billing_url = billing.url;
            link.last_error = None;
        }
        Err(error) => {
            if error.is_payment_required() {
                link.billing_status = Some("lapsed".to_owned());
                link.billing_url = error.billing_url().map(str::to_owned);
            }
            if error.code() == Some(&ErrorCode::LinkRevoked) {
                link.status = TenantServiceLinkStatus::Revoked;
            }
            let code = match error {
                SignedError::Api { code, .. } => code.as_str().to_owned(),
                SignedError::Transport(_) => "network_error".to_owned(),
                SignedError::Decode(_) => "invalid_response".to_owned(),
                SignedError::Signing(_) => "signing_error".to_owned(),
            };
            let last = LastError {
                code,
                message: error.to_string(),
                at: state.now(),
            };
            link.last_error =
                Some(serde_json::to_string(&last).map_err(|error| error.to_string())?);
        }
    }
    state
        .depot
        .tenant_service_link_save(link)
        .await
        .map_err(|error| error.to_string())
}

/// Returns the code of a Services error, for the browser to show.
fn services_error_code(error: &SignedError) -> String {
    match error {
        SignedError::Api { code, .. } => code.as_str().to_owned(),
        SignedError::Transport(_) | SignedError::Decode(_) | SignedError::Signing(_) => {
            "services_unavailable".to_owned()
        }
    }
}

/// Revokes the link that a refused result created, so it can't bill. Best effort.
async fn refuse(state: &ApiState, key: SigningKey, link_id: &str, code: &str) -> Finish {
    let client = SignedClient::for_link(
        &state.services_url,
        key,
        link_id.to_owned(),
        server_version(),
        transport(state),
    );
    if let Err(error) = client.unlink().await {
        tracing::error!(%error, link_id, "services: could not revoke a refused link");
    }
    Finish::Refused(code.to_owned())
}

/// The outcome of a callback, with the path the browser returns to.
#[derive(Clone, Debug)]
pub struct Completion {
    pub return_to: String,
    pub finish: Finish,
}

/// Completes an approval from the browser's callback. Idempotent: the same code
/// and key return the same link, so a refresh or a retry is safe.
pub async fn finish(state: &ApiState, code: &str, sealed: &str) -> Result<Completion, String> {
    let link_state = open(state, sealed)?;
    let return_to = link_state.return_to.clone();
    let outcome = complete(state, code, link_state).await?;
    Ok(Completion {
        return_to,
        finish: outcome,
    })
}

async fn complete(state: &ApiState, code: &str, link_state: LinkState) -> Result<Finish, String> {
    if link_state.exp <= state.now().unix_timestamp() {
        return Err("this link approval has expired; start again from Mattrax".to_owned());
    }
    let seed = base64::engine::general_purpose::STANDARD
        .decode(&link_state.seed)
        .map_err(|_| "this link approval is not valid".to_owned())?;
    let key = SigningKey::from_seed(&seed).map_err(|error| error.to_string())?;
    let public_key = key.public_key_base64();
    let tenant = link_state.tenant_id.clone();
    let requester = link_state.requester.clone();

    if link_state.purpose == Purpose::Create
        && let Some(creator) = state
            .depot
            .tenant_created_by(&tenant)
            .await
            .map_err(|error| error.to_string())?
        && (creator.provider != requester.provider || creator.subject != requester.subject)
    {
        return Ok(Finish::Refused("tenant_id_taken".to_owned()));
    }

    let attestation = match &state.cloud {
        Some(cloud) => Some(cloud.attest(
            code,
            state.base_url(),
            tenant.as_str(),
            &public_key,
            &*state.entropy,
        )?),
        None => None,
    };
    let body = types::CompleteBody {
        attestation,
        code: code.to_owned(),
        origin: state.base_url().to_owned(),
        public_key: public_key.clone(),
        tenant_id: tenant.to_string(),
    };
    let client = SignedClient::for_new_key(
        &state.services_url,
        key.clone(),
        server_version(),
        transport(state),
    );
    let completed = match client.complete(&body).await {
        Ok(completed) => completed,
        Err(error) => return Ok(Finish::Refused(services_error_code(&error))),
    };
    let link_id = completed.link_id.clone();

    if state.cloud.is_some() && !completed.hosted {
        return Ok(refuse(state, key, &link_id, "not_hosted").await);
    }
    let mattrax_sso = matches!(
        state.server_sign_in.kind,
        ServerProviderKind::MattraxSso { .. }
    );
    let approved_by_requester = completed.approver.user_id == requester.subject;
    if mattrax_sso && !approved_by_requester {
        return Ok(refuse(state, key, &link_id, "approver_mismatch").await);
    }
    // Only Mattrax SSO carries organisation claims, so only it can grant them.
    let organization =
        (mattrax_sso && approved_by_requester).then_some(completed.organization_id.as_str());
    let row = TenantServiceLink {
        tenant_id: tenant.clone(),
        link_id: link_id.clone(),
        status: TenantServiceLinkStatus::Active,
        encrypted_private_key: encrypt_key(state, &tenant, &link_id, &key)?,
        billing_status: None,
        billing_url: None,
        last_heartbeat_at: None,
        last_error: None,
    };

    match link_state.purpose {
        Purpose::Create => {
            if state
                .depot
                .tenant_get_any(&tenant)
                .await
                .map_err(|error| error.to_string())?
                .is_none()
            {
                match create_genesis(
                    state,
                    &tenant,
                    &link_state.name,
                    &requester,
                    organization,
                    Some(&row),
                )
                .await?
                {
                    TenantCreated::Created(_) => {}
                    TenantCreated::Exists { created_by } => {
                        let same = created_by.provider == requester.provider
                            && created_by.subject == requester.subject;
                        if !same {
                            return Ok(refuse(state, key, &link_id, "tenant_id_taken").await);
                        }
                    }
                }
            }
        }
        Purpose::Link => {
            if state
                .depot
                .tenant_get_any(&tenant)
                .await
                .map_err(|error| error.to_string())?
                .is_none()
            {
                return Ok(refuse(state, key, &link_id, "tenant_not_found").await);
            }
        }
    }

    let existing = state
        .depot
        .tenant_service_link_get(&tenant)
        .await
        .map_err(|error| error.to_string())?;
    match existing {
        Some(link) if link.status == TenantServiceLinkStatus::Active && link.link_id == link_id => {
        }
        Some(link) if link.status == TenantServiceLinkStatus::Active => {
            return Ok(refuse(state, key, &link_id, "tenant_already_linked").await);
        }
        _ => {
            state
                .depot
                .tenant_service_link_save(&row)
                .await
                .map_err(|error| error.to_string())?;
        }
    }
    Ok(Finish::Linked)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UnlinkOutcome {
    NotLinked,
    LinkRevoked,
    Unlinked,
}

pub(crate) async fn unlink(state: &ApiState, tenant: &TenantId) -> Result<UnlinkOutcome, String> {
    let Some(mut link) = state
        .depot
        .tenant_service_link_get(tenant)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Ok(UnlinkOutcome::NotLinked);
    };
    let outcome = if link.status == TenantServiceLinkStatus::Active {
        let client = link_client(state, &link)?;
        match client.unlink().await {
            Ok(()) => UnlinkOutcome::Unlinked,
            Err(error)
                if matches!(
                    error.code(),
                    Some(ErrorCode::LinkRevoked | ErrorCode::LinkNotFound)
                ) =>
            {
                UnlinkOutcome::LinkRevoked
            }
            Err(error) => {
                apply_signed_result(state, &mut link, Err(&error)).await?;
                return Err(error.to_string());
            }
        }
    } else {
        UnlinkOutcome::LinkRevoked
    };
    state
        .depot
        .tenant_service_link_delete(tenant)
        .await
        .map_err(|error| error.to_string())?;
    Ok(outcome)
}

/// Signs an APNs CSR synchronously. Nothing is stored here unless it signs.
pub(crate) async fn sign_apns(
    state: &ApiState,
    tenant: &TenantId,
    csr_der: &[u8],
) -> Result<(TenantServiceLink, Vec<u8>), SignError> {
    let mut link = state
        .depot
        .tenant_service_link_get(tenant)
        .await
        .map_err(|error| SignError::Internal(error.to_string()))?
        .filter(|link| link.status == TenantServiceLinkStatus::Active)
        .ok_or(SignError::NotLinked)?;
    let client = link_client(state, &link).map_err(SignError::Internal)?;
    let body = types::SignApnsBody {
        csr: base64::engine::general_purpose::STANDARD.encode(csr_der),
    };
    let result = client.sign_apns_csr(&body).await;
    let outcome = match &result {
        Ok(_) => Ok(Billing::default()),
        Err(error) => Err(error),
    };
    apply_signed_result(state, &mut link, outcome)
        .await
        .map_err(SignError::Internal)?;
    match result {
        Ok(response) => Ok((link, response.plist.into_bytes())),
        Err(error) if error.is_payment_required() => Err(SignError::BillingRequired(
            error.billing_url().map(str::to_owned),
        )),
        Err(error)
            if matches!(
                error.code(),
                Some(ErrorCode::LinkRevoked | ErrorCode::LinkNotFound)
            ) =>
        {
            Err(SignError::Revoked)
        }
        Err(error) => Err(SignError::Unavailable(error.to_string())),
    }
}

/// Why an APNs CSR wasn't signed.
#[derive(Debug)]
pub(crate) enum SignError {
    NotLinked,
    Revoked,
    BillingRequired(Option<String>),
    Unavailable(String),
    Internal(String),
}

/// Runs the heartbeat if this replica wins the hourly lease. A replica with
/// Cloud Services off never takes the lease, so it can't starve the others.
pub async fn run_once(state: &ApiState) {
    if !state.services_enabled() {
        return;
    }
    match lease::try_acquire(
        &*state.depot,
        &*state.clock,
        &*state.entropy,
        "services",
        HEARTBEAT_LEASE,
        HEARTBEAT_INTERVAL_SECONDS,
    )
    .await
    {
        Ok(true) => heartbeat_all(state).await,
        Ok(false) => {}
        Err(error) => tracing::error!(%error, "services: could not take the heartbeat lease"),
    }
}

/// Heartbeats every active link: the server's version, devices and APNs expiry.
pub async fn heartbeat_all(state: &ApiState) {
    let links = match state.depot.tenant_service_link_list_active().await {
        Ok(links) => links,
        Err(error) => {
            tracing::error!(%error, "services: could not list links for the heartbeat");
            return;
        }
    };
    for link in links {
        let tenant = link.tenant_id.clone();
        if let Err(error) = heartbeat_link(state, link).await {
            tracing::error!(%tenant, %error, "services: heartbeat failed");
        }
    }
}

async fn heartbeat_link(state: &ApiState, mut link: TenantServiceLink) -> Result<(), String> {
    let client = link_client(state, &link)?;
    let now = state.now();
    let active_devices = state
        .depot
        .tenant_active_device_count(
            &link.tenant_id,
            now.add_seconds(-ACTIVE_DEVICE_WINDOW_SECONDS),
            now.add_seconds(1),
        )
        .await
        .map_err(|error| error.to_string())?;
    let records = state
        .depot
        .apple_apns_request_list(&link.tenant_id)
        .await
        .map_err(|error| error.to_string())?;
    let apns_expires_at = active_record(&records)
        .and_then(|record| record.not_after)
        .map(|not_after| not_after.unix_timestamp() as f64);
    let body = types::HeartbeatBody {
        active_devices: types::HeartbeatBodyActiveDevices::Number(f64::from(active_devices)),
        apns_expires_at: apns_expires_at.map(types::HeartbeatBodyApnsExpiresAt::Number),
        origin: state.base_url().to_owned(),
        version: mttx_version::version!().to_owned(),
        warnings: Vec::new(),
    };
    let result = client.heartbeat(&body).await.map(|response| Billing {
        status: Some(billing_status_name(response.billing_status).to_owned()),
        url: response.billing_url,
    });
    if result.is_ok() {
        link.last_heartbeat_at = Some(now);
    }
    apply_signed_result(state, &mut link, result.as_ref().map(Billing::clone)).await
}

fn billing_status_name(status: types::HeartbeatResponseBillingStatus) -> &'static str {
    match status {
        types::HeartbeatResponseBillingStatus::Free => "free",
        types::HeartbeatResponseBillingStatus::Active => "active",
        types::HeartbeatResponseBillingStatus::None => "none",
        types::HeartbeatResponseBillingStatus::Lapsed => "lapsed",
    }
}

/// The API's view of a link's status and billing.
pub fn link_info(link: &TenantServiceLink) -> mttx_api::TenantLinkInfo {
    let status = match link.status {
        TenantServiceLinkStatus::Active => mttx_api::TenantLinkStatus::Active,
        TenantServiceLinkStatus::Revoked => mttx_api::TenantLinkStatus::Revoked,
    };
    let last_error = link
        .last_error
        .as_deref()
        .and_then(|json| serde_json::from_str::<LastError>(json).ok())
        .map(|error| mttx_api::TenantLinkError {
            code: error.code,
            message: error.message,
            at: error.at,
        });
    mttx_api::TenantLinkInfo {
        id: link.link_id.clone(),
        status,
        billing_status: link.billing_status.as_deref().and_then(billing_from_str),
        billing_url: link.billing_url.clone(),
        last_heartbeat_at: link.last_heartbeat_at,
        last_error,
    }
}

fn billing_from_str(value: &str) -> Option<mttx_api::TenantBillingStatus> {
    match value {
        "free" => Some(mttx_api::TenantBillingStatus::Free),
        "active" => Some(mttx_api::TenantBillingStatus::Active),
        "none" => Some(mttx_api::TenantBillingStatus::None),
        "lapsed" => Some(mttx_api::TenantBillingStatus::Lapsed),
        _ => None,
    }
}

/// The heartbeat loop: one pass each hour, gated by the lease in `run_once`.
pub async fn run(state: Arc<ApiState>) {
    loop {
        run_once(&state).await;
        tokio::time::sleep(Duration::from_secs(
            HEARTBEAT_INTERVAL_SECONDS.unsigned_abs(),
        ))
        .await;
    }
}
