//! Request guards (parts 02 and 03): who a request is from, and what its
//! tenant lets them do.
//!
//! Every credential is checked here. Handlers receive a `Caller` or a
//! `TenantCaller` that only these layers construct.

use std::marker::PhantomData;
use std::sync::Arc;

use mttx_api::Problem;
use mttx_api::access::{
    Caller, DeploymentsApprove, PermissionMarker, Public, Session, TenantAdmin, TenantCaller,
    TenantPermission, TenantPermissionIncludingDeleted,
};
use mttx_config_schema::MATTRAX_PROVIDER;
use mttx_domain::{DeploymentVersion, Permission, PermissionSet, Tenant, TenantId};
use ruse::{Body, Errors, LayerRequest, Next, StatusCode};
use serde::Serialize;

use crate::access::{CompiledAccess, Origin, Who};
use crate::config_cache::CachedConfig;
use crate::http_util::build;
use crate::sessions;
use crate::state::ApiState;

/// The browser's session cookie.
pub const SESSION_COOKIE: &str = "__Host-mattrax_session";

pub fn bad_request<L: ruse::ResponseSet>(code: &str, detail: impl Into<String>) -> Errors<L> {
    problem(StatusCode::BAD_REQUEST, code, detail)
}

pub fn unauthorized_code<L: ruse::ResponseSet>(code: &str, detail: impl Into<String>) -> Errors<L> {
    problem(StatusCode::UNAUTHORIZED, code, detail)
}

pub fn internal_code<L: ruse::ResponseSet>(code: &str, detail: impl Into<String>) -> Errors<L> {
    problem(StatusCode::INTERNAL_SERVER_ERROR, code, detail)
}

pub fn forbidden<L: ruse::ResponseSet>(code: &str, detail: impl Into<String>) -> Errors<L> {
    problem(StatusCode::FORBIDDEN, code, detail)
}

pub fn not_found<L: ruse::ResponseSet>(code: &str, detail: impl Into<String>) -> Errors<L> {
    problem(StatusCode::NOT_FOUND, code, detail)
}

pub fn conflict<L: ruse::ResponseSet>(code: &str, detail: impl Into<String>) -> Errors<L> {
    problem(StatusCode::CONFLICT, code, detail)
}

pub fn gone<L: ruse::ResponseSet>(code: &str, detail: impl Into<String>) -> Errors<L> {
    problem(StatusCode::GONE, code, detail)
}

pub fn problem_with<L: ruse::ResponseSet>(problem: Problem, headers: &[(&str, &str)]) -> Errors<L> {
    let status = StatusCode::from_u16(problem.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let body = serde_json::to_vec(&problem).unwrap_or_else(|_| b"{}".to_vec());
    let headers = [&[("content-type", "application/problem+json")], headers].concat();
    Errors::raw(build(status, &headers, body))
}

pub fn problem<L: ruse::ResponseSet>(
    status: StatusCode,
    code: &str,
    detail: impl Into<String>,
) -> Errors<L> {
    problem_with(Problem::new(status, code, detail), &[])
}

/// A `401 session-expired` naming the tenant and provider the browser signs
/// in again through, when one can renew the session.
pub fn session_expired<L: ruse::ResponseSet>(
    detail: impl Into<String>,
    tenant: Option<TenantId>,
    provider: Option<String>,
) -> Errors<L> {
    problem_with(
        Problem::new(StatusCode::UNAUTHORIZED, "session-expired", detail)
            .with_sign_in(tenant, provider),
        &[],
    )
}

/// The `401 session-expired` for a caller a tenant's access rules no longer
/// accept, naming the tenant's provider that matches the session.
fn tenant_session_expired<L: ruse::ResponseSet>(context: &TenantContext, who: &Who) -> Errors<L> {
    let tenant = &context.tenant.id;
    let provider = who.session.as_ref().and_then(|_| {
        context
            .access
            .providers
            .iter()
            .find(|provider| !provider.token && provider.identity == who.identity.provider)
            .map(|provider| {
                if provider.id == MATTRAX_PROVIDER {
                    Origin::Mattrax
                } else {
                    Origin::Tenant(tenant.clone(), provider.id.clone())
                }
            })
    });
    session_expired(
        "this sign-in has expired for this tenant; sign in again",
        Some(tenant.clone()),
        provider.map(|origin| origin.to_string()),
    )
}

/// A 401 problem with a Bearer challenge.
pub fn unauthorized<L: ruse::ResponseSet>(detail: impl Into<String>) -> Errors<L> {
    problem_with(
        Problem::new(StatusCode::UNAUTHORIZED, "unauthorized", detail),
        &[("www-authenticate", "DPoP")],
    )
}

/// A 500 problem for an unexpected infrastructure error.
pub fn internal<L: ruse::ResponseSet>(error: impl std::fmt::Display) -> Errors<L> {
    problem(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal-error",
        error.to_string(),
    )
}

/// A 404 problem for a missing or inaccessible tenant.
pub fn tenant_not_found<L: ruse::ResponseSet>() -> Errors<L> {
    problem(
        StatusCode::NOT_FOUND,
        "tenant-not-found",
        "tenant not found",
    )
}

pub fn json_response<T: Serialize>(status: StatusCode, value: &T) -> http::Response<Body> {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    build(status, &[("content-type", "application/json")], body)
}

/// The value of an `Authorization: Bearer` header.
pub fn bearer(headers: &http::HeaderMap) -> Option<String> {
    let value = headers.get(http::header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.trim().split_once(' ')?;
    if scheme.eq_ignore_ascii_case("bearer") {
        let token = token.trim();
        (!token.is_empty()).then(|| token.to_owned())
    } else {
        None
    }
}

/// The value of a cookie, if the request has it.
pub fn cookie(headers: &http::HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(http::header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .find_map(|pair| {
            let (key, value) = pair.trim().split_once('=')?;
            (key == name).then(|| value.to_owned())
        })
}

/// Whether a request method changes state. Cookie-authenticated requests with
/// these methods must come from the server's own origin.
pub fn is_unsafe(method: &http::Method) -> bool {
    !matches!(
        *method,
        http::Method::GET | http::Method::HEAD | http::Method::OPTIONS
    )
}

/// How the request presented its credential, before it's checked.
#[derive(Debug)]
pub enum Presented {
    /// A browser cookie holding a session secret.
    Cookie(String),
    /// A DPoP-bound session secret and the thumbprint of its verified proof.
    Dpop { secret: String, jkt: String },
    /// A Mattrax SSO ID token bound to the thumbprint of its verified proof.
    MattraxToken { token: String, jkt: String },
    /// An OIDC bearer token, from a tenant's token provider.
    Bearer(String),
}

/// Reads and checks the request's credential shape: the DPoP proof, the
/// cookie's origin. Doesn't look the credential up.
pub fn present(
    state: &ApiState,
    headers: &http::HeaderMap,
    method: &http::Method,
    uri: &http::Uri,
) -> Result<Presented, Errors<()>> {
    if let Some(value) = headers.get(http::header::AUTHORIZATION) {
        let value = value
            .to_str()
            .map_err(|_| unauthorized("the Authorization header isn't text"))?;
        let (scheme, token) = value
            .trim()
            .split_once(' ')
            .ok_or_else(|| unauthorized("the Authorization header is malformed"))?;
        let token = token.trim();
        if scheme.eq_ignore_ascii_case("dpop") {
            let proof = headers
                .get("dpop")
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| unauthorized("a DPoP proof is required with a DPoP token"))?;
            let url = format!("{}{}", state.base_url().trim_end_matches('/'), uri.path());
            let verified =
                crate::dpop::verify(proof, method.as_str(), &url, Some(token), state.now())
                    .map_err(|error| unauthorized(error.to_string()))?;
            if token.contains('.') {
                return Ok(Presented::MattraxToken {
                    token: token.to_owned(),
                    jkt: verified.jkt,
                });
            }
            return Ok(Presented::Dpop {
                secret: token.to_owned(),
                jkt: verified.jkt,
            });
        }
        if scheme.eq_ignore_ascii_case("bearer") {
            return Ok(Presented::Bearer(token.to_owned()));
        }
        return Err(unauthorized("unsupported Authorization scheme"));
    }
    if let Some(secret) = cookie(headers, SESSION_COOKIE) {
        if is_unsafe(method) {
            let origin = headers
                .get(http::header::ORIGIN)
                .and_then(|value| value.to_str().ok());
            if origin != Some(state.base_url().trim_end_matches('/')) {
                return Err(forbidden(
                    "origin-mismatch",
                    "this request must come from the server's own origin",
                ));
            }
        }
        return Ok(Presented::Cookie(secret));
    }
    Err(unauthorized("sign in to continue"))
}

/// A checked caller: who it is and the session it came through, if any.
#[derive(Clone, Debug)]
pub struct Authenticated {
    pub who: Who,
}

impl Authenticated {
    /// The API's view of the caller.
    pub fn caller(&self) -> Caller {
        match self
            .who
            .session
            .as_ref()
            .and_then(|session| session.id.clone())
        {
            Some(session) => Caller::__from_session(self.who.identity.actor(), session),
            None => Caller::__from_bearer(self.who.identity.actor()),
        }
    }
}

/// A tenant's record and compiled access, for a request.
pub struct TenantContext {
    pub tenant: Tenant,
    pub access: Arc<CompiledAccess>,
    /// The active configuration and its secrets, if the tenant has a deployment.
    pub config: Option<Arc<CachedConfig>>,
}

impl ApiState {
    /// Checks the request's credential. Bearer tokens need the tenant they're
    /// presented to, so `tenant` is `None` only for session routes.
    pub async fn authenticate(
        &self,
        headers: &http::HeaderMap,
        method: &http::Method,
        uri: &http::Uri,
        tenant: Option<&TenantContext>,
    ) -> Result<Authenticated, Errors<()>> {
        let presented = present(self, headers, method, uri)?;
        let who = match presented {
            Presented::Cookie(secret) => sessions::authenticate(self, &secret, None).await?,
            Presented::Dpop { secret, jkt } => {
                sessions::authenticate(self, &secret, Some(&jkt)).await?
            }
            Presented::MattraxToken { token, jkt } => {
                sessions::mattrax_token(self, &token, &jkt).await?
            }
            Presented::Bearer(token) => {
                let context = tenant.ok_or_else(|| {
                    unauthorized("bearer tokens are only accepted by tenant routes")
                })?;
                sessions::bearer(self, context, &token).await?
            }
        };
        Ok(Authenticated { who })
    }

    /// The caller of a session route, as `SessionLayer` checked it.
    pub async fn who(&self, request: &http::request::Parts) -> Result<Who, Errors<()>> {
        Ok(self
            .authenticate(&request.headers, &request.method, &request.uri, None)
            .await?
            .who)
    }

    /// Loads a tenant and its active access rules. `include_deleted` finds
    /// deleted tenants too, for restore.
    pub async fn tenant_context(
        &self,
        tenant: &TenantId,
        include_deleted: bool,
    ) -> Result<TenantContext, Errors<()>> {
        let record = self
            .depot
            .tenant_get_any(tenant)
            .await
            .map_err(internal)?
            .ok_or_else(tenant_not_found)?;
        if record.deleted_at.is_some() && !include_deleted {
            return Err(tenant_not_found());
        }
        let (access, config) = match self
            .active_config_and_version(tenant)
            .await
            .map_err(internal)?
        {
            Some((config, _)) => {
                let access = self.cached_access(&config).await.map_err(|issues| {
                    internal_code(
                        "invalid-config",
                        format!("{} issue(s) in the active configuration", issues.len()),
                    )
                })?;
                (access, Some(config))
            }
            None => (Arc::new(self.no_access()), None),
        };
        Ok(TenantContext {
            tenant: record,
            access,
            config,
        })
    }
}

macro_rules! layer_struct {
    ($name:ident) => {
        pub struct $name {
            state: Arc<ApiState>,
        }

        impl $name {
            pub fn new(state: &Arc<ApiState>) -> Self {
                Self {
                    state: Arc::clone(state),
                }
            }
        }
    };
}

layer_struct!(SessionLayer);
layer_struct!(TenantAdminLayer);
/// Checks one named permission in the tenant from the path.
pub struct TenantPermissionLayer<P: PermissionMarker> {
    state: Arc<ApiState>,
    _permission: PhantomData<fn() -> P>,
}

impl<P: PermissionMarker> TenantPermissionLayer<P> {
    pub fn new(state: &Arc<ApiState>) -> Self {
        Self {
            state: Arc::clone(state),
            _permission: PhantomData,
        }
    }
}

/// Like [`TenantPermissionLayer`], and finds deleted tenants.
pub struct TenantPermissionIncludingDeletedLayer<P: PermissionMarker> {
    state: Arc<ApiState>,
    _permission: PhantomData<fn() -> P>,
}

impl<P: PermissionMarker> TenantPermissionIncludingDeletedLayer<P> {
    pub fn new(state: &Arc<ApiState>) -> Self {
        Self {
            state: Arc::clone(state),
            _permission: PhantomData,
        }
    }
}

/// Approving a deployment. The caller must hold `deployments:approve` now, and
/// must still be accepted and hold it under the configuration the approval
/// activates. Nothing overrides that, so an approval can't lock its approver out.
pub struct ApprovalLayer {
    state: Arc<ApiState>,
}

impl ApprovalLayer {
    pub fn new(state: &Arc<ApiState>) -> Self {
        Self {
            state: Arc::clone(state),
        }
    }
}

impl ruse::Layer for ApprovalLayer {
    type Middleware = TenantPermission<DeploymentsApprove>;

    async fn call(
        &self,
        request: LayerRequest,
        next: Next<TenantPermission<DeploymentsApprove>>,
    ) -> Result<http::Response<Body>, Errors<()>> {
        let tenant = tenant_from_path(&request)?;
        let (headers, method, uri) = parts(&request);
        let context = self.state.tenant_context(&tenant, false).await?;
        let authenticated = self
            .state
            .authenticate(&headers, &method, &uri, Some(&context))
            .await?;
        let who = &authenticated.who;
        let now = self.state.now();
        if !context.access.accepts(who, now) {
            return Err(tenant_session_expired(&context, who));
        }
        let permissions = context.access.permissions(who);
        if permissions.is_empty() {
            return Err(no_access(who));
        }
        if !permissions.contains(&Permission::DeploymentsApprove) {
            return Err(forbidden(
                "insufficient-permission",
                "this sign-in lacks the 'deployments:approve' permission in this tenant",
            ));
        }
        let raw_version = request.path_param("version").ok_or_else(|| {
            bad_request("invalid-version", "the version path parameter is missing")
        })?;
        let version: DeploymentVersion =
            raw_version
                .parse()
                .map_err(|error: mttx_domain::ParseError| {
                    bad_request("invalid-version", error.to_string())
                })?;
        let target = self
            .state
            .active_config(&tenant, version)
            .await
            .map_err(internal)?
            .ok_or_else(|| not_found("deployment-not-found", "deployment not found"))?;
        let target_access = self.state.cached_access(&target).await.map_err(|_| {
            internal_code(
                "invalid-config",
                "the deployment's configuration does not compile",
            )
        })?;
        if !target_access.accepts(who, now)
            || !target_access
                .permissions(who)
                .contains(&Permission::DeploymentsApprove)
        {
            return Err(conflict(
                "approver-locked-out",
                "this approval would remove your access to the tenant or your deployments:approve permission",
            ));
        }
        let caller = authenticated.caller();
        Ok(next
            .run(request, (TenantCaller::__new(caller, permissions),))
            .await)
    }
}

/// Endpoints anyone may call.
pub struct PublicLayer;

impl ruse::Layer for PublicLayer {
    type Middleware = Public;

    async fn call(
        &self,
        request: LayerRequest,
        next: Next<Public>,
    ) -> Result<http::Response<Body>, Errors<()>> {
        Ok(next.run(request, ()).await)
    }
}

impl ruse::Layer for SessionLayer {
    type Middleware = Session;

    async fn call(
        &self,
        request: LayerRequest,
        next: Next<Session>,
    ) -> Result<http::Response<Body>, Errors<()>> {
        let (headers, method, uri) = parts(&request);
        let authenticated = self
            .state
            .authenticate(&headers, &method, &uri, None)
            .await?;
        let caller = authenticated.caller();
        Ok(next.run(request, (caller,)).await)
    }
}

/// The request's headers, method and URI, copied out so no borrow of the request lives across an await.
fn parts(request: &LayerRequest) -> (http::HeaderMap, http::Method, http::Uri) {
    (
        request.headers().clone(),
        request.method().clone(),
        request.uri().clone(),
    )
}

fn tenant_from_path(request: &LayerRequest) -> Result<TenantId, Errors<()>> {
    let raw = request
        .path_param("tenant")
        .ok_or_else(|| bad_request("invalid-tenant", "the tenant path parameter is missing"))?;
    TenantId::parse(raw).map_err(|error| bad_request("invalid-tenant", error.to_string()))
}

/// No entry of the tenant's access matches the caller.
fn no_access(who: &Who) -> Errors<()> {
    if who.session.is_some() {
        forbidden("no-access", "this sign-in has no access to this tenant")
    } else {
        forbidden("not-allowed", "this token has no access to this tenant")
    }
}

/// Checks a request against one tenant: the credential, the tenant's rules
/// for it, and the permissions it holds there.
async fn tenant_caller(
    state: &ApiState,
    tenant: TenantId,
    (headers, method, uri): (http::HeaderMap, http::Method, http::Uri),
    include_deleted: bool,
) -> Result<(TenantCaller, PermissionSet), Errors<()>> {
    let context = state.tenant_context(&tenant, include_deleted).await?;
    let authenticated = state
        .authenticate(&headers, &method, &uri, Some(&context))
        .await?;
    let who = &authenticated.who;
    if !context.access.accepts(who, state.now()) {
        return Err(tenant_session_expired(&context, who));
    }
    let permissions = context.access.permissions(who);
    if permissions.is_empty() {
        return Err(no_access(who));
    }
    let caller = authenticated.caller();
    Ok((
        TenantCaller::__new(caller, permissions.clone()),
        permissions,
    ))
}

impl ruse::Layer for TenantAdminLayer {
    type Middleware = TenantAdmin;

    async fn call(
        &self,
        request: LayerRequest,
        next: Next<TenantAdmin>,
    ) -> Result<http::Response<Body>, Errors<()>> {
        let (caller, permissions) = tenant_caller(
            &self.state,
            tenant_from_path(&request)?,
            parts(&request),
            false,
        )
        .await?;
        if !permissions
            .iter()
            .any(|permission| *permission != Permission::DevicesSelfEnroll)
        {
            return Err(forbidden(
                "insufficient-permission",
                "this sign-in can only enroll its own devices in this tenant",
            ));
        }
        Ok(next.run(request, (caller,)).await)
    }
}

impl<P: PermissionMarker> ruse::Layer for TenantPermissionLayer<P> {
    type Middleware = TenantPermission<P>;

    async fn call(
        &self,
        request: LayerRequest,
        next: Next<TenantPermission<P>>,
    ) -> Result<http::Response<Body>, Errors<()>> {
        let (caller, permissions) = tenant_caller(
            &self.state,
            tenant_from_path(&request)?,
            parts(&request),
            false,
        )
        .await?;
        if !permissions.contains(&P::PERMISSION) {
            return Err(forbidden(
                "insufficient-permission",
                format!(
                    "this sign-in lacks the '{}' permission in this tenant",
                    P::PERMISSION.name()
                ),
            ));
        }
        Ok(next.run(request, (caller,)).await)
    }
}

impl<P: PermissionMarker> ruse::Layer for TenantPermissionIncludingDeletedLayer<P> {
    type Middleware = TenantPermissionIncludingDeleted<P>;

    async fn call(
        &self,
        request: LayerRequest,
        next: Next<TenantPermissionIncludingDeleted<P>>,
    ) -> Result<http::Response<Body>, Errors<()>> {
        let (caller, permissions) = tenant_caller(
            &self.state,
            tenant_from_path(&request)?,
            parts(&request),
            true,
        )
        .await?;
        if !permissions.contains(&P::PERMISSION) {
            return Err(forbidden(
                "insufficient-permission",
                format!(
                    "this sign-in lacks the '{}' permission in this tenant",
                    P::PERMISSION.name()
                ),
            ));
        }
        Ok(next.run(request, (caller,)).await)
    }
}

/// Helper to turn a list of config issues into a 422 problem.
pub fn invalid_config<L: ruse::ResponseSet>(issues: Vec<mttx_api::Issue>) -> Errors<L> {
    problem_with(
        Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid-config",
            "the configuration is invalid",
        )
        .with_issues(issues),
        &[],
    )
}
