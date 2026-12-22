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
use mttx_depot::TenantServiceLinkStatus;
use mttx_depot::{AppleApnsImport, AppleApnsRequestRecord, NewAppleApnsRequest};
use mttx_domain::EntropyRng;
use mttx_domain::Timestamp;
use ruse::{Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;

use crate::apple_push::{active_record, key_purpose};
use crate::auth::{TenantPermissionLayer, internal, problem};
use crate::http_util::OrInternal as _;
use crate::services;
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

fn new_request_id(state: &ApiState) -> String {
    format!(
        "aar_{}",
        mttx_domain::new_ulid(&*state.clock, &*state.entropy)
    )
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
    let layer = TenantPermissionLayer::<ApnsWrite>::new(&state);
    START_APPLE_APNS_REQUEST.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let caller: &mttx_api::TenantCaller = req.provided.get();
            let linked = state
                .depot
                .tenant_service_link_get(&tenant)
                .await
                .or_internal()?
                .filter(|link| {
                    link.status == TenantServiceLinkStatus::Active
                        && link.encrypted_private_key.is_some()
                });
            if linked.is_none() {
                return Err(problem(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "services-signing-unavailable",
                    "APNs signing through Mattrax Services needs a linked tenant. Sign the push certificate request with your own Apple MDM vendor certificate, then run `mttx apple apns import cert.pem --key key.pem --apple-id <apple id>`",
                ));
            }
            let now = state.now();
            let id = new_request_id(&state);
            let key = apple_certs::PrivateKey::generate_rsa_2048(&mut EntropyRng::new(&*state.entropy))
                .map_err(|error| internal(format!("generate APNs key: {error}")))?;
            let organization = state
                .depot
                .tenant_get(&tenant)
                .await
                .or_internal()?
                .map(|tenant| tenant.name)
                .unwrap_or_else(|| tenant.to_string());
            let csr_der = apple_certs::generate_csr(&key, Some(&organization), Some("Mattrax"))
                .map_err(|error| internal(format!("generate APNs CSR: {error}")))?;
            let fingerprint = apple_certs::csr_public_key_sha256(&csr_der)
                .map_err(|error| internal(format!("fingerprint APNs CSR: {error}")))?;
            let key_pem = key
                .to_pkcs8_pem()
                .map_err(|error| internal(error.to_string()))?;
            let encrypted_key = state
                .crypto
                .encrypt_string(&key_purpose(&tenant, &id), &key_pem)
                .or_internal()?;
            state
                .depot
                .apple_apns_request_create(NewAppleApnsRequest {
                    id: id.clone(),
                    tenant_id: tenant.clone(),
                    apple_id: req.payload.apple_id.clone(),
                    encrypted_key,
                    csr_der: Some(csr_der.clone()),
                    created_by: caller.actor().clone(),
                    created_at: now,
                })
                .await
                .or_internal()?;
            let csr_b64 = base64::engine::general_purpose::STANDARD.encode(&csr_der);
            let outbox = services::enqueue_apns_sign(&state, &tenant, &csr_b64, &id, now)
                .await
                .or_internal()?;
            Ok(Responses::new(StartAppleApnsResponse {
                id,
                verification_url: String::new(),
                csr_fingerprint: fingerprint,
                outbox_id: Some(outbox.id),
            }))
        }
    })
}
fn import_apns(state: Arc<ApiState>) -> Handled<Apple> {
    let layer = TenantPermissionLayer::<ApnsWrite>::new(&state);
    IMPORT_APPLE_APNS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let caller: &mttx_api::TenantCaller = req.provided.get();
            let now = state.now();
            let records = state
                .depot
                .apple_apns_request_list(&tenant)
                .await
                .or_internal()?;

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
                            "there is no pending APNs signing request; import the certificate with the private key it was issued for",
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
                    let id = new_request_id(&state);
                    let key_pem = key
                        .to_pkcs8_pem()
                        .map_err(|error| internal(error.to_string()))?;
                    let encrypted_key = state
                        .crypto
                        .encrypt_string(&key_purpose(&tenant, &id), &key_pem)
                        .or_internal()?;
                    state
                        .depot
                        .apple_apns_request_create(NewAppleApnsRequest {
                            id: id.clone(),
                            tenant_id: tenant.clone(),
                            apple_id: apple_id.to_owned(),
                            encrypted_key,
                            csr_der: None,
                            created_by: caller.actor().clone(),
                            created_at: now,
                        })
                        .await
                        .or_internal()?;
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
                        imported_by: caller.actor().clone(),
                        imported_at: now,
                    },
                )
                .await
                .or_internal()?;
            let record = state
                .depot
                .apple_apns_request_get(&tenant, &id)
                .await
                .or_internal()?
                .ok_or_else(|| internal("imported APNs certificate disappeared"))?;
            let imported = summary(&record)
                .ok_or_else(|| internal("imported APNs certificate is incomplete"))?;
            Ok(Responses::new(imported))
        }
    })
}

fn get_apns(state: Arc<ApiState>) -> Handled<Apple> {
    let layer = TenantPermissionLayer::<ApnsRead>::new(&state);
    GET_APPLE_APNS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let _caller: &mttx_api::TenantCaller = req.provided.get();
            let now = state.now();
            let records = state
                .depot
                .apple_apns_request_list(&tenant)
                .await
                .or_internal()?;

            let pending_index = records.iter().position(|record| {
                record.csr_der.is_some()
                    && matches!(
                        AppleApnsRequestState::parse(&record.state),
                        Some(AppleApnsRequestState::Pending | AppleApnsRequestState::Signed)
                    )
            });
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
                        verification_url: String::new(),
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
            if let Some(active) = &active
                && let Some(warning) =
                    crate::handlers_services::apns_expiry_warning(active.not_after, now)
            {
                warnings.push(format!(
                    "{} (Apple ID {})",
                    warning.message, active.apple_id
                ));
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
