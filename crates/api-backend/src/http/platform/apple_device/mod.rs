//! Device-facing Apple MDM routes: enrollment, SCEP, check-in, DDM and assets.

use mttx_authz::Authority;
use std::future::Future;
use std::sync::Arc;

use android_dm_protocol::DeviceId;
use apple_dm_protocol::{
    BootstrapToken, CheckinRequest, Command, CommandCommand, DeclarationItemsResponse,
    EMPTY_DIGEST_CHALLENGE, EnrollmentProfileParams, ProfileServiceAttributes,
    ProfileServiceParams, SynchronizationTokens, TokensResponse, enrollment_profile_plist,
    profile_service_plist,
};
use base64::Engine as _;
use http::{HeaderMap, Response, StatusCode};
use mttx_api::DeviceActionType;
use mttx_authz::{
    Device as DevicePrincipal, DeviceProtocol, Grant, Granted, On, Tenant, TenantScoped,
};
use mttx_depot::device::DeviceGrant;
use mttx_depot::{
    Apple, AppleAuthenticateInput, AppleAuthenticateOutcome, AppleCertificateBinding,
    AppleIssuedCertificateRecord, AppleTokenUpdateInput, Device, DeviceActionCreateOutcome,
    NewAppleUserChannel, NewDeviceCommand,
};
use mttx_domain::audit::{AuditData, CheckinMessage, Outcome, RequestOrigin};
use mttx_domain::{
    CommandKind, DevicePlatform, TenantId, Timestamp, percent_decode, percent_encode,
};
use ruse::{Body, Endpoint, ErasedEndpoint, Input, PeerAddr, Responses, status};
use ruse_openapi::OpenAPI;
use serde::Deserialize;

use crate::crypto;
use crate::deploy::apple_deploy::{
    active_manifest_for_device, build_manifest, facts_from_status_items,
};
use crate::http::origin::client_origin;
use crate::http::sign_in::auth::{device_grant, new_event_id};
use crate::http_util::{build, problem_body};
use crate::jobs::apple_push;
use crate::state::ApiState;

mod enrollment;
mod mdm;
pub(crate) mod view;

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
pub(crate) async fn ensure_device_information_queued<R, P>(
    state: &ApiState,
    grant: &Grant<R, On<Device, Tenant>, P>,
    now: Timestamp,
) -> Result<bool, String> {
    let outcome = state
        .store
        .depot
        .device_command_queue(
            grant,
            NewDeviceCommand {
                id: state.new_id(),
                action_type: CommandKind::DeviceInformation,
                parameters: "{}".to_owned(),
                encrypted_secret: None,
                requested_at: now,
            },
        )
        .await
        .map_err(|error| error.to_string())?;
    Ok(matches!(outcome, DeviceActionCreateOutcome::Created(_)))
}

/// What the certificate on an Apple MDM request establishes about its caller.
pub(super) enum MdmCaller {
    /// A certificate with no device record yet. `device` is the ID a device created by this
    /// request would have; only Authenticate may enroll it.
    Enrolling {
        tenant: TenantId,
        certificate: AppleIssuedCertificateRecord,
        device: DeviceId,
        origin: Option<RequestOrigin>,
    },
    /// A certificate bound to an enrolled device, whose UDID matches any UDID the request claims.
    Enrolled {
        tenant: TenantId,
        certificate: AppleIssuedCertificateRecord,
        device: Box<Device>,
        apple: Box<Apple>,
        bound: Box<DeviceGrant>,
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

    fn device_id(&self) -> DeviceId {
        match self {
            Self::Enrolling { device, .. } => device.clone(),
            Self::Enrolled { device, .. } => device.id.clone(),
        }
    }

    fn origin(&self) -> Option<RequestOrigin> {
        match self {
            Self::Enrolling { origin, .. } => origin.clone(),
            Self::Enrolled { bound, .. } => bound.principal().origin.clone(),
        }
    }

    /// The unbound grant for this caller's device, which may not exist yet.
    pub(super) fn unbound(
        &self,
        authority: &Authority,
    ) -> Grant<DeviceProtocol, Tenant, DevicePrincipal> {
        device_grant(
            authority,
            self.device_id(),
            DevicePlatform::Apple,
            self.tenant().clone(),
            self.origin(),
        )
    }

    /// Whether the UDID a request claims is the device the certificate belongs to.
    pub(super) fn claims(&self, claimed_udid: Option<&str>) -> bool {
        match self {
            Self::Enrolled { apple, .. } => {
                claimed_udid.is_none_or(|claimed| claimed == apple.udid.as_str())
            }
            Self::Enrolling { .. } => true,
        }
    }
}

/// Appends a check-in to the audit log, for a check-in that changes no state. A check-in that
/// changes state records its event in the depot's transaction instead.
pub(super) async fn append_checkin<S: TenantScoped>(
    state: &ApiState,
    grant: &Grant<DeviceProtocol, S, DevicePrincipal>,
    message: CheckinMessage,
    outcome: Outcome,
) -> Result<(), Response<Body>> {
    let event = grant.audit_event(
        new_event_id(state),
        state.now(),
        outcome,
        AuditData::DeviceCheckin {
            device: grant.principal().device.clone(),
            platform: DevicePlatform::Apple,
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

/// Records a check-in that succeeded without changing state, then returns `response`.
pub(super) async fn checked_in<S: TenantScoped>(
    state: &ApiState,
    grant: &Grant<DeviceProtocol, S, DevicePrincipal>,
    message: CheckinMessage,
    response: Response<Body>,
) -> Response<Body> {
    answered(state, grant, message, Outcome::Success, response).await
}

/// Records a check-in with `outcome`, then returns `response`. If the event can't be recorded,
/// the request fails instead.
pub(super) async fn answered<S: TenantScoped>(
    state: &ApiState,
    grant: &Grant<DeviceProtocol, S, DevicePrincipal>,
    message: CheckinMessage,
    outcome: Outcome,
    response: Response<Body>,
) -> Response<Body> {
    match append_checkin(state, grant, message, outcome).await {
        Ok(()) => response,
        Err(error) => error,
    }
}

/// Records a check-in the device's request was refused for, as a failure, and answers with `status`.
pub(super) async fn refuse<S: TenantScoped>(
    state: &ApiState,
    grant: &Grant<DeviceProtocol, S, DevicePrincipal>,
    message: CheckinMessage,
    status: StatusCode,
    code: &str,
    detail: &str,
) -> Response<Body> {
    let outcome = Outcome::Failure {
        code: code.to_owned(),
        message: detail.to_owned(),
    };
    match append_checkin(state, grant, message, outcome).await {
        Ok(()) => problem(status, code, detail),
        Err(error) => error,
    }
}

/// Records a check-in the tenant's rules refused, and answers with `status`.
pub(super) async fn deny<S: TenantScoped>(
    state: &ApiState,
    grant: &Grant<DeviceProtocol, S, DevicePrincipal>,
    message: CheckinMessage,
    status: StatusCode,
    code: &str,
    detail: &str,
) -> Response<Body> {
    let outcome = Outcome::Denied {
        reason: detail.to_owned(),
    };
    match append_checkin(state, grant, message, outcome).await {
        Ok(()) => problem(status, code, detail),
        Err(error) => error,
    }
}

/// Records a check-in that failed inside the server, then answers with the internal error.
pub(super) async fn checkin_failed<S: TenantScoped>(
    state: &ApiState,
    grant: &Grant<DeviceProtocol, S, DevicePrincipal>,
    message: CheckinMessage,
    error: impl std::fmt::Display,
) -> Response<Body> {
    let outcome = Outcome::Failure {
        code: "internal-error".to_owned(),
        message: error.to_string(),
    };
    match append_checkin(state, grant, message, outcome).await {
        Ok(()) => internal_error(error),
        Err(response) => response,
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
    origin: Option<RequestOrigin>,
    authority: Authority,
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
        .store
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
        .secrets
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
        .store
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
            device: state.new_id(),
            origin,
        });
    };
    let Some(apple) = device.apple().cloned() else {
        return Err(internal_error("device is not an Apple device"));
    };
    let bound = device_grant(
        &authority,
        device.id.clone(),
        DevicePlatform::Apple,
        issuance.tenant_id.clone(),
        origin,
    )
    .bind(device.clone())
    .map_err(|_| internal_error("device is outside its certificate's tenant"))?;
    Ok(MdmCaller::Enrolled {
        tenant: issuance.tenant_id.clone(),
        certificate: issuance,
        device: Box::new(device),
        apple: Box::new(apple),
        bound: Box::new(bound),
    })
}

async fn mdm_with_body(
    state: Arc<ApiState>,
    req: ruse::Request<Input<(), (), (), Body>>,
    authority: Authority,
) -> Response<Body> {
    let peer = req.peer_addr().map(|PeerAddr(addr)| addr.ip());
    let headers = req.raw().headers.clone();
    let body = req.payload.collect().await.unwrap_or_default();
    mdm_response(state, &headers, &body, peer, authority.clone()).await
}

fn raw_route<I, F, Fut>(
    endpoint: Endpoint<I, ruse::Response<status::Code<200>, Body>>,
    state: &Arc<ApiState>,
    handler: F,
) -> ErasedEndpoint
where
    I: ruse::InputType + 'static,
    F: Fn(Arc<ApiState>, ruse::Request<I>) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Response<Body>> + Send + 'static,
{
    let state = Arc::clone(state);
    endpoint
        .annotate(OpenAPI::Exclude(true))
        .handle(move |req| {
            let response = handler(Arc::clone(&state), req);
            async move { Ok::<_, ruse::Errors<()>>(Responses::raw(response.await)) }
        })
}

pub fn routes(state: Arc<ApiState>, authority: Authority) -> Vec<ErasedEndpoint> {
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
    let mdm_get = raw_route(
        Endpoint::<Input, ruse::Response<status::Code<200>, Body>>::get(
            "appleMdmGet",
            "/mdm/apple/mdm",
        ),
        &state,
        {
            let authority = authority.clone();
            move |state: Arc<ApiState>, req: ruse::Request<Input>| {
                let authority = authority.clone();
                async move {
                    let peer = req.peer_addr().map(|PeerAddr(addr)| addr.ip());
                    let headers = req.raw().headers.clone();
                    mdm_response(state, &headers, &[], peer, authority).await
                }
            }
        },
    );
    let mdm_post = raw_route(
        Endpoint::<Input<(), (), (), Body>, ruse::Response<status::Code<200>, Body>>::post(
            "appleMdmPost",
            "/mdm/apple/mdm",
        ),
        &state,
        {
            let authority = authority.clone();
            move |state: Arc<ApiState>, req: ruse::Request<Input<(), (), (), Body>>| {
                mdm_with_body(state, req, authority.clone())
            }
        },
    );
    let mdm_put = raw_route(
        Endpoint::<Input<(), (), (), Body>, ruse::Response<status::Code<200>, Body>>::put(
            "appleMdmPut",
            "/mdm/apple/mdm",
        ),
        &state,
        {
            let authority = authority.clone();
            move |state: Arc<ApiState>, req: ruse::Request<Input<(), (), (), Body>>| {
                mdm_with_body(state, req, authority.clone())
            }
        },
    );
    let asset = Endpoint::<Input<AssetPath>, ruse::Response<status::Code<200>, Body>>::get(
        "appleAsset",
        "/mdm/apple/assets/:policy",
    )
    .annotate(OpenAPI::Exclude(true))
    .handle({
        let state = Arc::clone(&state);
        let authority = authority.clone();
        move |req| {
            let state = Arc::clone(&state);
            let authority = authority.clone();
            async move {
                let headers = req.raw().headers.clone();
                let response = asset_response(&state, &headers, &req.path.policy, authority).await;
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
