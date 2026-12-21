//! Admin API handlers for the Apple APNs push certificate.
//!
//! The certificate is server state, not configuration: importing one makes it
//! the active certificate immediately. Replacing it with a different topic
//! breaks every enrolled device, so that needs `force`.

use std::sync::Arc;

use base64::Engine as _;
use mttx_api::{
    ApnsRead, ApnsWrite, Apple, AppleApnsCertificateSummary, AppleApnsPending,
    AppleApnsRequestState, AppleApnsStatus, GET_APPLE_APNS, IMPORT_APPLE_APNS,
    START_APPLE_APNS_REQUEST, StartAppleApnsResponse,
};
use mttx_depot::{AppleApnsImport, AppleApnsRequestRecord, NewAppleApnsRequest};
use mttx_domain::{Sha256, Timestamp};
use ruse::{Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;
use services_sdk::types::{CreateLinkRequest, LinkStatusResponse};

use crate::apple_push::{active_record, key_purpose};
use crate::auth::{TenantScopeLayer, internal, problem, tenant_not_found};
use crate::state::ApiState;

pub fn apple(state: Arc<ApiState>) -> Group<Apple> {
    Group::<Apple>::new()
        .annotate(OpenAPI::Description(
            "Apple MDM push certificate linking and certificate status.",
        ))
        .with(start_apns_request(Arc::clone(&state)))
        .with(import_apns(Arc::clone(&state)))
        .with(get_apns(state))
}

fn new_request_id() -> String {
    format!("aar_{}", ulid::Ulid::generate())
}

fn summary(record: &AppleApnsRequestRecord) -> Option<AppleApnsCertificateSummary> {
    Some(AppleApnsCertificateSummary {
        topic: record.topic.clone()?,
        fingerprint: record.fingerprint.clone()?,
        not_before: record.not_before?,
        not_after: record.not_after?,
        apple_id: record.apple_id.clone(),
        imported_by: record.imported_by.clone()?,
        imported_at: record.completed_at?,
    })
}

fn start_apns_request(state: Arc<ApiState>) -> Handled<Apple> {
    let layer = TenantScopeLayer::<ApnsWrite>::new(&state);
    START_APPLE_APNS_REQUEST.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let caller: &mttx_api::TenantCaller<ApnsWrite> = req.provided.get();
            let apple_id = req.payload.apple_id.trim().to_owned();
            if apple_id.is_empty() {
                return Err(problem(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "invalid-apple-id",
                    "an Apple ID is required",
                ));
            }
            let tenant_record = state
                .depot
                .tenant_get(&tenant)
                .await
                .map_err(internal)?
                .ok_or_else(tenant_not_found)?;
            let key = apple_certs::PrivateKey::generate_rsa_2048()
                .map_err(|error| internal(format!("generate APNs key: {error}")))?;
            let csr =
                apple_certs::generate_csr(&key, Some(&tenant_record.name), Some(tenant.as_str()))
                    .map_err(|error| internal(format!("generate APNs CSR: {error}")))?;
            let id = new_request_id();
            let encrypted_key = state
                .crypto
                .encrypt_bytes(
                    &key_purpose(&tenant, &id),
                    key.to_pkcs8_pem()
                        .map_err(|error| internal(error.to_string()))?
                        .as_bytes(),
                )
                .map_err(internal)?;
            let base = state.base_url(&req.raw().headers);
            let client = services_sdk::client(&state.services_url);
            let created = client
                .create_link(&CreateLinkRequest {
                    csr_der: base64::engine::general_purpose::STANDARD.encode(&csr),
                    tenant_name: tenant_record.name,
                    server_origin: base,
                })
                .await
                .map(services_sdk::ResponseValue::into_inner)
                .map_err(|error| {
                    problem(
                        StatusCode::BAD_GATEWAY,
                        "services-unavailable",
                        format!("could not start APNs signing request: {error}"),
                    )
                })?;
            state
                .depot
                .apple_apns_request_create(NewAppleApnsRequest {
                    id: id.clone(),
                    tenant_id: tenant.clone(),
                    apple_id,
                    encrypted_key,
                    csr_der: Some(csr.clone()),
                    link_id: Some(created.link_id),
                    poll_token: Some(created.poll_token),
                    verification_url: Some(created.verification_url.clone()),
                    created_by: caller.actor(),
                    created_at: state.now(),
                })
                .await
                .map_err(internal)?;
            Ok(Responses::new(StartAppleApnsResponse {
                id,
                verification_url: created.verification_url,
                csr_fingerprint: Sha256::from_bytes(&csr).as_hex().to_owned(),
            }))
        }
    })
}

fn import_apns(state: Arc<ApiState>) -> Handled<Apple> {
    let layer = TenantScopeLayer::<ApnsWrite>::new(&state);
    IMPORT_APPLE_APNS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let caller: &mttx_api::TenantCaller<ApnsWrite> = req.provided.get();
            let now = state.now();
            let records = state
                .depot
                .apple_apns_request_list(&tenant)
                .await
                .map_err(internal)?;

            // Either the caller brings the key, or it is the pending request's key.
            let (pending, key) = match req.payload.private_key.as_deref() {
                Some(key_pem) => {
                    let key = apple_certs::PrivateKey::from_pem(key_pem).map_err(|error| {
                        problem(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "invalid-private-key",
                            format!("invalid APNs private key: {error}"),
                        )
                    })?;
                    (None, key)
                }
                None => {
                    let Some(request) = records
                        .iter()
                        .find(|record| matches!(record.state.as_str(), "pending" | "signed"))
                    else {
                        return Err(problem(
                            StatusCode::CONFLICT,
                            "no-apns-request",
                            "there is no pending APNs signing request; run mttx apple apns setup first",
                        ));
                    };
                    let key_pem = state
                        .crypto
                        .decrypt_bytes(&key_purpose(&tenant, &request.id), &request.encrypted_key)
                        .map_err(|error| internal(format!("decrypt pending APNs key: {error}")))?;
                    let key_pem = String::from_utf8(key_pem)
                        .map_err(|_| internal("pending APNs key is not UTF-8"))?;
                    let key = apple_certs::PrivateKey::from_pem(&key_pem)
                        .map_err(|error| internal(format!("parse pending APNs key: {error}")))?;
                    (Some(request), key)
                }
            };

            let certificate = apple_certs::Certificate::parse_pem_chain(&req.payload.certificate)
                .map_err(|error| error.to_string())
                .and_then(|chain| {
                    chain
                        .into_iter()
                        .next()
                        .ok_or_else(|| "certificate PEM contains no certificate".to_owned())
                })
                .map_err(|error| {
                    problem(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "invalid-certificate",
                        format!("invalid APNs certificate: {error}"),
                    )
                })?;
            let info = apple_certs::validate_apns_certificate(
                certificate.to_der(),
                &key,
                now.unix_timestamp(),
            )
            .map_err(|error| {
                problem(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "invalid-certificate",
                    error.to_string(),
                )
            })?;

            if let Some(active) = active_record(&records)
                && let Some(active_topic) = active.topic.as_deref()
                && active_topic != info.topic
                && !req.payload.force
            {
                return Err(problem(
                    StatusCode::CONFLICT,
                    "apns-topic-change",
                    format!(
                        "the certificate's topic '{}' differs from the active topic '{active_topic}'; every enrolled Apple device would stop receiving pushes and have to re-enroll. Renew the existing certificate with Apple ID {} instead, or import with force",
                        info.topic, active.apple_id
                    ),
                ));
            }

            let id = match pending {
                Some(request) => request.id.clone(),
                None => {
                    let apple_id = req
                        .payload
                        .apple_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|apple_id| !apple_id.is_empty())
                        .ok_or_else(|| {
                            problem(
                                StatusCode::UNPROCESSABLE_ENTITY,
                                "invalid-apple-id",
                                "apple_id is required when importing with a private key",
                            )
                        })?;
                    let id = new_request_id();
                    let key_pem = key
                        .to_pkcs8_pem()
                        .map_err(|error| internal(error.to_string()))?;
                    let encrypted_key = state
                        .crypto
                        .encrypt_bytes(&key_purpose(&tenant, &id), key_pem.as_bytes())
                        .map_err(internal)?;
                    state
                        .depot
                        .apple_apns_request_create(NewAppleApnsRequest {
                            id: id.clone(),
                            tenant_id: tenant.clone(),
                            apple_id: apple_id.to_owned(),
                            encrypted_key,
                            csr_der: None,
                            link_id: None,
                            poll_token: None,
                            verification_url: None,
                            created_by: caller.actor(),
                            created_at: now,
                        })
                        .await
                        .map_err(internal)?;
                    id
                }
            };

            let not_before = Timestamp::from_unix_timestamp(info.not_before)
                .map_err(|error| internal(error.to_string()))?;
            let not_after = Timestamp::from_unix_timestamp(info.not_after)
                .map_err(|error| internal(error.to_string()))?;
            state
                .depot
                .apple_apns_request_complete(
                    &tenant,
                    &id,
                    AppleApnsImport {
                        certificate_pem: certificate.to_pem(),
                        topic: info.topic,
                        fingerprint: info.fingerprint_sha256,
                        not_before,
                        not_after,
                        imported_by: caller.actor(),
                        imported_at: now,
                    },
                )
                .await
                .map_err(internal)?;
            let record = state
                .depot
                .apple_apns_request_get(&tenant, &id)
                .await
                .map_err(internal)?
                .ok_or_else(|| internal("imported APNs certificate disappeared"))?;
            let imported = summary(&record)
                .ok_or_else(|| internal("imported APNs certificate is incomplete"))?;
            Ok(Responses::new(imported))
        }
    })
}

fn get_apns(state: Arc<ApiState>) -> Handled<Apple> {
    let layer = TenantScopeLayer::<ApnsRead>::new(&state);
    GET_APPLE_APNS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let _caller: &mttx_api::TenantCaller<ApnsRead> = req.provided.get();
            let now = state.now();
            let mut records = state
                .depot
                .apple_apns_request_list(&tenant)
                .await
                .map_err(internal)?;

            let pending_index = records.iter().position(|record| {
                record.link_id.is_some()
                    && matches!(
                        AppleApnsRequestState::parse(&record.state),
                        Some(AppleApnsRequestState::Pending | AppleApnsRequestState::Signed)
                    )
            });
            if let Some(index) = pending_index {
                let record = &mut records[index];
                if let (Some(link_id), Some(poll_token)) = (&record.link_id, &record.poll_token)
                    && record.state == AppleApnsRequestState::Pending.as_str()
                    && record.plist.is_none()
                {
                    let client = services_sdk::client(&state.services_url);
                    let status: LinkStatusResponse = client
                        .get_link(link_id, poll_token)
                        .await
                        .map(services_sdk::ResponseValue::into_inner)
                        .map_err(|error| {
                            problem(
                                StatusCode::BAD_GATEWAY,
                                "services-unavailable",
                                format!("could not poll APNs signing request: {error}"),
                            )
                        })?;
                    let next = match AppleApnsRequestState::parse(&status.state.to_string()) {
                        Some(AppleApnsRequestState::Signed) => status
                            .plist
                            .as_deref()
                            .and_then(|plist| {
                                base64::engine::general_purpose::STANDARD.decode(plist).ok()
                            })
                            .map(|bytes| (AppleApnsRequestState::Signed, Some(bytes))),
                        Some(
                            next @ (AppleApnsRequestState::Expired | AppleApnsRequestState::Denied),
                        ) => Some((next, None)),
                        _ => None,
                    };
                    if let Some((next, plist)) = next {
                        state
                            .depot
                            .apple_apns_request_set_state(
                                &tenant,
                                &record.id,
                                next.as_str(),
                                plist.as_deref(),
                                now,
                            )
                            .await
                            .map_err(internal)?;
                        record.state = next.as_str().to_owned();
                        if plist.is_some() {
                            record.plist = plist;
                        }
                        record.updated_at = now;
                    }
                }
            }
            let pending = match pending_index {
                Some(index) => {
                    let record = &records[index];
                    let state = AppleApnsRequestState::parse(&record.state).ok_or_else(|| {
                        internal(format!(
                            "unknown APNs signing request state '{}'",
                            record.state
                        ))
                    })?;
                    Some(AppleApnsPending {
                        id: record.id.clone(),
                        apple_id: record.apple_id.clone(),
                        verification_url: record.verification_url.clone().unwrap_or_default(),
                        state,
                        created_at: record.created_at,
                        plist: record
                            .plist
                            .as_ref()
                            .map(|bytes| base64::engine::general_purpose::STANDARD.encode(bytes)),
                        error: match state {
                            AppleApnsRequestState::Expired => {
                                Some("the signing request expired".to_owned())
                            }
                            AppleApnsRequestState::Denied => {
                                Some("the signing request was denied".to_owned())
                            }
                            _ => None,
                        },
                    })
                }
                None => None,
            };

            let active = active_record(&records).and_then(summary);
            let mut warnings = Vec::new();
            if let Some(active) = &active {
                let verb = if active.not_after <= now {
                    Some("expired")
                } else if active.not_after < now.add_days(30) {
                    Some("expires")
                } else {
                    None
                };
                if let Some(verb) = verb {
                    warnings.push(format!(
                        "APNs certificate {verb} on {}; renew it with Apple ID {} using mttx apple apns setup",
                        active.not_after, active.apple_id
                    ));
                }
            }
            let mut history: Vec<_> = records.iter().filter_map(summary).collect();
            history.sort_by_key(|item| std::cmp::Reverse(item.imported_at));
            Ok(Responses::new(AppleApnsStatus {
                active,
                pending,
                history,
                warnings,
            }))
        }
    })
}
