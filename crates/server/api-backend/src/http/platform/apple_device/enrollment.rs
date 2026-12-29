//! Apple enrollment (part 05, "Apple"): the profile download, the Profile
//! Service and SCEP. Each tenant has its own CA, so the SCEP and Profile Service
//! URLs carry the tenant ID, which isn't secret. Challenges carry the secret.

use mttx_depot::{EnrolledUser, Expect};
use mttx_domain::{EntropyRng, Permission};
use serde::{Deserialize, Serialize};

use super::*;
use crate::identity::config_cache::CachedConfig;

const PROFILE_CHALLENGE_PURPOSE: &str = "apple-profile-challenge";
const SCEP_CHALLENGE_KIND: &str = "scep-challenge";
const CHALLENGE_TTL_MINUTES: i64 = 15;

/// What the Profile Service URL carries: sealed by the server, so the device can't change it.
#[derive(Serialize, Deserialize)]
struct ProfileChallenge {
    tenant: String,
    /// The person the device is recorded against. Absent for a shared device.
    user: Option<EnrolledUser>,
    expires_at: i64,
}

/// A single-use SCEP challenge, stored under its hash until it's used or expires.
#[derive(Serialize, Deserialize)]
struct ScepChallenge {
    tenant: String,
    udid: String,
    serial_number: String,
    user: Option<EnrolledUser>,
}

pub(super) fn query_param(query: Option<&str>, name: &str) -> Option<String> {
    let query = query?;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key == name {
            return Some(percent_decode(value, true).unwrap_or_else(|_| value.to_owned()));
        }
    }
    None
}

pub(super) async fn enrollment_config(
    state: &ApiState,
    tenant: &TenantId,
) -> Result<Arc<CachedConfig>, Response<Body>> {
    let record = state
        .store
        .depot
        .tenant_get(tenant)
        .await
        .map_err(internal_error)?
        .ok_or_else(|| {
            problem(
                StatusCode::NOT_FOUND,
                "tenant-not-found",
                "tenant not found",
            )
        })?;
    let Some(version) = record.active_deployment else {
        return Err(problem(
            StatusCode::NOT_FOUND,
            "no-deployment",
            "tenant has no active deployment",
        ));
    };
    state
        .env()
        .active_config(tenant, version)
        .await
        .map_err(|error| problem(StatusCode::INTERNAL_SERVER_ERROR, "internal-error", error))?
        .ok_or_else(|| {
            problem(
                StatusCode::NOT_FOUND,
                "no-deployment",
                "tenant configuration not found",
            )
        })
}

/// The tenant's active configuration, if Apple enrollment is enabled in it.
async fn apple_enrollment_config(
    state: &ApiState,
    tenant: &TenantId,
) -> Result<Arc<CachedConfig>, Response<Body>> {
    let config = enrollment_config(state, tenant).await?;
    let enabled = config
        .config
        .tenant
        .apple
        .as_ref()
        .and_then(|apple| apple.enrollment.as_ref())
        .is_some();
    if !enabled {
        return Err(problem(
            StatusCode::FORBIDDEN,
            "enrollment-disabled",
            "Apple enrollment is not enabled for this tenant",
        ));
    }
    Ok(config)
}

/// The tenant an enrollment URL names.
pub(super) async fn tenant_for_enrollment(
    state: &ApiState,
    tenant: &str,
) -> Result<mttx_domain::Tenant, Response<Body>> {
    crate::http::enrollment::enrollment_tenant(state, tenant)
        .await
        .map_err(internal_error)?
        .ok_or_else(|| {
            problem(
                StatusCode::NOT_FOUND,
                "enrollment-not-found",
                "enrollment URL not found",
            )
        })
}

pub(super) fn tenant_max_devices(config: &mttx_config_schema::ResolvedConfig) -> Option<u32> {
    config.tenant.max_devices
}

async fn apns_topic(state: &ApiState, tenant: &TenantId) -> Result<String, Response<Body>> {
    match apple_push::active_credentials(
        &state.store.depot,
        &state.secrets.crypto,
        state.now(),
        tenant,
    )
    .await
    {
        Ok(Some(credentials)) => Ok(credentials.topic),
        Ok(None) => Err(problem(
            StatusCode::CONFLICT,
            "missing-apns",
            "Apple management requires an APNs certificate; run `mttx apple apns setup`",
        )),
        Err(error) => Err(problem(StatusCode::CONFLICT, "invalid-apns", error)),
    }
}

async fn tenant_record(
    state: &ApiState,
    tenant: &TenantId,
) -> Result<mttx_domain::Tenant, Response<Body>> {
    match state.store.depot.tenant_get(tenant).await {
        Ok(Some(record)) => Ok(record),
        _ => Err(problem(
            StatusCode::NOT_FOUND,
            "tenant-not-found",
            "tenant not found",
        )),
    }
}

async fn signed_profile(state: &ApiState, tenant: &TenantId, plist: &[u8]) -> Response<Body> {
    let (_, ca_cert, ca_key) = match state.secrets.apple_pki.current_ca(tenant).await {
        Ok(ca) => ca,
        Err(error) => return internal_error(error),
    };
    let signed = match apple_certs::cms_sign_inline(plist, &ca_cert, &ca_key) {
        Ok(signed) => signed,
        Err(error) => return internal_error(error),
    };
    let mut response = response(StatusCode::OK, "application/x-apple-aspen-config", signed);
    let _ = response.headers_mut().insert(
        http::header::CONTENT_DISPOSITION,
        http::HeaderValue::from_static("attachment; filename=mattrax.mobileconfig"),
    );
    response
}

fn seal_profile_challenge(
    state: &ApiState,
    challenge: &ProfileChallenge,
) -> Result<String, String> {
    let json = serde_json::to_string(challenge).map_err(|error| error.to_string())?;
    state
        .secrets
        .crypto
        .encrypt_string(PROFILE_CHALLENGE_PURPOSE, &json)
        .map_err(|error| error.to_string())
}

fn open_profile_challenge(
    state: &ApiState,
    sealed: &str,
) -> Result<ProfileChallenge, &'static str> {
    let json = state
        .secrets
        .crypto
        .decrypt_string(PROFILE_CHALLENGE_PURPOSE, sealed)
        .map_err(|_| "the enrollment challenge is not valid")?;
    serde_json::from_str(&json).map_err(|_| "the enrollment challenge is not valid")
}

fn scep_store_key(challenge: &str) -> String {
    hex::encode(crate::identity::tokens::hash_secret(challenge))
}

/// The enrollment profile download. It needs a signed-in person who may enroll
/// devices in the URL's tenant. `?user=shared` records a shared device and needs
/// `devices:manage`. Everyone else enrolls a device for themselves.
pub(super) async fn enroll_profile_response(
    state: &ApiState,
    tenant: &str,
    uri: &http::Uri,
    headers: &HeaderMap,
) -> Response<Body> {
    let tenant = match tenant_for_enrollment(state, tenant).await {
        Ok(tenant) => tenant,
        Err(response) => return response,
    };
    let tenant_id = tenant.id.clone();
    if let Err(response) = apple_enrollment_config(state, &tenant_id).await {
        return response;
    }
    let context = match state.env().tenant_context(&tenant_id, false).await {
        Ok(context) => context,
        Err(_) => {
            return problem(
                StatusCode::NOT_FOUND,
                "tenant-not-found",
                "tenant not found",
            );
        }
    };
    let authenticated = match state
        .authenticate(headers, &http::Method::GET, uri, None)
        .await
    {
        Ok(authenticated) => authenticated,
        Err(_) => {
            return problem(
                StatusCode::UNAUTHORIZED,
                "sign-in-required",
                "sign in to download the enrollment profile",
            );
        }
    };
    let permissions = context.access.permissions(&authenticated);
    let may_manage = permissions
        .iter()
        .any(|permission| *permission == Permission::DevicesManage);
    if !mttx_domain::may_enroll(&permissions) {
        return problem(
            StatusCode::FORBIDDEN,
            "not-granted",
            "this sign-in can't enroll devices in this tenant",
        );
    }
    let shared = query_param(uri.query(), "user").as_deref() == Some("shared");
    if shared && !may_manage {
        return problem(
            StatusCode::FORBIDDEN,
            "shared-needs-manage",
            "only people who manage devices can enroll a shared device",
        );
    }
    let actor = &authenticated.identity.actor;
    let user = (!shared).then(|| EnrolledUser {
        provider: actor.provider.clone(),
        subject: actor.subject.clone(),
        email: actor.email.as_ref().map(ToString::to_string),
    });
    let challenge = match seal_profile_challenge(
        state,
        &ProfileChallenge {
            tenant: tenant_id.to_string(),
            user,
            expires_at: state
                .now()
                .add_minutes(CHALLENGE_TTL_MINUTES)
                .unix_timestamp(),
        },
    ) {
        Ok(challenge) => challenge,
        Err(error) => return internal_error(error),
    };
    let topic_check = apns_topic(state, &tenant_id).await;
    if let Err(response) = topic_check {
        return response;
    }
    let base = state.management_url(&tenant);
    let params = ProfileServiceParams {
        organization: tenant.name.clone(),
        url: format!(
            "{base}/mdm/apple/enroll/{tenant_id}?c={}",
            percent_encode(&challenge)
        ),
        challenge,
    };
    match profile_service_plist(&params) {
        Ok(plist) => signed_profile(state, &tenant_id, &plist).await,
        Err(error) => internal_error(error),
    }
}

/// The Profile Service. The device posts its CMS-signed attributes to the URL
/// the profile named. The sealed challenge in the URL says who the device is for.
/// It returns the enrollment profile, with a single-use SCEP challenge.
pub(super) async fn enroll_device_response(
    state: &ApiState,
    tenant_raw: &str,
    query: Option<&str>,
    body: &[u8],
) -> Response<Body> {
    let tenant_id = match TenantId::parse(tenant_raw) {
        Ok(tenant) => tenant,
        Err(_) => {
            return problem(
                StatusCode::NOT_FOUND,
                "tenant-not-found",
                "tenant not found",
            );
        }
    };
    let Some(sealed) = query_param(query, "c") else {
        return problem(
            StatusCode::FORBIDDEN,
            "invalid-device-attributes",
            "the enrollment challenge is missing",
        );
    };
    let claims = match open_profile_challenge(state, &sealed) {
        Ok(claims) => claims,
        Err(detail) => return problem(StatusCode::FORBIDDEN, "invalid-device-attributes", detail),
    };
    if claims.tenant != tenant_id.to_string() || claims.expires_at <= state.now().unix_timestamp() {
        return problem(
            StatusCode::FORBIDDEN,
            "invalid-device-attributes",
            "the enrollment challenge is for another tenant or has expired",
        );
    }
    if let Err(response) = apple_enrollment_config(state, &tenant_id).await {
        return response;
    }
    let content = match state.secrets.apple_pki.verify_device_attributes(body) {
        Ok(content) => content,
        Err(error) => {
            return problem(
                StatusCode::FORBIDDEN,
                "invalid-device-attributes",
                error.to_string(),
            );
        }
    };
    let attributes = match plist::from_bytes::<ProfileServiceAttributes>(&content) {
        Ok(attributes) => attributes,
        Err(error) => {
            return problem(
                StatusCode::BAD_REQUEST,
                "invalid-device-attributes",
                format!("could not decode device attributes: {error}"),
            );
        }
    };
    let (Some(udid), Some(serial_number)) = (
        attributes.udid.filter(|udid| !udid.is_empty()),
        attributes.serial.filter(|serial| !serial.is_empty()),
    ) else {
        return problem(
            StatusCode::BAD_REQUEST,
            "invalid-device-attributes",
            "the device attributes have no UDID or serial number",
        );
    };
    let topic = match apns_topic(state, &tenant_id).await {
        Ok(topic) => topic,
        Err(response) => return response,
    };
    let tenant = match tenant_record(state, &tenant_id).await {
        Ok(tenant) => tenant,
        Err(response) => return response,
    };
    let now = state.now();
    let challenge =
        crypto::SecretCrypto::base64url(&crypto::random_bytes::<24>(&*state.time.entropy));
    let scep = ScepChallenge {
        tenant: tenant_id.to_string(),
        udid,
        serial_number,
        user: claims.user,
    };
    let value = match serde_json::to_vec(&scep) {
        Ok(value) => value,
        Err(error) => return internal_error(error),
    };
    match state
        .store
        .depot
        .ephemeral_put(
            SCEP_CHALLENGE_KIND,
            &scep_store_key(&challenge),
            Expect::Absent,
            Some((&value, now.add_minutes(CHALLENGE_TTL_MINUTES))),
            now,
        )
        .await
    {
        Ok(true) => {}
        Ok(false) => return internal_error("could not record the SCEP challenge"),
        Err(error) => return internal_error(error),
    }
    let base = state.management_url(&tenant);
    let params = EnrollmentProfileParams {
        organization: tenant.name.clone(),
        server_url: format!("{base}/mdm/apple/mdm"),
        topic,
        scep_url: format!("{base}/mdm/apple/scep/{tenant_id}"),
        scep_challenge: challenge,
    };
    match enrollment_profile_plist(&params) {
        Ok(plist) => signed_profile(state, &tenant_id, &plist).await,
        Err(error) => internal_error(error),
    }
}

/// Takes a SCEP challenge. It's single-use: a second `PKCSReq` with it finds nothing.
async fn take_scep_challenge(
    state: &ApiState,
    tenant: &TenantId,
    challenge: &str,
) -> Option<ScepChallenge> {
    let taken = state
        .store
        .depot
        .ephemeral_take(SCEP_CHALLENGE_KIND, &scep_store_key(challenge), state.now())
        .await
        .ok()??;
    let claims: ScepChallenge = serde_json::from_slice(&taken).ok()?;
    (claims.tenant == tenant.to_string()).then_some(claims)
}

pub(super) async fn scep_response(
    state: &ApiState,
    tenant_raw: &str,
    query: &str,
    body: &[u8],
) -> Response<Body> {
    let tenant_id = match TenantId::parse(tenant_raw) {
        Ok(tenant) => tenant,
        Err(_) => {
            return problem(
                StatusCode::NOT_FOUND,
                "tenant-not-found",
                "tenant not found",
            );
        }
    };
    let operation = match scep::parse_operation(query, body) {
        Ok(operation) => operation,
        Err(error) => return problem(StatusCode::BAD_REQUEST, "invalid-scep", error.to_string()),
    };
    let (_, ca_cert, ca_key) = match state.secrets.apple_pki.current_ca(&tenant_id).await {
        Ok(ca) => ca,
        Err(error) => {
            return problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal-error",
                error.to_string(),
            );
        }
    };
    match operation {
        scep::Operation::GetCACert => {
            let (content_type, bytes) = scep::cacert_response(&ca_cert);
            response(StatusCode::OK, content_type, bytes)
        }
        scep::Operation::GetCACaps => {
            response(StatusCode::OK, "text/plain", scep::cacaps().to_vec())
        }
        scep::Operation::GetNextCACert => {
            let (content_type, bytes) = scep::next_cacert_response(&ca_cert);
            response(StatusCode::OK, content_type, bytes)
        }
        scep::Operation::PkiOperation { body } => {
            let request = match scep::parse_request(&body) {
                Ok(request) => request,
                Err(error) => {
                    return problem(StatusCode::BAD_REQUEST, "invalid-scep", error.to_string());
                }
            };
            let csr = match scep::decrypt_csr(&request, &ca_cert, &ca_key) {
                Ok(csr) => csr,
                Err(error) => {
                    return problem(StatusCode::BAD_REQUEST, "invalid-scep", error.to_string());
                }
            };
            let now = state.now();
            let binding = match request.message_type {
                scep::MessageType::PKCSReq => {
                    match scep::csr_challenge_password(&csr)
                        .filter(|challenge| !challenge.is_empty())
                    {
                        Some(challenge) => take_scep_challenge(state, &tenant_id, &challenge)
                            .await
                            .map(|claims| AppleCertificateBinding {
                                enrolled_user: claims.user,
                                udid: claims.udid,
                                serial_number: claims.serial_number,
                            }),
                        None => None,
                    }
                }
                scep::MessageType::RenewalReq => state
                    .secrets
                    .apple_pki
                    .verify_issued_certificate(&tenant_id, request.signer_certificate.to_der(), now)
                    .await
                    .ok()
                    .map(|record| record.binding),
                _ => None,
            };
            let Some(binding) = binding else {
                let failure_response = scep::build_cert_rep_failure(
                    &mut EntropyRng::new(&*state.time.entropy),
                    &ca_cert,
                    &ca_key,
                    &request.signer_certificate,
                    &request.transaction_id,
                    &request.sender_nonce,
                    "2",
                );
                return match failure_response {
                    Ok(bytes) => response(StatusCode::OK, "application/x-pki-message", bytes),
                    Err(error) => {
                        problem(StatusCode::BAD_REQUEST, "invalid-scep", error.to_string())
                    }
                };
            };
            let issued = match state
                .secrets
                .apple_pki
                .issue_certificate(&tenant_id, &csr, binding)
                .await
            {
                Ok(issued) => issued,
                Err(error) => {
                    return problem(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "internal-error",
                        error.to_string(),
                    );
                }
            };
            let chain =
                match apple_certs::Certificate::parse_pem_chain(&issued.certificate_chain_pem) {
                    Ok(chain) if !chain.is_empty() => chain,
                    _ => {
                        return problem(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "internal-error",
                            "issued certificate chain is empty",
                        );
                    }
                };
            match scep::build_cert_rep_success(
                &mut EntropyRng::new(&*state.time.entropy),
                &ca_cert,
                &ca_key,
                &chain[0],
                &request.signer_certificate,
                &request.transaction_id,
                &request.sender_nonce,
            ) {
                Ok(bytes) => response(StatusCode::OK, "application/x-pki-message", bytes),
                Err(error) => problem(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal-error",
                    error.to_string(),
                ),
            }
        }
    }
}
