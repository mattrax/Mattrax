//! Admin API handlers for Apple APNs and enrollment.

use std::sync::Arc;

use base64::Engine as _;
use mttx_api::{
    Apple, AppleApnsCertificateSummary, AppleApnsImported, AppleApnsPending, AppleApnsRequestState,
    AppleApnsStatus, GET_APPLE_APNS, IMPORT_APPLE_APNS, START_APPLE_APNS_REQUEST, SecretsRead,
    SecretsWrite, StartAppleApnsResponse,
};
use mttx_depot::NewAppleApnsRequest;
use mttx_domain::{SecretName, SecretRef, Sha256, Timestamp};
use ruse::{Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;
use services_api::{CreateLinkRequest, LinkStatusResponse};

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

fn secret_name_or(value: Option<SecretName>, default: &str) -> Result<SecretName, String> {
    match value {
        Some(name) => Ok(name),
        None => SecretName::parse(default).map_err(|error| error.to_string()),
    }
}

fn start_apns_request(state: Arc<ApiState>) -> Handled<Apple> {
    let layer = TenantScopeLayer::<SecretsWrite>::new(&state);
    START_APPLE_APNS_REQUEST.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let _caller: &mttx_api::TenantCaller<SecretsWrite> = req.provided.get();
            let tenant_record = state
                .depot
                .tenant_get(&tenant)
                .await
                .map_err(internal)?
                .ok_or_else(tenant_not_found)?;
            let certificate_secret_name =
                secret_name_or(req.payload.certificate_secret.clone(), "apple-apns-cert").map_err(
                    |error| {
                        problem(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "invalid-secret-name",
                            error,
                        )
                    },
                )?;
            let private_key_secret_name =
                secret_name_or(req.payload.private_key_secret.clone(), "apple-apns-key").map_err(
                    |error| {
                        problem(
                            StatusCode::UNPROCESSABLE_ENTITY,
                            "invalid-secret-name",
                            error,
                        )
                    },
                )?;
            let key = apple_certs::PrivateKey::generate_rsa_2048()
                .map_err(|error| internal(format!("generate APNs key: {error}")))?;
            let csr =
                apple_certs::generate_csr(&key, Some(&tenant_record.name), Some(tenant.as_str()))
                    .map_err(|error| internal(format!("generate APNs CSR: {error}")))?;
            let id = format!("aar_{}", ulid::Ulid::generate());
            let purpose = format!("mattrax apple apns request {tenant} {id}");
            let encrypted_key = state
                .crypto
                .encrypt_bytes(
                    &purpose,
                    key.to_pkcs8_pem()
                        .map_err(|error| internal(error.to_string()))?
                        .as_bytes(),
                )
                .map_err(internal)?;
            let base = state.base_url(&req.raw().headers);
            let client = services_client::ServicesClient::new(&state.services_url);
            let created = client
                .create_link(&CreateLinkRequest {
                    csr_der: base64::engine::general_purpose::STANDARD.encode(&csr),
                    tenant_name: tenant_record.name,
                    server_origin: base,
                })
                .await
                .map_err(|error| {
                    problem(
                        StatusCode::BAD_GATEWAY,
                        "services-unavailable",
                        format!("could not start APNs signing request: {error}"),
                    )
                })?;
            let now = Timestamp::now();
            state
                .depot
                .apple_apns_request_create(NewAppleApnsRequest {
                    id: id.clone(),
                    tenant_id: tenant.clone(),
                    apple_id: req.payload.apple_id.clone(),
                    certificate_secret_name,
                    private_key_secret_name,
                    encrypted_key,
                    csr_der: csr.clone(),
                    link_id: created.link_id,
                    poll_token: created.poll_token,
                    verification_url: created.verification_url.clone(),
                    created_at: now,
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
    let layer = TenantScopeLayer::<SecretsWrite>::new(&state);
    IMPORT_APPLE_APNS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let _caller: &mttx_api::TenantCaller<SecretsWrite> = req.provided.get();
            let requests = state
                .depot
                .apple_apns_request_list(&tenant)
                .await
                .map_err(internal)?;
            let Some(request) = requests
                .into_iter()
                .find(|record| matches!(record.state.as_str(), "pending" | "signed"))
            else {
                return Err(problem(
                    StatusCode::CONFLICT,
                    "no-apns-request",
                    "there is no pending APNs signing request; run mttx apple apns setup first",
                ));
            };
            let purpose = format!("mattrax apple apns request {tenant} {}", request.id);
            let key_pem = state
                .crypto
                .decrypt_bytes(&purpose, &request.encrypted_key)
                .map_err(|error| internal(format!("decrypt pending APNs key: {error}")))?;
            let key_pem = String::from_utf8(key_pem)
                .map_err(|_| internal("pending APNs key is not UTF-8"))?;
            let key = apple_certs::PrivateKey::from_pem(&key_pem)
                .map_err(|error| internal(format!("parse pending APNs key: {error}")))?;
            let certificate_pem = req.payload.certificate.trim().to_owned();
            let chain =
                apple_certs::Certificate::parse_pem_chain(&certificate_pem).map_err(|error| {
                    problem(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "invalid-certificate",
                        format!("invalid APNs certificate: {error}"),
                    )
                })?;
            let certificate = chain.first().cloned().ok_or_else(|| {
                problem(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "invalid-certificate",
                    "certificate PEM contains no certificate",
                )
            })?;
            let now = Timestamp::now();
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
            let certificate_pem = certificate.to_pem();
            let certificate_envelope = state
                .crypto
                .encrypt(&tenant, &request.certificate_secret_name, &certificate_pem)
                .map_err(internal)?;
            let certificate_version = state
                .depot
                .secret_create(
                    &tenant,
                    &request.certificate_secret_name,
                    &certificate_envelope,
                )
                .await
                .map_err(internal)?;
            let key_pem = key
                .to_pkcs8_pem()
                .map_err(|error| internal(error.to_string()))?;
            let key_envelope = state
                .crypto
                .encrypt(&tenant, &request.private_key_secret_name, &key_pem)
                .map_err(internal)?;
            let private_key_version = state
                .depot
                .secret_create(&tenant, &request.private_key_secret_name, &key_envelope)
                .await
                .map_err(internal)?;
            let not_before = Timestamp::from_unix_timestamp(info.not_before)
                .map_err(|error| internal(error.to_string()))?;
            let not_after = Timestamp::from_unix_timestamp(info.not_after)
                .map_err(|error| internal(error.to_string()))?;
            state
                .depot
                .apple_apns_request_complete(
                    &tenant,
                    &request.id,
                    &info.topic,
                    &info.fingerprint_sha256,
                    not_before,
                    not_after,
                    certificate_version.version,
                    private_key_version.version,
                    now,
                )
                .await
                .map_err(internal)?;
            Ok(Responses::new(AppleApnsImported {
                topic: info.topic,
                fingerprint: info.fingerprint_sha256,
                not_before,
                not_after,
                certificate: SecretRef {
                    name: request.certificate_secret_name,
                    version: certificate_version.version,
                },
                private_key: SecretRef {
                    name: request.private_key_secret_name,
                    version: private_key_version.version,
                },
            }))
        }
    })
}

fn get_apns(state: Arc<ApiState>) -> Handled<Apple> {
    let layer = TenantScopeLayer::<SecretsRead>::new(&state);
    GET_APPLE_APNS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let _caller: &mttx_api::TenantCaller<SecretsRead> = req.provided.get();
            let now = Timestamp::now();
            let mut warnings = Vec::new();
            let active = match crate::apple_push::active_credentials(&state, &tenant).await {
                Ok(Some(credentials)) => {
                    if credentials.not_after <= now {
                        warnings.push("APNs certificate has expired".to_owned());
                    } else if credentials.not_after < now.add_days(30) {
                        warnings.push(format!(
                            "APNs certificate expires on {} (within 30 days)",
                            credentials.not_after
                        ));
                    }
                    Some(AppleApnsCertificateSummary {
                        topic: credentials.topic,
                        fingerprint: credentials.fingerprint,
                        not_before: credentials.not_before,
                        not_after: credentials.not_after,
                        certificate: credentials.certificate_ref,
                        private_key: credentials.private_key_ref,
                        imported_at: now,
                    })
                }
                Ok(None) => None,
                Err(error) => {
                    warnings.push(format!("APNs certificate is invalid: {error}"));
                    None
                }
            };
            let mut requests = state
                .depot
                .apple_apns_request_list(&tenant)
                .await
                .map_err(internal)?;
            let pending_index = requests.iter().position(|record| {
                matches!(
                    AppleApnsRequestState::parse(&record.state),
                    Some(AppleApnsRequestState::Pending | AppleApnsRequestState::Signed)
                )
            });
            if let Some(index) = pending_index {
                let record = &mut requests[index];
                if AppleApnsRequestState::parse(&record.state)
                    == Some(AppleApnsRequestState::Pending)
                    && record.plist.is_none()
                {
                    let client = services_client::ServicesClient::new(&state.services_url);
                    let status: LinkStatusResponse = client
                        .get_link(&record.link_id, &record.poll_token)
                        .await
                        .map_err(|error| {
                            problem(
                                StatusCode::BAD_GATEWAY,
                                "services-unavailable",
                                format!("could not poll APNs signing request: {error}"),
                            )
                        })?;
                    match AppleApnsRequestState::parse(&status.state) {
                        Some(AppleApnsRequestState::Signed) => {
                            if let Some(plist) = status.plist.as_deref()
                                && let Ok(bytes) =
                                    base64::engine::general_purpose::STANDARD.decode(plist)
                            {
                                state
                                    .depot
                                    .apple_apns_request_set_state(
                                        &tenant,
                                        &record.id,
                                        AppleApnsRequestState::Signed.as_str(),
                                        Some(&bytes),
                                        now,
                                    )
                                    .await
                                    .map_err(internal)?;
                                record.state = AppleApnsRequestState::Signed.as_str().to_owned();
                                record.plist = Some(bytes);
                                record.updated_at = now;
                            }
                        }
                        Some(
                            next_state @ (AppleApnsRequestState::Expired
                            | AppleApnsRequestState::Denied),
                        ) => {
                            state
                                .depot
                                .apple_apns_request_set_state(
                                    &tenant,
                                    &record.id,
                                    next_state.as_str(),
                                    None,
                                    now,
                                )
                                .await
                                .map_err(internal)?;
                            record.state = next_state.as_str().to_owned();
                            record.updated_at = now;
                        }
                        _ => {}
                    }
                }
            }
            let pending = match pending_index {
                Some(index) => {
                    let record = &requests[index];
                    let state = AppleApnsRequestState::parse(&record.state).ok_or_else(|| {
                        internal(format!(
                            "unknown APNs signing request state '{}'",
                            record.state
                        ))
                    })?;
                    Some(AppleApnsPending {
                        id: record.id.clone(),
                        apple_id: record.apple_id.clone(),
                        verification_url: record.verification_url.clone(),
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
            let history: Vec<AppleApnsCertificateSummary> = requests
                .iter()
                .filter(|record| record.state == AppleApnsRequestState::Imported.as_str())
                .filter_map(|record| {
                    let topic = record.topic.clone()?;
                    let fingerprint = record.fingerprint.clone()?;
                    let not_before = record.not_before?;
                    let not_after = record.not_after?;
                    Some(AppleApnsCertificateSummary {
                        topic,
                        fingerprint,
                        not_before,
                        not_after,
                        certificate: record.certificate_version.map(|version| SecretRef {
                            name: record.certificate_secret_name.clone(),
                            version,
                        }),
                        private_key: record.private_key_version.map(|version| SecretRef {
                            name: record.private_key_secret_name.clone(),
                            version,
                        }),
                        imported_at: record.completed_at.unwrap_or(record.updated_at),
                    })
                })
                .collect();
            if let Some(latest) = history.first() {
                let active_ref = active
                    .as_ref()
                    .and_then(|summary| summary.certificate.as_ref());
                if active_ref != latest.certificate.as_ref() {
                    warnings.push(
                        "the latest imported APNs certificate is not in the active deployment yet"
                            .to_owned(),
                    );
                }
            }
            Ok(Responses::new(AppleApnsStatus {
                active,
                pending,
                history,
                warnings,
            }))
        }
    })
}
