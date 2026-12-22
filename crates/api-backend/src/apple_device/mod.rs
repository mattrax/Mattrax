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
    AppleAuthenticateInput, AppleAuthenticateOutcome, AppleCertificateBinding, AppleCommandRecord,
    AppleDeviceRecord, AppleDeviceState, AppleIssuedCertificateRecord, AppleTokenUpdateInput,
    NewAppleCommand, NewAppleScepChallenge, NewAppleUserChannel,
};
use mttx_domain::{SecretRef, TenantId, Timestamp, percent_decode, percent_encode};
use ruse::{Body, Endpoint, ErasedEndpoint, Input, Responses, status};
use serde::Deserialize;

use crate::apple_deploy::{
    active_manifest_for_device, asset_key, build_manifest, device_facts_from_auth,
    facts_from_record, facts_from_status_items, supervised_from_status_items,
};
use crate::apple_push;
use crate::crypto;
use crate::device_actions::{AppleCommandKind, action_from_record, pin_purpose};
use crate::http_util::{build, problem_body};
use crate::state::ApiState;

mod enrollment;
mod mdm;

use enrollment::*;
use mdm::*;

#[derive(Deserialize, specta::Type)]
pub(super) struct EnrollTokenPath {
    token: String,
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
    let commands = state
        .depot
        .apple_command_list(tenant, device_id)
        .await
        .map_err(|error| error.to_string())?;
    if commands.iter().any(|command| {
        AppleCommandKind::parse(&command.command_type) == Some(AppleCommandKind::DeviceInformation)
            && command.acknowledged_at.is_none()
    }) {
        return Ok(false);
    }
    state
        .depot
        .apple_command_queue(NewAppleCommand {
            id: format!("cmd_{}", ulid::Ulid::generate()),
            tenant_id: tenant.clone(),
            device_id: device_id.to_owned(),
            user_id: None,
            command_type: AppleCommandKind::DeviceInformation.as_str().to_owned(),
            payload: "{}".to_owned(),
            created_at: now,
        })
        .await
        .map_err(|error| error.to_string())?;
    Ok(true)
}

pub(super) fn html_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub(super) struct VerifiedMdm {
    tenant: TenantId,
    certificate: AppleIssuedCertificateRecord,
    /// The device this certificate authenticated, once it has.
    device: Option<AppleDeviceRecord>,
}

pub(super) async fn verify_mdm(
    state: &ApiState,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<VerifiedMdm, Response<Body>> {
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
        .apple_device_get_by_certificate(&issuance.id)
        .await
        .map_err(|error| {
            problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal-error",
                error.to_string(),
            )
        })?;
    Ok(VerifiedMdm {
        tenant: issuance.tenant_id.clone(),
        certificate: issuance,
        device,
    })
}

pub fn routes(state: Arc<ApiState>) -> Vec<ErasedEndpoint> {
    let enroll_page =
        Endpoint::<Input<EnrollTokenPath>, ruse::Response<status::Code<200>, Body>>::get(
            "appleEnrollPage",
            "/enroll/apple/:token",
        )
        .handle({
            let state = Arc::clone(&state);
            move |req| {
                let state = Arc::clone(&state);
                async move {
                    let response =
                        enroll_page_response(&state, &req.path.token, req.raw().uri.query()).await;
                    Ok::<_, ruse::Errors<()>>(Responses::raw(response))
                }
            }
        });
    let enroll_profile =
        Endpoint::<Input<EnrollTokenPath>, ruse::Response<status::Code<200>, Body>>::get(
            "appleEnrollProfile",
            "/enroll/apple/:token/profile",
        )
        .handle({
            let state = Arc::clone(&state);
            move |req| {
                let state = Arc::clone(&state);
                async move {
                    let response = enroll_profile_response(
                        &state,
                        &req.path.token,
                        req.raw().uri.query(),
                        &req.raw().headers,
                    )
                    .await;
                    Ok::<_, ruse::Errors<()>>(Responses::raw(response))
                }
            }
        });
    let enroll_device = Endpoint::<
        Input<EnrollTokenPath, (), (), Body>,
        ruse::Response<status::Code<200>, Body>,
    >::post("appleEnrollDevice", "/enroll/apple/:token/profile")
    .handle({
        let state = Arc::clone(&state);
        move |req| {
            let state = Arc::clone(&state);
            async move {
                let query = req.raw().uri.query().map(str::to_owned);
                let headers = req.raw().headers.clone();
                let body = req.payload.collect().await.unwrap_or_default();
                let response = enroll_device_response(
                    &state,
                    &req.path.token,
                    query.as_deref(),
                    &headers,
                    &body,
                )
                .await;
                Ok::<_, ruse::Errors<()>>(Responses::raw(response))
            }
        }
    });
    let scep_get =
        Endpoint::<Input<EnrollTokenPath>, ruse::Response<status::Code<200>, Body>>::get(
            "appleScepGet",
            "/mdm/apple/scep/:token",
        )
        .handle({
            let state = Arc::clone(&state);
            move |req| {
                let state = Arc::clone(&state);
                async move {
                    let query = req.raw().uri.query().unwrap_or("");
                    let response = scep_response(&state, &req.path.token, query, &[]).await;
                    Ok::<_, ruse::Errors<()>>(Responses::raw(response))
                }
            }
        });
    let scep_post = Endpoint::<
        Input<EnrollTokenPath, (), (), Body>,
        ruse::Response<status::Code<200>, Body>,
    >::post("appleScepPost", "/mdm/apple/scep/:token")
    .handle({
        let state = Arc::clone(&state);
        move |req| {
            let state = Arc::clone(&state);
            async move {
                let query = req.raw().uri.query().unwrap_or("").to_owned();
                let body = req.payload.collect().await.unwrap_or_default();
                let response = scep_response(&state, &req.path.token, &query, &body).await;
                Ok::<_, ruse::Errors<()>>(Responses::raw(response))
            }
        }
    });
    let mdm_get = Endpoint::<Input, ruse::Response<status::Code<200>, Body>>::get(
        "appleMdmGet",
        "/mdm/apple/mdm",
    )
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
        enroll_page,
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
