//! Request guards (parts 02 and 03): who a request is from, and what its
//! tenant lets them do.
//!
//! Every credential is checked here. Handlers receive a `Caller` or a `Grant`
//! that only these layers mint.

use std::marker::PhantomData;
use std::net::IpAddr;
use std::sync::Arc;

use mttx_api::Problem;
use mttx_api::access::{Admin, Caller, InDeletedTenant, InTenant, Public, Session};
use mttx_authz::{
    CallerIdentity, Denied, Grant, Identity, Requirement, TenantScoped, access_denied_event,
    audit_event,
};
use mttx_domain::audit::{
    AuditActor, AuditData, AuditEvent, Credential, Outcome, RequestOrigin, SessionHint,
};
use mttx_domain::{
    AuditEventId, DeviceId, DevicePlatform, Identifier, PermissionSet, Tenant, TenantId,
};
use ruse::{Body, Errors, LayerRequest, Next, PeerAddr, StatusCode};
use serde::Serialize;

use crate::access::CompiledAccess;
use crate::crypto;
use crate::http_util::build;
use crate::origin::client_origin;
use crate::sessions::{self, SignIn};
use crate::state::ApiState;

/// The reason a verified sign-in is refused when the tenant's access rules don't accept it.
pub const NOT_GRANTED: &str = "this sign-in isn't granted access to this tenant";

/// The browser's session cookie.
pub const SESSION_COOKIE: &str = "__Host-mattrax_session";

pub fn bad_request<L: ruse::ResponseSet>(code: &str, detail: impl Into<String>) -> Errors<L> {
    problem(StatusCode::BAD_REQUEST, code, detail)
}

pub fn unauthorized_code<L: ruse::ResponseSet>(code: &str, detail: impl Into<String>) -> Errors<L> {
    problem(StatusCode::UNAUTHORIZED, code, detail)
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
fn tenant_session_expired<L: ruse::ResponseSet>(
    context: &TenantContext,
    caller: &Caller,
) -> Errors<L> {
    problem_with(tenant_session_expired_problem(context, caller), &[])
}

fn tenant_session_expired_problem(context: &TenantContext, caller: &Caller) -> Problem {
    let tenant = &context.tenant.id;
    let provider = caller.session().and_then(|_| {
        context
            .access
            .providers
            .iter()
            .find(|provider| {
                provider
                    .sign_in()
                    .is_some_and(|runtime| runtime.identity == caller.actor().provider)
            })
            .map(|provider| provider.id().to_owned())
    });
    Problem::new(
        StatusCode::UNAUTHORIZED,
        "session-expired",
        "this sign-in has expired for this tenant; sign in again",
    )
    .with_sign_in(Some(tenant.clone()), provider)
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

impl Presented {
    /// The credential the request presented, as the audit trail names it.
    pub fn credential(&self) -> Credential {
        match self {
            Self::Cookie(_) => Credential::Cookie,
            Self::Dpop { .. } => Credential::Dpop,
            Self::MattraxToken { .. } => Credential::MattraxToken,
            Self::Bearer(_) => Credential::Bearer,
        }
    }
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

/// A tenant's record and compiled access, for a request.
pub struct TenantContext {
    pub tenant: Tenant,
    pub access: Arc<CompiledAccess>,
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
    ) -> Result<Caller, Errors<()>> {
        self.authenticate_as(headers, method, uri, tenant)
            .await
            .map(|(caller, _)| caller)
    }

    /// Like `authenticate`, and also says how the credential was presented.
    pub async fn authenticate_as(
        &self,
        headers: &http::HeaderMap,
        method: &http::Method,
        uri: &http::Uri,
        tenant: Option<&TenantContext>,
    ) -> Result<(Caller, Credential), Errors<()>> {
        let presented = present(self, headers, method, uri)?;
        let credential = presented.credential();
        let caller = match presented {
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
        Ok((caller, credential))
    }

    /// Loads a tenant and its active access rules. `include_deleted` finds
    /// deleted tenants too, for restore.
    pub async fn tenant_context(
        &self,
        tenant: &TenantId,
        include_deleted: bool,
    ) -> Result<TenantContext, Errors<()>> {
        self.load_tenant(tenant, include_deleted)
            .await
            .map_err(|problem| problem_with(*problem, &[]))
    }

    /// The same load as `tenant_context`, as the problem a stream ends with when it fails.
    pub async fn load_tenant(
        &self,
        tenant: &TenantId,
        include_deleted: bool,
    ) -> Result<TenantContext, Box<Problem>> {
        let record = self
            .depot
            .tenant_record(tenant)
            .await
            .map_err(internal_problem)?
            .map(|record| record.tenant)
            .ok_or_else(tenant_not_found_problem)?;
        if record.deleted_at.is_some() && !include_deleted {
            return Err(tenant_not_found_problem().into());
        }
        let access = match self
            .active_config_and_version(tenant)
            .await
            .map_err(internal_problem)?
        {
            Some((config, _)) => self.cached_access(&config).await.map_err(|issues| {
                internal_problem(format!(
                    "{} issue(s) in the active configuration",
                    issues.len()
                ))
            })?,
            None => Arc::new(self.no_access()),
        };
        Ok(TenantContext {
            tenant: record,
            access,
        })
    }
}

pub fn internal_problem(error: impl std::fmt::Display) -> Problem {
    Problem::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal-error",
        error.to_string(),
    )
}

fn tenant_not_found_problem() -> Problem {
    Problem::new(
        StatusCode::NOT_FOUND,
        "tenant-not-found",
        "tenant not found",
    )
}

/// The session secret a request presented, which a stream re-checks on each poll. `None` for a
/// Mattrax ID token or a bearer token, which carry no session.
pub fn session_secret(headers: &http::HeaderMap) -> Option<String> {
    let Some(value) = headers.get(http::header::AUTHORIZATION) else {
        return cookie(headers, SESSION_COOKIE);
    };
    let (scheme, token) = value.to_str().ok()?.trim().split_once(' ')?;
    let token = token.trim();
    (scheme.eq_ignore_ascii_case("dpop") && !token.contains('.')).then(|| token.to_owned())
}

/// Signed-in sessions and tokens, without a tenant.
pub struct SessionLayer {
    state: Arc<ApiState>,
}

impl SessionLayer {
    pub fn new(state: &Arc<ApiState>) -> Self {
        Self {
            state: Arc::clone(state),
        }
    }
}

/// The parts of a request that authentication and origin read, copied out so no
/// borrow of the request lives across an await.
struct Incoming {
    headers: http::HeaderMap,
    method: http::Method,
    uri: http::Uri,
    peer: Option<IpAddr>,
}

impl Incoming {
    fn of(request: &LayerRequest) -> Self {
        Self {
            headers: request.headers().clone(),
            method: request.method().clone(),
            uri: request.uri().clone(),
            peer: request.peer_addr().map(|PeerAddr(addr)| addr.ip()),
        }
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
        let incoming = Incoming::of(&request);
        let caller = self
            .state
            .authenticate(&incoming.headers, &incoming.method, &incoming.uri, None)
            .await?;
        Ok(next.run(request, (caller,)).await)
    }
}

fn tenant_from_path(request: &LayerRequest) -> Result<TenantId, Errors<()>> {
    let raw = request
        .path_param("tenant")
        .ok_or_else(|| bad_request("invalid-tenant", "the tenant path parameter is missing"))?;
    TenantId::parse(raw).map_err(|error| bad_request("invalid-tenant", error.to_string()))
}

/// No entry of the tenant's access matches the caller.
fn no_access(session: bool) -> Errors<()> {
    problem_with(no_access_problem(session), &[])
}

fn no_access_problem(session: bool) -> Problem {
    if session {
        Problem::new(
            StatusCode::FORBIDDEN,
            "no-access",
            "this sign-in has no access to this tenant",
        )
    } else {
        Problem::new(
            StatusCode::FORBIDDEN,
            "not-allowed",
            "this token has no access to this tenant",
        )
    }
}

/// A request the tenant's rules admit: the identity it presented, and the
/// permissions it holds in the tenant.
struct Admitted {
    identity: Identity,
    permissions: PermissionSet,
}

/// Checks a request's credential against one tenant and its access rules. A caller the
/// rules no longer accept gets a 401 `session-expired`, which is not an access denial, so
/// it records nothing. `include_deleted` finds a soft-deleted tenant too, for restore.
async fn admit_tenant(
    state: &ApiState,
    tenant: &TenantId,
    incoming: &Incoming,
    include_deleted: bool,
) -> Result<Admitted, Errors<()>> {
    let context = state.tenant_context(tenant, include_deleted).await?;
    let (caller, credential) = state
        .authenticate_as(
            &incoming.headers,
            &incoming.method,
            &incoming.uri,
            Some(&context),
        )
        .await?;
    if !context.access.accepts(&caller, state.now()) {
        return Err(tenant_session_expired(&context, &caller));
    }
    let permissions = context.access.permissions(&caller);
    let origin = client_origin(incoming.peer, &incoming.headers, &state.origin);
    let identity = Identity::new(
        caller.identity().clone(),
        credential,
        caller.session().cloned(),
        origin,
    )
    .with_expiry(caller.expires_at());
    Ok(Admitted {
        identity,
        permissions,
    })
}

/// Mints the grant for an admitted request, or refuses it. A grant records the session's
/// first use in the tenant. A refusal records `auth.access_denied` in the tenant before the
/// 403 is sent: if that record can't be written, the request fails with a 500 instead.
async fn mint_grant<R, S>(
    state: &ApiState,
    admitted: Admitted,
    tenant: &TenantId,
    path: &str,
    mint: impl FnOnce(Identity, &PermissionSet) -> Result<Grant<R, S>, Denied>,
) -> Result<Grant<R, S>, Errors<()>>
where
    R: Requirement,
    S: TenantScoped,
{
    let Admitted {
        identity,
        permissions,
    } = admitted;
    match mint(identity.clone(), &permissions) {
        Ok(grant) => {
            record_first_use(state, &grant).await?;
            Ok(grant)
        }
        Err(refusal) => {
            let event = access_denied_event(
                &identity,
                tenant.clone(),
                new_event_id(state),
                state.now(),
                &refusal,
                path,
            );
            state.depot.audit_append(&event).await.map_err(internal)?;
            if permissions.is_empty() {
                Err(no_access(identity.session().is_some()))
            } else {
                Err(denied(&refusal))
            }
        }
    }
}

/// Checks a tenant route's requirement against a live tenant, and provides the grant for it.
pub struct TenantLayer<R: Requirement> {
    state: Arc<ApiState>,
    _requirement: PhantomData<fn() -> R>,
}

impl<R: Requirement> TenantLayer<R> {
    pub fn new(state: &Arc<ApiState>) -> Self {
        Self {
            state: Arc::clone(state),
            _requirement: PhantomData,
        }
    }
}

/// Checks a restore route's requirement against a soft-deleted tenant, and
/// provides the grant for it.
pub struct DeletedTenantLayer<R: Requirement> {
    state: Arc<ApiState>,
    _requirement: PhantomData<fn() -> R>,
}

impl<R: Requirement> DeletedTenantLayer<R> {
    pub fn new(state: &Arc<ApiState>) -> Self {
        Self {
            state: Arc::clone(state),
            _requirement: PhantomData,
        }
    }
}

impl<R: Requirement> ruse::Layer for TenantLayer<R> {
    type Middleware = InTenant<R>;

    async fn call(
        &self,
        request: LayerRequest,
        next: Next<InTenant<R>>,
    ) -> Result<http::Response<Body>, Errors<()>> {
        let tenant = tenant_from_path(&request)?;
        let incoming = Incoming::of(&request);
        let admitted = admit_tenant(&self.state, &tenant, &incoming, false).await?;
        let grant = mint_grant(
            &self.state,
            admitted,
            &tenant,
            incoming.uri.path(),
            |identity, permissions| {
                self.state
                    .authority
                    .tenant::<R>(identity, tenant.clone(), permissions)
            },
        )
        .await?;
        Ok(next.run(request, (grant,)).await)
    }
}

impl<R: Requirement> ruse::Layer for DeletedTenantLayer<R> {
    type Middleware = InDeletedTenant<R>;

    async fn call(
        &self,
        request: LayerRequest,
        next: Next<InDeletedTenant<R>>,
    ) -> Result<http::Response<Body>, Errors<()>> {
        let tenant = tenant_from_path(&request)?;
        let incoming = Incoming::of(&request);
        let admitted = admit_tenant(&self.state, &tenant, &incoming, true).await?;
        let grant = mint_grant(
            &self.state,
            admitted,
            &tenant,
            incoming.uri.path(),
            |identity, permissions| {
                self.state
                    .authority
                    .deleted_tenant::<R>(identity, tenant.clone(), permissions)
            },
        )
        .await?;
        Ok(next.run(request, (grant,)).await)
    }
}

/// The problem for a requirement the caller doesn't meet.
fn denied(reason: &Denied) -> Errors<()> {
    forbidden("insufficient-permission", denial_detail(reason))
}

/// A new audit event identifier, from the server's clock and entropy.
pub fn new_event_id(state: &ApiState) -> AuditEventId {
    AuditEventId::generate(&*state.clock, &*state.entropy)
}

/// The grant a device holds once it has authenticated over a device protocol: the device itself,
/// in its tenant.
pub type DeviceGrant = Grant<mttx_authz::DeviceProtocol, mttx_authz::Tenant, mttx_authz::Device>;

/// Mints the grant for a device that authenticated in `tenant`. The device's authentication is the
/// requirement, so nothing is checked here.
pub fn device_grant(
    state: &ApiState,
    device: DeviceId,
    platform: DevicePlatform,
    tenant: TenantId,
    origin: Option<RequestOrigin>,
) -> DeviceGrant {
    state.authority.device(
        mttx_authz::Device {
            device,
            platform,
            origin,
        },
        tenant,
    )
}

/// Records `auth.session_used` the first time a grant's session (or, for a sessionless
/// identity, its provider and subject) is used in the grant's tenant. The marker and the
/// event commit together, and later uses record nothing.
async fn record_first_use<R, S>(state: &ApiState, grant: &Grant<R, S>) -> Result<(), Errors<()>>
where
    S: TenantScoped,
{
    let event = audit_event(
        grant,
        new_event_id(state),
        state.now(),
        Outcome::Success,
        AuditData::AuthSessionUsed {},
    );
    state
        .depot
        .audit_session_first_use(&first_use_hint(grant.principal()), &event)
        .await
        .map_err(internal)?;
    Ok(())
}

/// The hint that marks an identity's first use in a tenant: its session's hint, or for an
/// identity with no session (a Mattrax ID token or a bearer token), a hash of its provider
/// and subject.
fn first_use_hint(identity: &Identity) -> SessionHint {
    identity.session_hint().unwrap_or_else(|| {
        let actor = identity.actor();
        SessionHint::from_session_hash(&hex::encode(crypto::hash_secret(&format!(
            "{}\n{}",
            actor.provider, actor.subject
        ))))
    })
}

/// Appends an event to `tenant`'s log, stamped with the server's clock. The caller records it
/// before the change it describes, so a failed record stops the change.
pub async fn record(
    state: &ApiState,
    tenant: TenantId,
    actor: AuditActor,
    origin: Option<RequestOrigin>,
    outcome: Outcome,
    data: AuditData,
) -> Result<(), Errors<()>> {
    let event = AuditEvent::new(
        new_event_id(state),
        tenant,
        state.now(),
        actor,
        origin,
        outcome,
        data,
    );
    state.depot.audit_append(&event).await.map_err(internal)
}

/// Records that a sign-in succeeded. The caller names the tenant the sign-in is for: a tenant
/// provider's sign-in, or a Mattrax SSO sign-in into a tenant. A sign-in with no tenant is only traced.
pub async fn record_signed_in(
    state: &ApiState,
    tenant: Option<&TenantId>,
    sign_in: &SignIn,
    origin: Option<RequestOrigin>,
) -> Result<(), Errors<()>> {
    let Some(tenant) = tenant else {
        tracing::info!(
            provider = sign_in.origin.provider_id(),
            "sign-in not attached to a tenant"
        );
        return Ok(());
    };
    let actor = AuditActor::identity(&sign_in.identity.actor, Credential::Cookie, None);
    let data = AuditData::AuthSignedIn {
        provider: sign_in.origin.provider_id().to_owned(),
    };
    record(state, tenant.clone(), actor, origin, Outcome::Success, data).await
}

/// Records that a verified sign-in was refused by `tenant`'s access rules. The caller names the
/// tenant it refused the identity for, which is the tenant even when the sign-in came through
/// Mattrax SSO.
pub async fn record_sign_in_refused(
    state: &ApiState,
    tenant: &TenantId,
    sign_in: &SignIn,
    origin: Option<RequestOrigin>,
    reason: &str,
) -> Result<(), Errors<()>> {
    let actor = AuditActor::identity(&sign_in.identity.actor, Credential::Cookie, None);
    let data = AuditData::AuthSignInFailed {
        provider: sign_in.origin.provider_id().to_owned(),
        reason: reason.to_owned(),
    };
    let outcome = Outcome::Denied {
        reason: reason.to_owned(),
    };
    record(state, tenant.clone(), actor, origin, outcome, data).await
}

/// Why a requirement isn't met, in the words the API has always used. Administrator
/// is the only requirement whose alternatives leave out `devices:self-enroll`, so its
/// denial gets the self-enrollment message. Any other denial names the permission it
/// lacks.
fn denial_detail(reason: &Denied) -> String {
    if reason.any_of().contains(&Admin::describe()) {
        return "this sign-in can only enroll its own devices in this tenant".to_owned();
    }
    let lacking = reason.missing().first().copied().or_else(|| {
        reason
            .any_of()
            .first()
            .and_then(|alternatives| alternatives.first().copied())
    });
    format!(
        "this sign-in lacks the '{}' permission in this tenant",
        lacking.unwrap_or_default()
    )
}

/// The caller a grant's principal is, for the access rules that take one.
pub fn caller_of<R, S>(grant: &Grant<R, S>) -> Caller {
    caller_of_identity(grant.principal())
}

fn caller_of_identity(identity: &Identity) -> Caller {
    Caller::__new(
        CallerIdentity {
            actor: identity.actor().clone(),
            claims: identity.claims().clone(),
        },
        identity.session().cloned(),
    )
}

/// Checks, on each poll of a stream, that the caller still holds `R` in `tenant`: the tenant is live, the
/// session the stream opened with is still signed in, and the tenant's rules as they stand now admit the
/// caller with `R`. Mints the grant when they do. A refusal is recorded as `auth.access_denied`, as a
/// request's is, and the returned problem is what the stream ends with.
///
/// A stream doesn't verify its credential again. A DPoP proof is only fresh for a short time, so a stream
/// that lives longer would be refused; the session record is checked instead.
pub async fn stream_access<R: Requirement>(
    state: &ApiState,
    tenant: &TenantId,
    identity: &Identity,
    secret: Option<&str>,
    path: &str,
) -> Result<Grant<R>, Box<Problem>> {
    if identity.is_expired_at(state.now()) {
        return Err(Problem::new(
            StatusCode::UNAUTHORIZED,
            "token-expired",
            "this token has expired",
        )
        .into());
    }
    let context = state.load_tenant(tenant, false).await?;
    if let Some(secret) = secret
        && !sessions::is_signed_in(state, secret)
            .await
            .map_err(internal_problem)?
    {
        return Err(Problem::new(
            StatusCode::UNAUTHORIZED,
            "session-revoked",
            "this session has ended; sign in again",
        )
        .into());
    }
    let caller = caller_of_identity(identity);
    if !context.access.accepts(&caller, state.now()) {
        return Err(tenant_session_expired_problem(&context, &caller).into());
    }
    let permissions = context.access.permissions(&caller);
    match state
        .authority
        .tenant::<R>(identity.clone(), tenant.clone(), &permissions)
    {
        Ok(grant) => Ok(grant),
        Err(refusal) => {
            let event = access_denied_event(
                identity,
                tenant.clone(),
                new_event_id(state),
                state.now(),
                &refusal,
                path,
            );
            state
                .depot
                .audit_append(&event)
                .await
                .map_err(internal_problem)?;
            if permissions.is_empty() {
                Err(no_access_problem(identity.session().is_some()).into())
            } else {
                Err(Problem::new(
                    StatusCode::FORBIDDEN,
                    "insufficient-permission",
                    denial_detail(&refusal),
                )
                .into())
            }
        }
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

#[cfg(test)]
mod tests {
    use mttx_authz::{Enroll, Held, SecretsRead};
    use mttx_domain::PermissionSet;

    use super::*;

    #[test]
    fn denials_keep_the_details_the_api_has_always_given() {
        let held = PermissionSet::default();
        assert_eq!(
            denial_detail(&<Admin as Requirement>::check(&Held(&held)).expect_err("denied")),
            "this sign-in can only enroll its own devices in this tenant"
        );
        assert_eq!(
            denial_detail(&<Enroll as Requirement>::check(&Held(&held)).expect_err("denied")),
            "this sign-in lacks the 'devices:self-enroll' permission in this tenant"
        );
        assert_eq!(
            denial_detail(&<SecretsRead as Requirement>::check(&Held(&held)).expect_err("denied")),
            "this sign-in lacks the 'secrets:read' permission in this tenant"
        );
    }
}
