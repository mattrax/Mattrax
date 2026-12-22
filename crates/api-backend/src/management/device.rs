//! Authenticated Android device routes and lifecycle transitions.

use super::*;
use mttx_domain::EntropyRng;

/// An authenticated, decrypted device request.
pub(super) struct AuthenticatedRequest {
    device: DeviceRecord,
    payload: Vec<u8>,
    opened: envelope::OpenedRequest,
}

pub(super) async fn authenticate_envelope(
    state: &ApiState,
    method: &str,
    path: &str,
    request: &EncryptedRequest,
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
        .management_key
        .secret(&request.server_key_id)
        .await
        .map_err(|error| unauthorized("unknown-server-key", error))?;
    let Some(device) = state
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
    let Some(public_key) = device.device_public_key_spki.clone() else {
        return Err(forbidden(
            "device-key-missing",
            "the device has no registered public key",
        ));
    };
    let opened = envelope::open_device_request(&secret, &public_key, method, path, request)
        .map_err(|error| unauthorized("invalid-envelope", error.to_string()))?;
    let fresh = state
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
    Ok(AuthenticatedRequest {
        device,
        payload: opened.payload.clone(),
        opened,
    })
}

fn parse_envelope_body(body: &[u8]) -> Result<EncryptedRequest, Response<RespBody>> {
    decode_json(body)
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
        &mut EntropyRng::new(&*state.entropy),
        &opened.response_key,
        &opened.context_hash,
        &bytes,
    ) {
        Ok(sealed) => json_response(status, &sealed),
        Err(error) => internal_error(error),
    }
}

pub(super) async fn load_manifest(
    state: &ApiState,
    tenant: &mttx_domain::TenantId,
    token: &mttx_domain::Sha256,
) -> Result<Option<Manifest>, String> {
    if let Some(manifest) = state
        .depot
        .manifest_get(tenant, token)
        .await
        .map_err(|error| error.to_string())?
    {
        return Ok(Some(manifest));
    }
    let key = format!("tenants/{tenant}/android/manifests/{}.json", token.as_hex());
    match state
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
    let loaded = state
        .depot
        .declarations_get(tenant, std::slice::from_ref(reference))
        .await
        .map_err(|error| error.to_string())?;
    if let Some(declaration) = loaded.into_iter().next() {
        return Ok(Some(declaration));
    }
    let key = format!(
        "tenants/{tenant}/android/declarations/{}.json",
        reference.token.as_hex()
    );
    match state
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

pub(super) async fn desired_manifest(
    state: &ApiState,
    tenant: &mttx_domain::TenantId,
) -> Result<Manifest, String> {
    let Some(tenant_record) = state
        .depot
        .tenant_get(tenant)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Err("tenant not found".to_owned());
    };
    let Some(version) = tenant_record.active_deployment else {
        return Ok(Manifest::new(Vec::new()));
    };
    let Some(token) = state
        .depot
        .deployment_manifest_get(tenant, version)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Ok(Manifest::new(Vec::new()));
    };
    load_manifest(state, tenant, &token)
        .await?
        .ok_or_else(|| "active deployment manifest is missing".to_owned())
}

pub(super) async fn local_discovery_document(
    state: &ApiState,
    domain: &str,
) -> Result<android_dm_protocol::DiscoveryDocument, Response<RespBody>> {
    let Some(domain) = crate::android_deploy::valid_discovery_domain(domain) else {
        return Err(bad_request(
            "invalid-domain",
            "domain must be a valid host name",
        ));
    };
    let Some(tenant) = state
        .depot
        .tenant_find_by_domain(&domain)
        .await
        .map_err(internal_error)?
    else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "tenant-not-found",
            "no tenant is configured for this domain",
        ));
    };
    let key = state.management_key.info().await.map_err(internal_error)?;
    Ok(android_dm_protocol::DiscoveryDocument {
        tenant_id: tenant.id.clone(),
        tenant_name: tenant.name,
        domain,
        server_url: state.base_url().to_owned(),
        server_key_id: key.key_id,
        server_public_key_spki_b64: key.public_key_spki_b64,
        supported_modes: vec![ManagementMode::DeviceOwner, ManagementMode::WorkProfile],
        enrollment_session_url: format!("{}/mdm/v1/enroll/sessions", state.base_url()),
    })
}

pub(super) async fn sync_device(
    state: &ApiState,
    method: &str,
    path: &str,
    body: &[u8],
) -> Response<RespBody> {
    let request = match parse_envelope_body(body) {
        Ok(request) => request,
        Err(response) => return response,
    };
    let authenticated = match authenticate_envelope(state, method, path, &request).await {
        Ok(authenticated) => authenticated,
        Err(response) => return response,
    };
    let result = sync_inner(state, &authenticated.device, &authenticated.payload).await;
    seal_http_response(state, &authenticated.opened, result).await
}

async fn sync_inner(state: &ApiState, device: &DeviceRecord, body: &[u8]) -> ApiResult {
    let request: SyncRequest = decode_json(body)?;
    let tenant = device.tenant_id.clone();
    let desired = desired_manifest(state, &tenant)
        .await
        .map_err(internal_error)?;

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
        tenant_id: tenant.clone(),
        device_id: device.id.clone(),
        manifest_token: request.manifest_token.clone(),
        status_token: status_token.clone(),
        statuses: request.statuses.clone(),
        facts: request.facts.clone(),
        command_acks: request.command_acks.clone(),
        last_error: None,
        now,
    };
    let Some(outcome) = state
        .depot
        .device_sync(update)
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

pub(super) async fn user_unenroll_request(
    state: &ApiState,
    method: &str,
    path: &str,
    body: &[u8],
) -> Response<RespBody> {
    let request = match parse_envelope_body(body) {
        Ok(request) => request,
        Err(response) => return response,
    };
    let authenticated = match authenticate_envelope(state, method, path, &request).await {
        Ok(authenticated) => authenticated,
        Err(response) => return response,
    };
    let result = (|| async {
        let request: UserUnenrollRequest = if authenticated.payload.is_empty() {
            UserUnenrollRequest { reason: None }
        } else {
            decode_json(&authenticated.payload)?
        };
        let now = state.now();
        let Some(device) = state
            .depot
            .device_user_unenroll(
                &authenticated.device.tenant_id,
                &authenticated.device.id,
                request.reason.as_deref(),
                now,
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
        Ok::<_, Response<RespBody>>(ok(&UnenrollResponse {
            state: device.state.as_str().to_owned(),
        }))
    })()
    .await;
    seal_http_response(state, &authenticated.opened, result).await
}

pub(super) async fn unenroll_report(
    state: &ApiState,
    method: &str,
    path: &str,
    body: &[u8],
) -> Response<RespBody> {
    let request = match parse_envelope_body(body) {
        Ok(request) => request,
        Err(response) => return response,
    };
    let authenticated = match authenticate_envelope(state, method, path, &request).await {
        Ok(authenticated) => authenticated,
        Err(response) => return response,
    };
    let result = (|| async {
        let request: UnenrollReportRequest = if authenticated.payload.is_empty() {
            UnenrollReportRequest { reason: None }
        } else {
            decode_json(&authenticated.payload)?
        };
        let now = state.now();
        let Some(device) = state
            .depot
            .device_report_unenrolled(
                &authenticated.device.tenant_id,
                &authenticated.device.id,
                request.reason.as_deref(),
                now,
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
        Ok::<_, Response<RespBody>>(ok(&UnenrollResponse {
            state: device.state.as_str().to_owned(),
        }))
    })()
    .await;
    seal_http_response(state, &authenticated.opened, result).await
}

pub(super) async fn events(
    state: &ApiState,
    method: &str,
    path: &str,
    headers: &http::HeaderMap,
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
    let authenticated = match authenticate_envelope(state, method, path, &request).await {
        Ok(authenticated) => authenticated,
        Err(response) => return response,
    };
    let depot = Arc::clone(&state.depot);
    let device = authenticated.device.id.clone();
    let response_key = authenticated.opened.response_key;
    let context_hash = authenticated.opened.context_hash;
    let initial = match depot.wake_latest_id().await {
        Ok(id) => id,
        Err(error) => return internal_error(error),
    };
    let entropy = Arc::clone(&state.entropy);
    let stream_state = (depot, device, initial, tokio::time::Instant::now());
    let stream =
        futures_util::stream::unfold(stream_state, move |(depot, device, last_id, heartbeat)| {
            let response_key = response_key;
            let context_hash = context_hash;
            let entropy = Arc::clone(&entropy);
            async move {
                loop {
                    let rows = match depot.wake_list_after(&device, last_id, 50).await {
                        Ok(rows) => rows,
                        Err(error) => {
                            return Some((
                                Err(std::io::Error::other(error.to_string())),
                                (depot, device, last_id, heartbeat),
                            ));
                        }
                    };
                    if !rows.is_empty() {
                        let mut frames = String::new();
                        let mut next_id = last_id;
                        let mut failed = None;
                        for row in rows {
                            next_id = row.id;
                            let event = WakeEvent {
                                id: row.id.to_string(),
                                reason: row.reason,
                                occurred_at: row.created_at,
                            };
                            let plaintext = match serde_json::to_vec(&event) {
                                Ok(bytes) => bytes,
                                Err(error) => {
                                    failed = Some(error.to_string());
                                    break;
                                }
                            };
                            match envelope::seal_response(
                                &mut EntropyRng::new(&*entropy),
                                &response_key,
                                &context_hash,
                                &plaintext,
                            ) {
                                Ok(sealed) => {
                                    if let Ok(json) = serde_json::to_string(&sealed) {
                                        frames.push_str(&format!("event: wake\ndata: {json}\n\n"));
                                    }
                                }
                                Err(error) => {
                                    failed = Some(error.to_string());
                                    break;
                                }
                            }
                        }
                        if let Some(error) = failed {
                            return Some((
                                Err(std::io::Error::other(error)),
                                (depot, device, last_id, heartbeat),
                            ));
                        }
                        return Some((
                            Ok::<_, std::io::Error>(Bytes::from(frames)),
                            (depot, device, next_id, tokio::time::Instant::now()),
                        ));
                    }
                    if heartbeat.elapsed() >= Duration::from_secs(15) {
                        return Some((
                            Ok(Bytes::from_static(SSE_HEARTBEAT.as_bytes())),
                            (depot, device, last_id, tokio::time::Instant::now()),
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
