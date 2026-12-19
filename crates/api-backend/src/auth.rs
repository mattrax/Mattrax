//! Authentication helpers, access guards and problem responses shared by handlers.
#![allow(clippy::disallowed_methods)]

use std::marker::PhantomData;
use std::sync::Arc;

use mttx_api::{
    ALL_SCOPES, AccountCaller, AccountScope, AdminOrScope, AdminOrScopeCaller, DeploymentsApprove,
    DeploymentsPromote, Issue, Problem, Public, Registration, Scope, TenantCaller, TenantScope,
    TenantsWrite, normalize_granted_scopes,
};
use mttx_config_schema::ResolvedConfig;
use mttx_domain::{Email, SessionId, TenantId, TokenId, TokenInfo};
use ruse::{Body, Errors, LayerRequest, Next, StatusCode};
use serde::Serialize;

use crate::crypto::{self, TokenPrefix};
use crate::oidc;
use crate::state::{ApiState, config_key};

pub(crate) fn client_ip(headers: &http::HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("unknown")
        .to_owned()
}

pub(crate) fn percent_encode(input: &str) -> String {
    let mut out = String::new();
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

pub(crate) fn append_query(url: &str, params: &[(&str, &str)]) -> String {
    let mut out = url.to_owned();
    let mut first = !url.contains('?');
    for (key, value) in params {
        out.push(if first { '?' } else { '&' });
        first = false;
        out.push_str(&percent_encode(key));
        out.push('=');
        out.push_str(&percent_encode(value));
    }
    out
}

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

pub fn rate_limited<L: ruse::ResponseSet>(detail: &str, retry: &str) -> Errors<L> {
    problem_with(
        Problem::new(StatusCode::TOO_MANY_REQUESTS, "too-many-requests", detail),
        &[("retry-after", retry)],
    )
}

pub fn rate_limited_exhausted<L: ruse::ResponseSet>(detail: &str, retry: &str) -> Errors<L> {
    problem_with(
        Problem::new(StatusCode::TOO_MANY_REQUESTS, "too-many-requests", detail)
            .with_attempts_left(0),
        &[("retry-after", retry)],
    )
}

/// Build a raw problem error response.
pub fn problem_with<L: ruse::ResponseSet>(problem: Problem, headers: &[(&str, &str)]) -> Errors<L> {
    let status = StatusCode::from_u16(problem.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let body = serde_json::to_vec(&problem).unwrap_or_else(|_| b"{}".to_vec());
    let mut builder = http::Response::builder()
        .status(status)
        .header(http::header::CONTENT_TYPE, "application/problem+json");
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let response = builder
        .body(Body::from(body))
        .unwrap_or_else(|_| http::Response::new(Body::empty()));
    Errors::raw(response)
}

/// Build a problem error response.
pub fn problem<L: ruse::ResponseSet>(
    status: StatusCode,
    code: &str,
    detail: impl Into<String>,
) -> Errors<L> {
    problem_with(Problem::new(status, code, detail), &[])
}

/// A 401 problem with the WWW-Authenticate Bearer header.
pub fn unauthorized<L: ruse::ResponseSet>(detail: impl Into<String>) -> Errors<L> {
    problem_with(
        Problem::new(StatusCode::UNAUTHORIZED, "unauthorized", detail),
        &[("www-authenticate", "Bearer")],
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

pub fn unauthorized_protected<L: ruse::ResponseSet>(
    detail: impl Into<String>,
    state: &ApiState,
    headers: &http::HeaderMap,
) -> Errors<L> {
    let resource = format!(
        "{}/.well-known/oauth-protected-resource",
        state.base_url(headers).trim_end_matches('/')
    );
    let challenge = format!("Bearer resource_metadata=\"{resource}\"");
    problem_with(
        Problem::new(StatusCode::UNAUTHORIZED, "unauthorized", detail),
        &[("www-authenticate", challenge.as_str())],
    )
}

/// A 403 problem for an action that needs a signed-in account.
pub fn account_required<L: ruse::ResponseSet>() -> Errors<L> {
    problem(
        StatusCode::FORBIDDEN,
        "account-required",
        "this action requires a signed-in account token",
    )
}

pub fn insufficient_scope<L: ruse::ResponseSet>(required: &str) -> Errors<L> {
    problem_with(
        Problem::new(
            StatusCode::FORBIDDEN,
            "insufficient-scope",
            format!("this caller does not have the '{required}' scope"),
        ),
        &[("www-authenticate", "Bearer")],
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

/// Build a raw JSON response with any status.
pub fn json_response<T: Serialize>(status: StatusCode, value: &T) -> http::Response<Body> {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    http::Response::builder()
        .status(status)
        .header(http::header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))
        .unwrap_or_else(|_| http::Response::new(Body::empty()))
}

/// Extract a bearer token from Authorization headers.
pub fn bearer(headers: &http::HeaderMap) -> Option<String> {
    let value = headers.get(http::header::AUTHORIZATION)?.to_str().ok()?;
    let rest = value.trim();
    let (scheme, token) = rest.split_once(char::is_whitespace)?;
    if scheme.eq_ignore_ascii_case("bearer") {
        let token = token.trim();
        (!token.is_empty()).then(|| token.to_owned())
    } else {
        None
    }
}

pub fn account_role_allows(_email: &Email, scope: &str) -> bool {
    ALL_SCOPES.iter().any(|candidate| candidate.name == scope)
}

pub fn github_role_allows(scope: &str) -> bool {
    scope != DeploymentsApprove::NAME
        && scope != DeploymentsPromote::NAME
        && scope != TenantsWrite::NAME
}

fn token_allows(scopes: &[String], scope: &str) -> bool {
    scopes.iter().any(|candidate| candidate == scope)
}

impl ApiState {
    async fn token_info(&self, id: &TokenId) -> TokenInfo {
        self.depot
            .token_get(id)
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| TokenInfo {
                id: id.clone(),
                expires_at: mttx_domain::Timestamp::now(),
                last_used_at: None,
            })
    }

    async fn bearer_account(
        &self,
        headers: &http::HeaderMap,
    ) -> Result<
        (
            Email,
            TokenInfo,
            Option<SessionId>,
            Vec<String>,
            Option<String>,
        ),
        Errors<()>,
    > {
        let token = bearer(headers)
            .ok_or_else(|| unauthorized_protected("missing bearer token", self, headers))?;
        let Some(parsed) = crypto::parse_token(&token) else {
            return Err(unauthorized_protected(
                "invalid bearer token",
                self,
                headers,
            ));
        };
        if parsed.kind == TokenPrefix::Refresh {
            return Err(unauthorized_protected(
                "refresh tokens are not accepted here",
                self,
                headers,
            ));
        }
        let hash = crypto::hash_secret(&parsed.secret);
        let caller = self
            .depot
            .token_authenticate(&parsed.id, &hash)
            .await
            .map_err(internal)?
            .ok_or_else(|| unauthorized_protected("invalid or expired token", self, headers))?;
        let session = caller.session;
        let info = self.token_info(&parsed.id).await;
        let idp = self.session_idp(Some(&session)).await;
        Ok((
            caller.email,
            info,
            Some(session),
            normalize_granted_scopes(caller.scopes),
            idp,
        ))
    }

    pub(crate) async fn session_idp(&self, session_id: Option<&SessionId>) -> Option<String> {
        let session_id = session_id?;
        self.depot
            .session_get(session_id)
            .await
            .ok()
            .flatten()
            .and_then(|session| session.idp)
    }

    pub async fn authenticate_account_scoped<S: Scope>(
        &self,
        headers: &http::HeaderMap,
    ) -> Result<AccountCaller<S>, Errors<()>> {
        let (email, token, session, scopes, _idp) = self.bearer_account(headers).await?;
        if !account_role_allows(&email, S::NAME) || !token_allows(&scopes, S::NAME) {
            return Err(insufficient_scope(S::NAME));
        }
        Ok(AccountCaller::__from_auth(email, token, session))
    }

    pub async fn authenticate_tenant_scoped<S: Scope>(
        &self,
        headers: &http::HeaderMap,
        tenant: &TenantId,
    ) -> Result<TenantCaller<S>, Errors<()>> {
        let token = bearer(headers)
            .ok_or_else(|| unauthorized_protected("missing bearer token", self, headers))?;

        if token.starts_with("mttx_") {
            let (email, info, session, scopes, idp) = self.bearer_account(headers).await?;
            let Some(_tenant) = self
                .depot
                .tenant_get_for(&email, tenant)
                .await
                .map_err(internal)?
            else {
                return Err(tenant_not_found());
            };
            if let Some(idp) = idp.as_deref()
                && !crate::sso::idp_allowed_for_tenant(self, tenant, idp).await
            {
                return Err(tenant_not_found());
            }
            if !account_role_allows(&email, S::NAME) || !token_allows(&scopes, S::NAME) {
                return Err(insufficient_scope(S::NAME));
            }
            Ok(TenantCaller::__from_account(email, info, session))
        } else {
            let public_url = self.public_url.as_deref().ok_or_else(|| {
                forbidden(
                    "github-not-allowed",
                    "GitHub OIDC is not configured for this server",
                )
            })?;
            // A token that does not verify is not a credential at all, so it
            // gets the same 401 as an unknown access token. 403 is reserved
            // for verified GitHub tokens the tenant does not allow.
            let actor = self
                .oidc
                .verify(&token, public_url)
                .await
                .map_err(|_| unauthorized_protected("invalid bearer token", self, headers))?;

            let tenant_record = self
                .depot
                .tenant_get(tenant)
                .await
                .map_err(internal)?
                .ok_or_else(tenant_not_found)?;
            let Some(active) = tenant_record.active_deployment else {
                return Err(forbidden(
                    "github-not-allowed",
                    "tenant has no active deployment with CI rules",
                ));
            };
            let config = self
                .active_config(tenant, active)
                .await
                .map_err(internal)?
                .ok_or_else(|| {
                    forbidden(
                        "github-not-allowed",
                        "tenant active configuration could not be loaded",
                    )
                })?;
            if !oidc::github_allowed(&actor, &config) {
                return Err(forbidden(
                    "github-not-allowed",
                    "GitHub OIDC token is not allowed for this tenant",
                ));
            }
            if !github_role_allows(S::NAME) {
                return Err(insufficient_scope(S::NAME));
            }
            Ok(TenantCaller::__from_github(actor))
        }
    }

    /// Load the resolved configuration of a deployment.
    pub async fn active_config(
        &self,
        tenant: &TenantId,
        version: mttx_domain::DeploymentVersion,
    ) -> Result<Option<ResolvedConfig>, String> {
        let Some(sha) = self
            .depot
            .deployment_config(tenant, version)
            .await
            .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        let key = config_key(tenant, &sha);
        let Some(bytes) = self
            .storage
            .get(&key)
            .await
            .map_err(|error| error.to_string())?
        else {
            return Ok(None);
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| format!("stored config is invalid JSON: {error}"))
    }

    /// Load the active deployment's configuration and version.
    pub async fn active_config_and_version(
        &self,
        tenant: &TenantId,
    ) -> Result<Option<(ResolvedConfig, mttx_domain::DeploymentVersion)>, String> {
        let Some(record) = self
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
        let Some(config) = self.active_config(tenant, version).await? else {
            return Ok(None);
        };
        Ok(Some((config, version)))
    }

    /// Check an admin bearer token in constant time.
    pub async fn authenticate_admin(&self, headers: &http::HeaderMap) -> Result<(), Errors<()>> {
        let expected = self.admin_token.as_deref().ok_or_else(|| {
            problem(
                StatusCode::FORBIDDEN,
                "registration-disabled",
                "this server does not accept admin tenant creation tokens",
            )
        })?;
        let token = bearer(headers).ok_or_else(|| unauthorized("missing bearer token"))?;
        let left = token.as_bytes();
        let right = expected.as_bytes();
        let mut diff = left.len() ^ right.len();
        let max = left.len().max(right.len());
        for i in 0..max {
            let a = left.get(i).copied().unwrap_or(0);
            let b = right.get(i).copied().unwrap_or(0);
            diff |= usize::from(a ^ b);
        }
        if diff == 0 {
            Ok(())
        } else {
            Err(unauthorized("invalid admin token"))
        }
    }
}

#[derive(Clone, Copy, Debug)]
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

macro_rules! scope_layer {
    ($name:ident) => {
        pub struct $name<S: Scope> {
            state: Arc<ApiState>,
            _scope: PhantomData<fn() -> S>,
        }

        impl<S: Scope> $name<S> {
            pub fn new(state: &Arc<ApiState>) -> Self {
                Self {
                    state: Arc::clone(state),
                    _scope: PhantomData,
                }
            }
        }
    };
}

scope_layer!(TenantScopeLayer);
scope_layer!(AccountScopeLayer);
scope_layer!(AdminOrScopeLayer);

impl<S: Scope> ruse::Layer for TenantScopeLayer<S> {
    type Middleware = TenantScope<S>;

    async fn call(
        &self,
        request: LayerRequest,
        next: Next<TenantScope<S>>,
    ) -> Result<http::Response<Body>, Errors<()>> {
        let raw = request.path_param("tenant").ok_or_else(|| {
            problem(
                StatusCode::BAD_REQUEST,
                "invalid-tenant",
                "tenant path parameter is missing",
            )
        })?;
        let tenant = TenantId::parse(raw).map_err(|error| {
            problem(StatusCode::BAD_REQUEST, "invalid-tenant", error.to_string())
        })?;
        let caller = self
            .state
            .authenticate_tenant_scoped::<S>(request.headers(), &tenant)
            .await?;
        Ok(next.run(request, (caller,)).await)
    }
}

impl<S: Scope> ruse::Layer for AccountScopeLayer<S> {
    type Middleware = AccountScope<S>;

    async fn call(
        &self,
        request: LayerRequest,
        next: Next<AccountScope<S>>,
    ) -> Result<http::Response<Body>, Errors<()>> {
        let caller = self
            .state
            .authenticate_account_scoped::<S>(request.headers())
            .await?;
        Ok(next.run(request, (caller,)).await)
    }
}

impl<S: Scope> ruse::Layer for AdminOrScopeLayer<S> {
    type Middleware = AdminOrScope<S>;

    async fn call(
        &self,
        request: LayerRequest,
        next: Next<AdminOrScope<S>>,
    ) -> Result<http::Response<Body>, Errors<()>> {
        let caller = match self.state.registration {
            Registration::Admin => {
                self.state.authenticate_admin(request.headers()).await?;
                AdminOrScopeCaller::__admin()
            }
            Registration::Open => {
                let account = self
                    .state
                    .authenticate_account_scoped::<S>(request.headers())
                    .await?;
                AdminOrScopeCaller::__account(account)
            }
            Registration::Disabled => AdminOrScopeCaller::__admin(),
        };
        Ok(next.run(request, (caller,)).await)
    }
}

/// Helper to turn a list of config issues into a 422 problem.
pub fn invalid_config<L: ruse::ResponseSet>(issues: Vec<Issue>) -> Errors<L> {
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
