//! Authenticated Android device routes and lifecycle transitions.

use super::*;

/// The authenticated identity of a device request.
pub(super) struct DeviceAuth {
    device: DeviceRecord,
    certificate: IssuedCertificateRecord,
}

#[derive(Clone, Copy)]
pub(super) struct AuthOptions {
    allow_pending: bool,
    allow_expired_grace: bool,
    allow_unenrolling: bool,
}

impl AuthOptions {
    fn active() -> Self {
        Self {
            allow_pending: false,
            allow_expired_grace: false,
            allow_unenrolling: true,
        }
    }

    fn renew() -> Self {
        Self {
            allow_pending: false,
            allow_expired_grace: true,
            allow_unenrolling: false,
        }
    }

    fn confirm() -> Self {
        Self {
            allow_pending: true,
            allow_expired_grace: false,
            allow_unenrolling: false,
        }
    }
}

pub(super) async fn authenticate_device(
    state: &ApiState,
    peer_certs: Option<&[Vec<u8>]>,
    options: AuthOptions,
) -> Result<DeviceAuth, Response<RespBody>> {
    let Some(leaf) = peer_certs.and_then(|certs| certs.first()) else {
        return Err(unauthorized(
            "client-certificate-required",
            "a client certificate is required",
        ));
    };
    let identity = certificate_identity(leaf)
        .map_err(|error| unauthorized("invalid-certificate", error.to_string()))?;
    let record = match state
        .depot
        .certificate_lookup(&identity.issuer_cn, &identity.serial)
        .await
        .map_err(internal_error)?
    {
        mttx_depot::CertificateLookup::Found(record) => record,
        mttx_depot::CertificateLookup::NotFound => {
            return Err(forbidden(
                "certificate-not-issued",
                "the client certificate is not in the issuance record",
            ));
        }
    };
    let issued_leaf = crate::pki::certificate_chain_leaf_der(&record.certificate_chain_pem)
        .map_err(|error| unauthorized("invalid-certificate", error.to_string()))?;
    if !crypto::constant_time_eq(leaf, &issued_leaf) {
        return Err(forbidden(
            "certificate-not-issued",
            "the client certificate does not match its issuance record",
        ));
    }
    if let Some(revoked) = record.revoked_at {
        let _ = revoked;
        return Err(forbidden(
            "certificate-revoked",
            "the client certificate is revoked",
        ));
    }
    let Some(device_id) = record.device_id.clone() else {
        return Err(forbidden(
            "certificate-not-device",
            "the certificate is not a device certificate",
        ));
    };
    let Some(device) = state
        .depot
        .device_get(&record.tenant_id, &device_id)
        .await
        .map_err(internal_error)?
    else {
        return Err(forbidden("device-not-found", "the device does not exist"));
    };
    if device.state == DeviceState::Revoked || device.state == DeviceState::Unenrolled {
        return Err(forbidden(
            "device-not-active",
            "the device is no longer enrolled",
        ));
    }
    if !options.allow_unenrolling && device.state != DeviceState::Enrolled {
        return Err(forbidden(
            "device-not-active",
            "the device is not actively enrolled",
        ));
    }

    let now = state.now();
    let expired = now > record.expires_at;
    let pending_match = record.kind == mttx_depot::CertificateKind::PendingDevice
        && device.pending_certificate_id.as_ref() == Some(&record.id);
    let active_match = record.kind == mttx_depot::CertificateKind::Device
        && record.retired_at.is_none()
        && device.current_certificate_id.as_ref() == Some(&record.id);

    if pending_match && options.allow_pending {
        // Pending certificates are only accepted for the confirm exchange;
        // they must also be unexpired.
        if expired {
            return Err(forbidden(
                "certificate-expired",
                "the pending certificate has expired",
            ));
        }
    } else if active_match {
        if expired {
            if options.allow_expired_grace && now <= record.expires_at.add_days(EXPIRED_GRACE_DAYS)
            {
                // Allowed on the renewal listener only.
            } else {
                return Err(forbidden(
                    "certificate-expired",
                    "the device certificate has expired",
                ));
            }
        }
    } else if options.allow_pending
        && record.kind == mttx_depot::CertificateKind::Device
        && device.current_certificate_id.as_ref() == Some(&record.id)
        && record.retired_at.is_none()
    {
        // Idempotent confirm using the now-active certificate.
        if expired {
            return Err(forbidden(
                "certificate-expired",
                "the device certificate has expired",
            ));
        }
    } else {
        return Err(forbidden(
            "certificate-superseded",
            "this certificate is not the device's active or pending certificate",
        ));
    }

    Ok(DeviceAuth {
        device,
        certificate: record,
    })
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
    let root = state.pki.ensure_root().await.map_err(internal_error)?;
    Ok(android_dm_protocol::DiscoveryDocument {
        tenant_id: tenant.id.clone(),
        tenant_name: tenant.name,
        domain,
        server_url: state.mdm.server_url.clone(),
        renewal_url: state.mdm.renewal_url.clone(),
        root_ca_pem: root.cert_pem,
        root_ca_spki_sha256: root.spki_pin,
        supported_modes: vec![ManagementMode::DeviceOwner, ManagementMode::WorkProfile],
        enrollment_session_url: format!("{}/mdm/v1/enroll/sessions", state.mdm.server_url),
    })
}

pub(super) async fn sync_device(
    state: &ApiState,
    peer_certs: Option<&[Vec<u8>]>,
    body: &[u8],
) -> ApiResult {
    let auth = authenticate_device(state, peer_certs, AuthOptions::active()).await?;
    let request: SyncRequest = decode_json(body)?;
    let tenant = auth.device.tenant_id.clone();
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

    let manifest_change = match diff_manifest(old_manifest.as_ref(), &desired, &available) {
        ManifestSync::Unchanged { token } => ManifestChange::Unchanged { token },
        ManifestSync::Changed {
            manifest,
            declarations,
        } => ManifestChange::Changed {
            manifest,
            declarations,
        },
    };

    let status_token = request
        .statuses
        .as_ref()
        .map(|statuses| StatusReport::new(statuses.clone()).token);
    let now = state.now();
    let update = DeviceSyncUpdate {
        tenant_id: tenant.clone(),
        device_id: auth.device.id.clone(),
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
        device_settings: android_dm_protocol::DeviceSettings {
            user_unenroll_allowed: outcome.device.user_unenroll_allowed,
        },
        commands: outcome.commands,
        full_resync,
    }))
}

pub(super) async fn renew_certificate(
    state: &ApiState,
    peer_certs: Option<&[Vec<u8>]>,
    body: &[u8],
) -> ApiResult {
    let auth = authenticate_device(state, peer_certs, AuthOptions::renew()).await?;
    if let Err(retry) = state.limits.check(
        &format!("cert-renew:{}", auth.device.id),
        5,
        crate::state::RATE_WINDOW,
    ) {
        let mut response = problem(
            StatusCode::TOO_MANY_REQUESTS,
            "too-many-requests",
            "renewal is rate limited; retry later",
        );
        if let Ok(value) = retry.to_string().parse() {
            response
                .headers_mut()
                .insert(http::header::RETRY_AFTER, value);
        }
        return Err(response);
    }
    let request: RenewCertificateRequest = decode_json(body)?;
    let csr_der =
        pem_b64::decode(&request.csr_der_b64).map_err(|error| bad_request("invalid-csr", error))?;
    let Some(csr_pin) = verify_csr(&csr_der)? else {
        return Err(bad_request("invalid-csr", "the CSR could not be parsed"));
    };
    if !crypto::constant_time_eq(csr_pin.as_bytes(), request.csr_public_key_sha256.as_bytes()) {
        return Err(bad_request(
            "csr-key-mismatch",
            "the CSR public key does not match the declared hash",
        ));
    }
    let now = state.now();
    let certificate = state
        .pki
        .issue_device_certificate(&auth.device.tenant_id, &auth.device.id, &csr_der, true)
        .await
        .map_err(internal_error)?;
    let certificate_id = certificate.id.clone();
    let outcome = state
        .depot
        .certificate_set_pending(&auth.device.tenant_id, &auth.device.id, certificate, now)
        .await
        .map_err(internal_error)?;
    match outcome {
        mttx_depot::CertificatePending::Set(certificate) => Ok(ok(&RenewCertificateResponse {
            certificate_id,
            certificate_chain_pem: certificate.certificate_chain_pem,
            issued_at: certificate.issued_at,
            expires_at: certificate.expires_at,
        })),
        mttx_depot::CertificatePending::NotFound => Err(problem(
            StatusCode::NOT_FOUND,
            "device-not-found",
            "device not found",
        )),
        mttx_depot::CertificatePending::InvalidState => Err(problem(
            StatusCode::CONFLICT,
            "invalid-device-state",
            "the device cannot renew a certificate in its current state",
        )),
    }
}

pub(super) async fn confirm_certificate(
    state: &ApiState,
    peer_certs: Option<&[Vec<u8>]>,
    body: &[u8],
) -> ApiResult {
    let auth = authenticate_device(state, peer_certs, AuthOptions::confirm()).await?;
    let request: ConfirmCertificateRequest = decode_json(body)?;
    if request.certificate_id != auth.certificate.id {
        return Err(bad_request(
            "certificate-mismatch",
            "the confirmed certificate does not match the presented certificate",
        ));
    }
    let now = state.now();
    let outcome = state
        .depot
        .certificate_activate(
            &auth.device.tenant_id,
            &auth.device.id,
            &request.certificate_id,
            now,
        )
        .await
        .map_err(internal_error)?;
    match outcome {
        mttx_depot::CertificateActivate::Activated(certificate)
        | mttx_depot::CertificateActivate::AlreadyActive(certificate) => {
            Ok(ok(&ConfirmCertificateResponse {
                certificate_id: certificate.id,
                activated_at: certificate.activated_at.unwrap_or(now),
            }))
        }
        mttx_depot::CertificateActivate::NotFound => Err(problem(
            StatusCode::NOT_FOUND,
            "certificate-not-found",
            "certificate not found",
        )),
        mttx_depot::CertificateActivate::InvalidState => Err(problem(
            StatusCode::CONFLICT,
            "invalid-certificate-state",
            "the certificate cannot be activated",
        )),
    }
}

pub(super) async fn user_unenroll_request(
    state: &ApiState,
    peer_certs: Option<&[Vec<u8>]>,
    body: &[u8],
) -> ApiResult {
    let auth = authenticate_device(state, peer_certs, AuthOptions::active()).await?;
    if !auth.device.user_unenroll_allowed {
        return Err(forbidden(
            "user-unenroll-disabled",
            "an administrator has disabled user-initiated unenroll for this device",
        ));
    }
    let request: UserUnenrollRequest = if body.is_empty() {
        UserUnenrollRequest { reason: None }
    } else {
        decode_json(body)?
    };
    let now = state.now();
    let Some(device) = state
        .depot
        .device_user_unenroll(
            &auth.device.tenant_id,
            &auth.device.id,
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
    Ok(ok(&UnenrollResponse {
        state: device.state.as_str().to_owned(),
    }))
}

pub(super) async fn unenroll_report(
    state: &ApiState,
    peer_certs: Option<&[Vec<u8>]>,
    body: &[u8],
) -> ApiResult {
    let auth = authenticate_device(state, peer_certs, AuthOptions::active()).await?;
    let request: UnenrollReportRequest = if body.is_empty() {
        UnenrollReportRequest { reason: None }
    } else {
        decode_json(body)?
    };
    let now = state.now();
    let Some(device) = state
        .depot
        .device_report_unenrolled(
            &auth.device.tenant_id,
            &auth.device.id,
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
    Ok(ok(&UnenrollResponse {
        state: device.state.as_str().to_owned(),
    }))
}

pub(super) async fn events(
    state: &ApiState,
    peer_certs: Option<&[Vec<u8>]>,
    _headers: &http::HeaderMap,
) -> ApiResult {
    let auth = authenticate_device(state, peer_certs, AuthOptions::active()).await?;
    let state = Arc::new(SharedState {
        depot: Arc::clone(&state.depot),
    });
    let device = auth.device.id.clone();
    let initial = state.depot.wake_latest_id().await.map_err(internal_error)?;
    let stream_state = (state, device, initial, tokio::time::Instant::now());
    let stream = futures_util::stream::unfold(
        stream_state,
        |(state, device, last_id, heartbeat)| async move {
            loop {
                let rows = match state.depot.wake_list_after(&device, last_id, 50).await {
                    Ok(rows) => rows,
                    Err(error) => {
                        return Some((
                            Err(std::io::Error::other(error.to_string())),
                            (state, device, last_id, heartbeat),
                        ));
                    }
                };
                if !rows.is_empty() {
                    let mut frames = Vec::new();
                    let mut next_id = last_id;
                    for row in rows {
                        next_id = row.id;
                        let event = WakeEvent {
                            id: row.id.to_string(),
                            reason: row.reason,
                            occurred_at: row.created_at,
                        };
                        frames.push(event.to_sse_frame());
                    }
                    return Some((
                        Ok::<_, std::io::Error>(Frame::data(Bytes::from(frames.concat()))),
                        (state, device, next_id, tokio::time::Instant::now()),
                    ));
                }
                if heartbeat.elapsed() >= Duration::from_secs(15) {
                    return Some((
                        Ok(Frame::data(Bytes::from_static(SSE_HEARTBEAT.as_bytes()))),
                        (state, device, last_id, tokio::time::Instant::now()),
                    ));
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        },
    );
    let body = StreamBody::new(stream).boxed_unsync();
    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(http::header::CONTENT_TYPE, "text/event-stream")
        .header(http::header::CACHE_CONTROL, "no-cache")
        .header(http::header::CONNECTION, "keep-alive")
        .body(body)
        .unwrap_or_else(|_| Response::new(full_body(Vec::new()))))
}
