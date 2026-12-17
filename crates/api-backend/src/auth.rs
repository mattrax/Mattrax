//! Authentication helpers and problem responses shared by handlers.

use mttx_api::{Issue, Problem};
use mttx_config::ResolvedConfig;
use mttx_domain::{Actor, Email, SessionId, TenantId, TokenId, TokenInfo};
use ruse::Errors;
use ruse::{Body, StatusCode};
use serde::Serialize;

use crate::crypto::{self, TokenPrefix};
use crate::oidc;
use crate::state::{ApiState, config_key};

/// The parsed result of account authentication.
#[derive(Clone, Debug)]
pub struct AccountCaller {
    pub email: Email,
    pub token: TokenInfo,
    pub session: Option<SessionId>,
}

/// Who is calling a tenant-scoped endpoint.
#[derive(Clone, Debug)]
pub enum TenantCaller {
    Account(AccountCaller),
    Github(Actor),
}

impl TenantCaller {
    pub fn actor(&self) -> Actor {
        match self {
            Self::Account(caller) => Actor::Account {
                email: caller.email.clone(),
            },
            Self::Github(actor) => actor.clone(),
        }
    }

    /// Whether this caller is a signed-in account (allowed to approve/promote).
    pub fn is_account(&self) -> bool {
        matches!(self, Self::Account(_))
    }
}

/// Build a raw problem error response.
pub fn problem_with(problem: Problem, headers: &[(&str, &str)]) -> Errors<()> {
    let status =
        StatusCode::from_u16(problem.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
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
pub fn problem(status: StatusCode, code: &str, detail: impl Into<String>) -> Errors<()> {
    problem_with(Problem::new(status, code, detail), &[])
}

/// A 401 problem with the WWW-Authenticate Bearer header.
pub fn unauthorized(detail: impl Into<String>) -> Errors<()> {
    problem_with(
        Problem::new(StatusCode::UNAUTHORIZED, "unauthorized", detail),
        &[("www-authenticate", "Bearer")],
    )
}

/// A 500 problem for an unexpected infrastructure error.
pub fn internal(error: impl std::fmt::Display) -> Errors<()> {
    problem(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal-error",
        error.to_string(),
    )
}

/// A 403 problem for an action that needs a signed-in account.
pub fn account_required() -> Errors<()> {
    problem(
        StatusCode::FORBIDDEN,
        "account-required",
        "this action requires a signed-in account token",
    )
}

/// A 404 problem for a missing or inaccessible tenant.
pub fn tenant_not_found() -> Errors<()> {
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

impl ApiState {
    /// Authenticate an account token (access or personal).
    pub async fn authenticate_account(
        &self,
        headers: &http::HeaderMap,
    ) -> Result<AccountCaller, Errors<()>> {
        let token = bearer(headers).ok_or_else(|| unauthorized("missing bearer token"))?;
        let Some(parsed) = crypto::parse_token(&token) else {
            return Err(unauthorized("invalid bearer token"));
        };
        if parsed.kind == TokenPrefix::Refresh {
            return Err(unauthorized("refresh tokens are not accepted here"));
        }
        let hash = crypto::hash_secret(&parsed.secret);
        let caller = self
            .depot
            .token_authenticate(&parsed.id, &hash)
            .await
            .map_err(internal)?
            .ok_or_else(|| unauthorized("invalid or expired token"))?;

        // Access tokens name a session, personal tokens do not.
        match (parsed.kind, caller.session) {
            (TokenPrefix::Access, Some(session)) => {
                let info = self.token_info(&parsed.id).await;
                Ok(AccountCaller {
                    email: caller.email,
                    token: info,
                    session: Some(session),
                })
            }
            (TokenPrefix::Personal, None) => {
                let info = self.token_info(&parsed.id).await;
                Ok(AccountCaller {
                    email: caller.email,
                    token: info,
                    session: None,
                })
            }
            (TokenPrefix::Refresh, _) => Err(unauthorized("refresh tokens are not accepted here")),
            _ => Err(unauthorized("invalid token kind")),
        }
    }

    async fn token_info(&self, id: &TokenId) -> TokenInfo {
        self.depot
            .token_get(id)
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| TokenInfo {
                id: id.clone(),
                kind: mttx_domain::TokenKind::Personal,
                name: None,
                expires_at: mttx_domain::Timestamp::now(),
                last_used_at: None,
            })
    }

    /// Authenticate a request to a tenant-scoped route.
    pub async fn authenticate_tenant(
        &self,
        headers: &http::HeaderMap,
        tenant: &TenantId,
    ) -> Result<TenantCaller, Errors<()>> {
        let token = bearer(headers).ok_or_else(|| unauthorized("missing bearer token"))?;

        if token.starts_with("mttx_") {
            let Some(parsed) = crypto::parse_token(&token) else {
                return Err(unauthorized("invalid bearer token"));
            };
            if parsed.kind == TokenPrefix::Refresh {
                return Err(unauthorized("refresh tokens are not accepted here"));
            }
            let hash = crypto::hash_secret(&parsed.secret);
            let caller = self
                .depot
                .token_authenticate(&parsed.id, &hash)
                .await
                .map_err(internal)?
                .ok_or_else(|| unauthorized("invalid or expired token"))?;
            match (parsed.kind, &caller.session) {
                (TokenPrefix::Access, Some(_)) | (TokenPrefix::Personal, None) => {}
                _ => return Err(unauthorized("invalid token kind")),
            }
            let Some(_tenant) = self
                .depot
                .tenant_get_for(&caller.email, tenant)
                .await
                .map_err(internal)?
            else {
                return Err(tenant_not_found());
            };
            let info = self.token_info(&parsed.id).await;
            Ok(TenantCaller::Account(AccountCaller {
                email: caller.email,
                token: info,
                session: caller.session,
            }))
        } else {
            let public_url = self.public_url.as_deref().ok_or_else(|| {
                problem(
                    StatusCode::FORBIDDEN,
                    "github-not-allowed",
                    "GitHub OIDC is not configured for this server",
                )
            })?;
            let actor = self.oidc.verify(&token, public_url).await.map_err(|_| {
                problem(
                    StatusCode::FORBIDDEN,
                    "github-not-allowed",
                    "GitHub OIDC token is not allowed for this tenant",
                )
            })?;

            let tenant_record = self
                .depot
                .tenant_get(tenant)
                .await
                .map_err(internal)?
                .ok_or_else(tenant_not_found)?;
            let Some(active) = tenant_record.active_deployment else {
                return Err(problem(
                    StatusCode::FORBIDDEN,
                    "github-not-allowed",
                    "tenant has no active deployment with CI rules",
                ));
            };
            let config = self
                .active_config(tenant, active)
                .await
                .map_err(internal)?
                .ok_or_else(|| {
                    problem(
                        StatusCode::FORBIDDEN,
                        "github-not-allowed",
                        "tenant active configuration could not be loaded",
                    )
                })?;
            if oidc::github_allowed(&actor, &config) {
                Ok(TenantCaller::Github(actor))
            } else {
                Err(problem(
                    StatusCode::FORBIDDEN,
                    "github-not-allowed",
                    "GitHub OIDC token is not allowed for this tenant",
                ))
            }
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

/// Helper to turn a list of config issues into a 422 problem.
pub fn invalid_config(issues: Vec<Issue>) -> Errors<()> {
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
