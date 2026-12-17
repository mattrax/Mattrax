//! Admin API handlers for Apple APNs and enrollment.

use std::sync::Arc;

use base64::Engine as _;
use mttx_api::{
    Apple, AppleApnsCertificateSummary, AppleApnsImported, AppleApnsPending,
    AppleApnsRequestStatus, AppleApnsStatus, AppleEnrollmentCreated, CREATE_APPLE_ENROLLMENT,
    GET_APPLE_APNS, GET_APPLE_APNS_REQUEST, IMPORT_APPLE_APNS, START_APPLE_APNS_REQUEST,
    StartAppleApnsResponse,
};
use mttx_depot::{NewAppleApnsRequest, NewAppleEnrollment};
use mttx_domain::{DeploymentVersion, SecretName, SecretRef, Sha256, TenantId, Timestamp};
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
        .with(get_apns_request(Arc::clone(&state)))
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
    let layer = TenantScopeLayer::<mttx_api::DevicesManage>::new(&state);
    START_APPLE_APNS_REQUEST.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let _caller: &mttx_api::TenantCaller<mttx_api::DevicesManage> = req.provided.get();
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

fn get_apns_request(state: Arc<ApiState>) -> Handled<Apple> {
    let layer = TenantScopeLayer::<mttx_api::DevicesManage>::new(&state);
    GET_APPLE_APNS_REQUEST.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let _caller: &mttx_api::TenantCaller<mttx_api::DevicesManage> = req.provided.get();
            let Some(mut record) = state
                .depot
                .apple_apns_request_get(&tenant, &req.path.id)
                .await
                .map_err(internal)?
            else {
                return Err(problem(
                    StatusCode::NOT_FOUND,
                    "request-not-found",
                    "APNs signing request not found",
                ));
            };
            let now = Timestamp::now();
            if record.state == "pending" && record.plist.is_none() {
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
                match status.state.as_str() {
                    "signed" => {
                        if let Some(plist) = status.plist.as_deref()
                            && let Ok(bytes) =
                                base64::engine::general_purpose::STANDARD.decode(plist)
                        {
                            state
                                .depot
                                .apple_apns_request_set_state(
                                    &tenant,
                                    &record.id,
                                    "signed",
                                    Some(&bytes),
                                    now,
                                )
                                .await
                                .map_err(internal)?;
                            record = state
                                .depot
                                .apple_apns_request_get(&tenant, &record.id)
                                .await
                                .map_err(internal)?
                                .unwrap_or(record);
                        }
                    }
                    "expired" | "denied" => {
                        state
                            .depot
                            .apple_apns_request_set_state(
                                &tenant,
                                &record.id,
                                &status.state,
                                None,
                                now,
                            )
                            .await
                            .map_err(internal)?;
                        record.state = status.state;
                    }
                    _ => {}
                }
            }
            Ok(Responses::new(AppleApnsRequestStatus {
                id: record.id,
                state: record.state,
                verification_url: record.verification_url,
                plist: record
                    .plist
                    .map(|bytes| base64::engine::general_purpose::STANDARD.encode(bytes)),
                error: None,
            }))
        }
    })
}

fn import_apns(state: Arc<ApiState>) -> Handled<Apple> {
    let layer = TenantScopeLayer::<mttx_api::DevicesManage>::new(&state);
    IMPORT_APPLE_APNS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let _caller: &mttx_api::TenantCaller<mttx_api::DevicesManage> = req.provided.get();
            let requests = state
                .depot
                .apple_apns_request_list(&tenant)
                .await
                .map_err(internal)?;
            let previous_topic = requests
                .iter()
                .find(|record| record.state == "imported")
                .and_then(|record| record.topic.clone());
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
            let chain = apple_certs::Certificate::parse_pem_chain(&certificate_pem)
                .map_err(|error| {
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
            let current_topic = match crate::apple_push::active_credentials(&state, &tenant).await {
                Ok(Some(current)) => Some(current.topic),
                _ => previous_topic,
            };
            if let Some(current_topic) = current_topic
                && current_topic != info.topic
                && !req.payload.allow_topic_change.unwrap_or(false)
            {
                return Err(problem(
                    StatusCode::CONFLICT,
                    "topic-change",
                    format!(
                        "the certificate topic '{}' differs from the tenant's current topic '{}'; pass --allow-topic-change to replace it",
                        info.topic, current_topic
                    ),
                ));
            }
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
            let key_pem = key.to_pkcs8_pem().map_err(|error| internal(error.to_string()))?;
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
    let layer = TenantScopeLayer::<mttx_api::DevicesRead>::new(&state);
    GET_APPLE_APNS.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let _caller: &mttx_api::TenantCaller<mttx_api::DevicesRead> = req.provided.get();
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
            let requests = state
                .depot
                .apple_apns_request_list(&tenant)
                .await
                .map_err(internal)?;
            let pending = requests
                .iter()
                .find(|record| matches!(record.state.as_str(), "pending" | "signed"))
                .map(|record| AppleApnsPending {
                    id: record.id.clone(),
                    apple_id: record.apple_id.clone(),
                    verification_url: record.verification_url.clone(),
                    state: record.state.clone(),
                    created_at: record.created_at,
                });
            let history: Vec<AppleApnsCertificateSummary> = requests
                .iter()
                .filter(|record| record.state == "imported")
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

pub fn create_apple_enrollment(state: Arc<ApiState>) -> Handled<mttx_api::Enrollment> {
    let layer = TenantScopeLayer::<mttx_api::EnrollmentsCreate>::new(&state);
    CREATE_APPLE_ENROLLMENT.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let tenant = req.path.tenant.clone();
            let _caller: &mttx_api::TenantCaller<mttx_api::EnrollmentsCreate> = req.provided.get();
            let Some(tenant_record) = state.depot.tenant_get(&tenant).await.map_err(internal)?
            else {
                return Err(tenant_not_found());
            };
            let _ = tenant_record;
            let Some((config, _)) = active_config_and_version(&state, &tenant)
                .await
                .map_err(internal)?
            else {
                return Err(problem(
                    StatusCode::CONFLICT,
                    "apple-enrollment-disabled",
                    "Apple enrollment needs an active deployment with tenant.apple.enrollment",
                ));
            };
            let Some(enrollment_config) = config
                .tenant
                .apple
                .as_ref()
                .and_then(|apple| apple.enrollment.as_ref())
            else {
                return Err(problem(
                    StatusCode::CONFLICT,
                    "apple-enrollment-disabled",
                    "Apple enrollment is not enabled in the active deployment",
                ));
            };
            let ttl_minutes = req
                .payload
                .expires_in_seconds
                .map(|seconds| i64::from(seconds).div_euclid(60).clamp(1, 1440))
                .unwrap_or(60);
            let now = Timestamp::now();
            let expires_at = now.add_minutes(ttl_minutes);
            let token = format!("aple_{}", crate::crypto::generate_secret());
            let hash = crate::crypto::hash_secret(&token);
            let id = format!("aen_{}", ulid::Ulid::generate());
            state
                .depot
                .apple_enrollment_create(NewAppleEnrollment {
                    id,
                    tenant_id: tenant.clone(),
                    token_sha256: hash,
                    expires_at,
                    max_devices: enrollment_config.max_devices,
                    created_at: now,
                })
                .await
                .map_err(internal)?;
            let base = state.base_url(&req.raw().headers);
            let enroll_url = format!("{base}/enroll/apple/{token}");
            let profile_url = format!("{base}/enroll/apple/{token}/profile");
            Ok(Responses::new(AppleEnrollmentCreated {
                token,
                expires_at,
                enroll_url,
                profile_url,
                code_required: enrollment_config.code.is_some(),
                max_devices: enrollment_config.max_devices,
            }))
        }
    })
}

async fn active_config_and_version(
    state: &ApiState,
    tenant: &TenantId,
) -> Result<Option<(mttx_config_schema::ResolvedConfig, DeploymentVersion)>, String> {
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
    let Some(config) = state
        .active_config(tenant, version)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    Ok(Some((config, version)))
}
