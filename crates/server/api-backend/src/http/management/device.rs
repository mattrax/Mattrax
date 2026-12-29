//! Authenticated Android device routes and lifecycle transitions.

use mttx_authz::Authority;
use std::future::Future;

use super::*;
use crate::http::sign_in::auth::{DeviceGrant, device_grant, new_event_id};
use mttx_authz::Granted;
use mttx_depot::android::DeviceWake;
use mttx_domain::audit::{AuditData, CheckinMessage, Outcome, RequestOrigin};
use mttx_domain::{DevicePlatform, EntropyRng};

/// An authenticated, decrypted device request.
pub(super) struct AuthenticatedRequest {
    grant: DeviceGrant,
    payload: Vec<u8>,
    opened: envelope::OpenedRequest,
}

pub(super) async fn authenticate_envelope(
    state: &ApiState,
    method: &str,
    path: &str,
    request: &EncryptedRequest,
    origin: Option<RequestOrigin>,
    authority: Authority,
) -> Result<AuthenticatedRequest, Response<RespBody>> {
    if request.v != envelope::ENVELOPE_VERSION {
        return Err(bad_request(
            "unsupported-envelope",
            "unsupported envelope version",
        ));
    }
    let now = state.now();
    let window = 15 * 60;
    if request.issued_at > now.add_seconds(window) || request.issued_at < now.add_seconds(-window) {
        return Err(unauthorized(
            "stale-request",
            "the request timestamp is outside the allowed window",
        ));
    }
    let secret = state
        .secrets
        .management_key
        .secret(&request.server_key_id)
        .await
        .map_err(|error| unauthorized("unknown-server-key", error))?;
    let Some(device) = state
        .store
        .depot
        .device_get(&request.tenant_id, &request.device_id)
        .await
        .map_err(internal_error)?
    else {
        return Err(forbidden("device-not-found", "the device does not exist"));
    };
    if matches!(device.state, DeviceState::Revoked | DeviceState::Unenrolled) {
        return Err(forbidden(
            "device-not-active",
            "the device is no longer enrolled",
        ));
    }
    let Some(public_key) = device
        .android()
        .map(|android| android.public_key_spki.clone())
    else {
        return Err(forbidden("device-not-found", "the device does not exist"));
    };
    let opened = envelope::open_device_request(&secret, &public_key, method, path, request)
        .map_err(|error| unauthorized("invalid-envelope", error.to_string()))?;
    let fresh = state
        .store
        .depot
        .device_advance_request_sequence(&request.tenant_id, &device.id, request.sequence)
        .await
        .map_err(internal_error)?;
    if !fresh {
        return Err(problem(
            StatusCode::CONFLICT,
            "replayed-request",
            "the request sequence is stale",
        ));
    }
    let grant = device_grant(
        &authority,
        device.id.clone(),
        DevicePlatform::Android,
        device.tenant_id.clone(),
        origin,
    );
    Ok(AuthenticatedRequest {
        grant,
        payload: opened.payload.clone(),
        opened,
    })
}

async fn seal_http_response(
    state: &ApiState,
    opened: &envelope::OpenedRequest,
    response: ApiResult,
) -> Response<RespBody> {
    let response = match response {
        Ok(response) | Err(response) => response,
    };
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap_or_default();
    match envelope::seal_response(
        &mut EntropyRng::new(&*state.time.entropy),
        &opened.response_key,
        &opened.context_hash,
        &bytes,
    ) {
        Ok(sealed) => json_response(status, &sealed),
        Err(error) => internal_error(error),
    }
}

/// Authenticates an encrypted device request, runs `handle` on the decrypted payload and seals its response.
async fn enveloped<Fut: Future<Output = ApiResult>>(
    state: &ApiState,
    method: &str,
    path: &str,
    body: &[u8],
    origin: Option<RequestOrigin>,
    handle: impl FnOnce(DeviceGrant, Vec<u8>) -> Fut,
    authority: Authority,
) -> Response<RespBody> {
    let request: EncryptedRequest = match decode_json(body) {
        Ok(request) => request,
        Err(response) => return response,
    };
    let AuthenticatedRequest {
        grant,
        payload,
        opened,
    } = match authenticate_envelope(state, method, path, &request, origin, authority.clone()).await
    {
        Ok(authenticated) => authenticated,
        Err(response) => return response,
    };
    let result = handle(grant, payload).await;
    seal_http_response(state, &opened, result).await
}

pub(super) async fn load_manifest(
    state: &ApiState,
    tenant: &mttx_domain::TenantId,
    token: &mttx_domain::Sha256,
) -> Result<Option<Manifest>, String> {
    let key = format!("tenants/{tenant}/android/manifests/{}.json", token.as_hex());
    match state
        .store
        .storage
        .get(&key)
        .await
        .map_err(|error| error.to_string())?
    {
        Some(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| format!("stored manifest is invalid: {error}")),
        None => Ok(None),
    }
}

pub(super) async fn load_declaration(
    state: &ApiState,
    tenant: &mttx_domain::TenantId,
    reference: &android_dm_declarations::DeclarationRef,
) -> Result<Option<Declaration>, String> {
    let key = format!(
        "tenants/{tenant}/android/declarations/{}.json",
        reference.token.as_hex()
    );
    match state
        .store
        .storage
        .get(&key)
        .await
        .map_err(|error| error.to_string())?
    {
        Some(bytes) => {
            let declaration: Declaration = serde_json::from_slice(&bytes)
                .map_err(|error| format!("stored declaration is invalid: {error}"))?;
            if declaration.id() == &reference.id && declaration.token() == &reference.token {
                Ok(Some(declaration))
            } else {
                Ok(None)
            }
        }
        None => Ok(None),
    }
}

/// The manifest of the tenant's active deployment, or `None` when the tenant
/// is deleted.
pub(super) async fn desired_manifest(
    state: &ApiState,
    tenant: &mttx_domain::TenantId,
) -> Result<Option<Manifest>, String> {
    let Some(tenant_record) = state
        .store
        .depot
        .tenant_get(tenant)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    let Some(deployment) = tenant_record.active_deployment else {
        return Ok(Some(Manifest::new(Vec::new())));
    };
    let Some(token) = crate::deploy::android_deploy::deployment_manifest_token(
        &state.deploy(),
        tenant,
        &deployment,
    )
    .await?
    else {
        return Ok(Some(Manifest::new(Vec::new())));
    };
    load_manifest(state, tenant, &token)
        .await?
        .map(Some)
        .ok_or_else(|| "active deployment manifest is missing".to_owned())
}

pub(super) async fn sync_device(
    state: &ApiState,
    method: &str,
    path: &str,
    body: &[u8],
    origin: Option<RequestOrigin>,
    authority: Authority,
) -> Response<RespBody> {
    enveloped(
        state,
        method,
        path,
        body,
        origin,
        |grant, payload| async move { sync_inner(state, &grant, &payload).await },
        authority.clone(),
    )
    .await
}

/// Records `device.checkin` for an authenticated check-in that changes no state. A check-in that
/// changes state records it in the same transaction, in the depot.
async fn check_in(
    state: &ApiState,
    grant: &DeviceGrant,
    message: CheckinMessage,
) -> Result<(), Response<RespBody>> {
    let event = grant.audit_event(
        new_event_id(state),
        state.now(),
        Outcome::Success,
        AuditData::DeviceCheckin {
            device: grant.principal().device.clone(),
            platform: DevicePlatform::Android,
            message,
        },
    );
    state
        .store
        .depot
        .audit_append(&event)
        .await
        .map_err(internal_error)
}

async fn sync_inner(state: &ApiState, grant: &DeviceGrant, body: &[u8]) -> ApiResult {
    let request: SyncRequest = decode_json(body)?;
    let tenant = grant.tenant().clone();
    let desired = desired_manifest(state, &tenant)
        .await
        .map_err(internal_error)?
        .ok_or_else(|| {
            problem(
                StatusCode::NOT_FOUND,
                "tenant-not-found",
                "the device's tenant was deleted",
            )
        })?;

    let old_manifest = match &request.manifest_token {
        Some(token) => load_manifest(state, &tenant, token)
            .await
            .map_err(internal_error)?,
        None => None,
    };
    let full_resync = request.manifest_token.is_some() && old_manifest.is_none();

    let mut available = std::collections::BTreeMap::new();
    for reference in &desired.declarations {
        let Some(declaration) = load_declaration(state, &tenant, reference)
            .await
            .map_err(internal_error)?
        else {
            return Err(internal_error(format!(
                "declaration {} at token {} is missing",
                reference.id, reference.token
            )));
        };
        available.insert((reference.id.clone(), reference.token.clone()), declaration);
    }

    let manifest_change = diff_manifest(old_manifest.as_ref(), &desired, &available);

    let status_token = request
        .statuses
        .as_ref()
        .map(|statuses| StatusReport::new(statuses.clone()).token);
    let now = state.now();
    let update = DeviceSyncUpdate {
        manifest_token: request.manifest_token.clone(),
        status_token: status_token.clone(),
        statuses: request.statuses.clone(),
        facts: request.facts.clone(),
        command_acks: request.command_acks.clone(),
        last_error: None,
        now,
    };
    let Some(outcome) = state
        .store
        .depot
        .device_sync(grant, update)
        .await
        .map_err(internal_error)?
    else {
        return Err(forbidden("device-not-found", "the device does not exist"));
    };
    let request_status = if request.statuses.is_some() {
        false
    } else {
        match (&request.status_token, &outcome.stored_status_token) {
            (Some(reported), Some(stored)) => reported != stored,
            _ => true,
        }
    };
    let status_ack = outcome
        .stored_status_token
        .clone()
        .unwrap_or_else(|| StatusReport::empty().token);
    Ok(ok(&SyncResponse {
        server_time: now,
        manifest: manifest_change,
        status_ack,
        request_status,
        commands: outcome.commands,
        full_resync,
    }))
}

pub(super) async fn unenroll_notice(
    state: &ApiState,
    method: &str,
    path: &str,
    body: &[u8],
    event: &'static str,
    origin: Option<RequestOrigin>,
    authority: Authority,
) -> Response<RespBody> {
    enveloped(
        state,
        method,
        path,
        body,
        origin,
        |grant, payload| async move {
            let reason = if payload.is_empty() {
                None
            } else {
                decode_json::<UnenrollNotice>(&payload)?.reason
            };
            let Some(unenrolled) = state
                .store
                .depot
                .device_unenrolled(
                    &grant,
                    CheckinMessage::AndroidEvent {
                        event: event.to_owned(),
                    },
                    reason,
                    state.now(),
                )
                .await
                .map_err(internal_error)?
            else {
                return Err(problem(
                    StatusCode::NOT_FOUND,
                    "device-not-found",
                    "device not found",
                ));
            };
            Ok(ok(&UnenrollResponse {
                state: unenrolled.state,
            }))
        },
        authority.clone(),
    )
    .await
}

pub(super) async fn events(
    state: &ApiState,
    method: &str,
    path: &str,
    headers: &http::HeaderMap,
    origin: Option<RequestOrigin>,
    authority: Authority,
) -> Response<RespBody> {
    let Some(header) = headers.get("x-mattrax-envelope") else {
        return unauthorized(
            "envelope-required",
            "the X-Mattrax-Envelope header is required",
        );
    };
    let Ok(encoded) = header.to_str() else {
        return bad_request("invalid-envelope", "invalid envelope header");
    };
    let Ok(bytes) = pem_b64::decode(encoded.trim()) else {
        return bad_request("invalid-envelope", "invalid envelope encoding");
    };
    let Ok(request) = serde_json::from_slice::<EncryptedRequest>(&bytes) else {
        return bad_request("invalid-envelope", "invalid envelope JSON");
    };
    let authenticated =
        match authenticate_envelope(state, method, path, &request, origin, authority.clone()).await
        {
            Ok(authenticated) => authenticated,
            Err(response) => return response,
        };
    let grant = authenticated.grant;
    if let Err(response) = check_in(
        state,
        &grant,
        CheckinMessage::AndroidEvent {
            event: "events".to_owned(),
        },
    )
    .await
    {
        return response;
    }
    let depot = Arc::clone(&state.store.depot);
    let response_key = authenticated.opened.response_key;
    let context_hash = authenticated.opened.context_hash;
    let initial = match depot.device_wake_get(&grant).await {
        Ok(Some(wake)) => wake.seq(),
        Ok(None) => return not_found(),
        Err(error) => return internal_error(error),
    };
    let entropy = Arc::clone(&state.time.entropy);
    let stream_state = (depot, grant, initial, tokio::time::Instant::now());
    let stream =
        futures_util::stream::unfold(stream_state, move |(depot, grant, last_seq, heartbeat)| {
            let response_key = response_key;
            let context_hash = context_hash;
            let entropy = Arc::clone(&entropy);
            async move {
                loop {
                    let wake = match depot.device_wake_get(&grant).await {
                        Ok(Some(wake)) => wake,
                        Ok(None) => return None,
                        Err(error) => {
                            return Some((
                                Err(std::io::Error::other(error.to_string())),
                                (depot, grant, last_seq, heartbeat),
                            ));
                        }
                    };
                    if let DeviceWake::Woken { seq, reason, at } = wake
                        && last_seq.is_none_or(|last| seq > last)
                    {
                        let event = WakeEvent {
                            id: seq.to_string(),
                            reason,
                            occurred_at: at,
                        };
                        let sealed = serde_json::to_vec(&event)
                            .map_err(|error| error.to_string())
                            .and_then(|plaintext| {
                                envelope::seal_response(
                                    &mut EntropyRng::new(&*entropy),
                                    &response_key,
                                    &context_hash,
                                    &plaintext,
                                )
                                .map_err(|error| error.to_string())
                            })
                            .and_then(|sealed| {
                                serde_json::to_string(&sealed).map_err(|error| error.to_string())
                            });
                        return Some(match sealed {
                            Ok(json) => (
                                Ok::<_, std::io::Error>(Bytes::from(format!(
                                    "event: wake\ndata: {json}\n\n"
                                ))),
                                (depot, grant, Some(seq), tokio::time::Instant::now()),
                            ),
                            Err(error) => (
                                Err(std::io::Error::other(error)),
                                (depot, grant, last_seq, heartbeat),
                            ),
                        });
                    }
                    if heartbeat.elapsed() >= Duration::from_secs(15) {
                        return Some((
                            Ok(Bytes::from_static(SSE_HEARTBEAT.as_bytes())),
                            (depot, grant, last_seq, tokio::time::Instant::now()),
                        ));
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
        });
    let body = Body::from_stream(stream);
    Response::builder()
        .status(StatusCode::OK)
        .header(http::header::CONTENT_TYPE, "text/event-stream")
        .header(http::header::CACHE_CONTROL, "no-cache")
        .body(body)
        .unwrap_or_else(|_| internal_error("could not build event stream"))
}
