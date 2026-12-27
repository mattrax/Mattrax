//! Device-facing Apple MDM routes: enrollment, SCEP, check-in, DDM and assets.

use std::sync::Arc;

use apple_dm_protocol::{
    BootstrapToken, CheckinRequest, Command, CommandCommand, CommandResults,
    DeclarationItemsResponse, EMPTY_DIGEST_CHALLENGE, EnrollmentProfileParams,
    ProfileServiceAttributes, ProfileServiceParams, StatusReport, SynchronizationTokens,
    TokensResponse, enrollment_profile_plist, profile_service_plist,
};
use base64::Engine as _;
use http::{HeaderMap, Response, StatusCode};
use mttx_api::DeviceActionType;
use mttx_depot::{
    Apple, AppleAuthenticateInput, AppleAuthenticateOutcome, AppleCertificateBinding,
    AppleIssuedCertificateRecord, AppleTokenUpdateInput, Device, DeviceActionCreateOutcome,
    NewAppleUserChannel, NewDeviceAction,
};
use mttx_domain::{TenantId, Timestamp, percent_decode, percent_encode};
use ruse::{Body, Endpoint, ErasedEndpoint, Input, Responses, status};
use ruse_openapi::OpenAPI;
use serde::Deserialize;

use crate::apple_deploy::{
    active_manifest_for_device, asset_key, build_manifest, facts_from_status_items,
};
use crate::apple_push;
use crate::crypto;
use crate::device_actions::CommandKind;
use crate::http_util::{build, problem_body};
use crate::state::ApiState;

mod enrollment;
mod mdm;

use enrollment::*;
use mdm::*;

#[derive(Deserialize, specta::Type)]
pub(super) struct EnrollTenantPath {
    tenant: String,
}

#[derive(Deserialize, specta::Type)]
pub(super) struct AssetPath {
    policy: String,
}

pub(super) fn response(status: StatusCode, content_type: &str, bytes: Vec<u8>) -> Response<Body> {
    build(
        status,
        &[
            ("content-type", content_type),
            ("cache-control", "no-store"),
        ],
        bytes,
    )
}

pub(super) fn json_response<T: serde::Serialize>(status: StatusCode, value: &T) -> Response<Body> {
    let bytes = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    response(status, "application/json", bytes)
}

pub(super) fn problem(status: StatusCode, code: &str, detail: impl Into<String>) -> Response<Body> {
    let body = problem_body(status, code, &detail.into());
    json_response(status, &body)
}

pub(super) fn internal_error(error: impl std::fmt::Display) -> Response<Body> {
    problem(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal-error",
        error.to_string(),
    )
}

pub(super) fn ok() -> Response<Body> {
    build(StatusCode::OK, &[], Body::empty())
}

const DEVICE_INFORMATION_QUERIES: &[&str] = &[
    "IsSupervised",
    "OSVersion",
    "BuildVersion",
    "Model",
    "ProductName",
    "SerialNumber",
    "DeviceName",
];

/// Queue a DeviceInformation command unless one is already awaiting a response.
pub(crate) async fn ensure_device_information_queued(
    state: &ApiState,
    tenant: &TenantId,
    device_id: &str,
    now: Timestamp,
) -> Result<bool, String> {
    let outcome = state
        .depot
        .device_action_create(NewDeviceAction {
            id: format!(
                "cmd_{}",
                mttx_domain::new_ulid(&*state.clock, &*state.entropy)
            ),
            tenant_id: tenant.clone(),
            device_id: device_id.to_owned(),
            action_type: CommandKind::DeviceInformation.as_str().to_owned(),
            parameters: "{}".to_owned(),
            encrypted_secret: None,
            requested_at: now,
            requested_by: None,
        })
        .await
        .map_err(|error| error.to_string())?;
    Ok(matches!(outcome, DeviceActionCreateOutcome::Created(_)))
}

/// What the certificate on an Apple MDM request establishes about its caller.
pub(super) enum MdmCaller {
    /// A certificate with no device record yet; only Authenticate may come from it.
    Enrolling {
        tenant: TenantId,
        certificate: AppleIssuedCertificateRecord,
    },
    /// A certificate bound to an enrolled device, whose UDID matches any UDID the request claims.
    Enrolled {
        tenant: TenantId,
        certificate: AppleIssuedCertificateRecord,
        device: Box<Device>,
        apple: Box<Apple>,
    },
}

impl MdmCaller {
    pub(super) fn tenant(&self) -> &TenantId {
        match self {
            Self::Enrolling { tenant, .. } | Self::Enrolled { tenant, .. } => tenant,
        }
    }

    pub(super) fn certificate(&self) -> &AppleIssuedCertificateRecord {
        match self {
            Self::Enrolling { certificate, .. } | Self::Enrolled { certificate, .. } => certificate,
        }
    }
}

impl MdmCaller {
    pub(super) fn claiming(self, claimed_udid: Option<&str>) -> Result<Self, Response<Body>> {
        if let Self::Enrolled { apple, .. } = &self
            && claimed_udid.is_some_and(|claimed| claimed != apple.udid.as_str())
        {
            return Err(problem(
                StatusCode::FORBIDDEN,
                "certificate-mismatch",
                "the certificate belongs to a different device",
            ));
        }
        Ok(self)
    }
}

pub(super) fn unknown_device() -> Response<Body> {
    problem(
        StatusCode::BAD_REQUEST,
        "unknown-device",
        "device is not enrolled",
    )
}

pub(super) async fn verify_mdm(
    state: &ApiState,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<MdmCaller, Response<Body>> {
    let Some(header) = headers.get("mdm-signature") else {
        return Err(problem(
            StatusCode::BAD_REQUEST,
            "missing-signature",
            "missing Mdm-Signature header",
        ));
    };
    let encoded = header.to_str().map_err(|_| {
        problem(
            StatusCode::BAD_REQUEST,
            "invalid-signature",
            "invalid Mdm-Signature header",
        )
    })?;
    let signature = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|_| {
            problem(
                StatusCode::BAD_REQUEST,
                "invalid-signature",
                "Mdm-Signature is not valid base64",
            )
        })?;
    let certificate = apple_certs::cms_verify_detached(&signature, body).map_err(|error| {
        problem(
            StatusCode::BAD_REQUEST,
            "invalid-signature",
            error.to_string(),
        )
    })?;
    let now = state.now();
    let issuance = state
        .depot
        .apple_certificate_find_by_serial(&certificate.serial())
        .await
        .map_err(|error| {
            problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal-error",
                error.to_string(),
            )
        })?
        .ok_or_else(|| {
            problem(
                StatusCode::BAD_REQUEST,
                "unknown-certificate",
                "certificate has no issuance record",
            )
        })?;
    state
        .apple_pki
        .verify_issued_certificate(&issuance.tenant_id, certificate.to_der(), now)
        .await
        .map_err(|error| {
            problem(
                StatusCode::BAD_REQUEST,
                "invalid-certificate",
                error.to_string(),
            )
        })?;
    let device = state
        .depot
        .device_by_certificate(&issuance.id)
        .await
        .map_err(|error| {
            problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal-error",
                error.to_string(),
            )
        })?;
    let Some(device) = device else {
        return Ok(MdmCaller::Enrolling {
            tenant: issuance.tenant_id.clone(),
            certificate: issuance,
        });
    };
    let Some(apple) = device.apple().cloned() else {
        return Err(internal_error("device is not an Apple device"));
    };
    Ok(MdmCaller::Enrolled {
        tenant: issuance.tenant_id.clone(),
        certificate: issuance,
        device: Box::new(device),
        apple: Box::new(apple),
    })
}

pub fn routes(state: Arc<ApiState>) -> Vec<ErasedEndpoint> {
    let enroll_profile =
        Endpoint::<Input<EnrollTenantPath>, ruse::Response<status::Code<200>, Body>>::get(
            "appleEnrollProfile",
            "/enroll/:tenant/apple/profile",
        )
        .annotate(OpenAPI::Exclude(true))
        .handle({
            let state = Arc::clone(&state);
            move |req| {
                let state = Arc::clone(&state);
                async move {
                    let uri = req.raw().uri.clone();
                    let headers = req.raw().headers.clone();
                    let response =
                        enroll_profile_response(&state, &req.path.tenant, &uri, &headers).await;
                    Ok::<_, ruse::Errors<()>>(Responses::raw(response))
                }
            }
        });
    let enroll_device = Endpoint::<
        Input<EnrollTenantPath, (), (), Body>,
        ruse::Response<status::Code<200>, Body>,
    >::post("appleEnrollDevice", "/mdm/apple/enroll/:tenant")
    .annotate(OpenAPI::Exclude(true))
    .handle({
        let state = Arc::clone(&state);
        move |req| {
            let state = Arc::clone(&state);
            async move {
                let query = req.raw().uri.query().map(str::to_owned);
                let body = req.payload.collect().await.unwrap_or_default();
                let response =
                    enroll_device_response(&state, &req.path.tenant, query.as_deref(), &body).await;
                Ok::<_, ruse::Errors<()>>(Responses::raw(response))
            }
        }
    });
    let scep_get =
        Endpoint::<Input<EnrollTenantPath>, ruse::Response<status::Code<200>, Body>>::get(
            "appleScepGet",
            "/mdm/apple/scep/:tenant",
        )
        .annotate(OpenAPI::Exclude(true))
        .handle({
            let state = Arc::clone(&state);
            move |req| {
                let state = Arc::clone(&state);
                async move {
                    let query = req.raw().uri.query().unwrap_or("");
                    let response = scep_response(&state, &req.path.tenant, query, &[]).await;
                    Ok::<_, ruse::Errors<()>>(Responses::raw(response))
                }
            }
        });
    let scep_post = Endpoint::<
        Input<EnrollTenantPath, (), (), Body>,
        ruse::Response<status::Code<200>, Body>,
    >::post("appleScepPost", "/mdm/apple/scep/:tenant")
    .annotate(OpenAPI::Exclude(true))
    .handle({
        let state = Arc::clone(&state);
        move |req| {
            let state = Arc::clone(&state);
            async move {
                let query = req.raw().uri.query().unwrap_or("").to_owned();
                let body = req.payload.collect().await.unwrap_or_default();
                let response = scep_response(&state, &req.path.tenant, &query, &body).await;
                Ok::<_, ruse::Errors<()>>(Responses::raw(response))
            }
        }
    });
    let mdm_get = Endpoint::<Input, ruse::Response<status::Code<200>, Body>>::get(
        "appleMdmGet",
        "/mdm/apple/mdm",
    )
    .annotate(OpenAPI::Exclude(true))
    .handle({
        let state = Arc::clone(&state);
        move |req| {
            let state = Arc::clone(&state);
            async move {
                let headers = req.raw().headers.clone();
                let response = mdm_response(Arc::clone(&state), &headers, &[]).await;
                Ok::<_, ruse::Errors<()>>(Responses::raw(response))
            }
        }
    });
    let mdm_post =
        Endpoint::<Input<(), (), (), Body>, ruse::Response<status::Code<200>, Body>>::post(
            "appleMdmPost",
            "/mdm/apple/mdm",
        )
        .annotate(OpenAPI::Exclude(true))
        .handle({
            let state = Arc::clone(&state);
            move |req| {
                let state = Arc::clone(&state);
                async move {
                    let headers = req.raw().headers.clone();
                    let body = req.payload.collect().await.unwrap_or_default();
                    let response = mdm_response(Arc::clone(&state), &headers, &body).await;
                    Ok::<_, ruse::Errors<()>>(Responses::raw(response))
                }
            }
        });
    let mdm_put =
        Endpoint::<Input<(), (), (), Body>, ruse::Response<status::Code<200>, Body>>::put(
            "appleMdmPut",
            "/mdm/apple/mdm",
        )
        .annotate(OpenAPI::Exclude(true))
        .handle({
            let state = Arc::clone(&state);
            move |req| {
                let state = Arc::clone(&state);
                async move {
                    let headers = req.raw().headers.clone();
                    let body = req.payload.collect().await.unwrap_or_default();
                    let response = mdm_response(Arc::clone(&state), &headers, &body).await;
                    Ok::<_, ruse::Errors<()>>(Responses::raw(response))
                }
            }
        });
    let asset = Endpoint::<Input<AssetPath>, ruse::Response<status::Code<200>, Body>>::get(
        "appleAsset",
        "/mdm/apple/assets/:policy",
    )
    .annotate(OpenAPI::Exclude(true))
    .handle({
        let state = Arc::clone(&state);
        move |req| {
            let state = Arc::clone(&state);
            async move {
                let headers = req.raw().headers.clone();
                let response = asset_response(&state, &headers, &req.path.policy).await;
                Ok::<_, ruse::Errors<()>>(Responses::raw(response))
            }
        }
    });
    vec![
        enroll_profile,
        enroll_device,
        scep_get,
        scep_post,
        mdm_get,
        mdm_post,
        mdm_put,
        asset,
    ]
}
