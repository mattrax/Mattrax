//! Authorization-server UI API: browser sessions, email codes and consent.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_api::{
    AuthDecision, AuthRequestContext, AuthRequestDecisionResponse, AuthRequestKind, AuthUi,
    BrowserSessionInfo, DECIDE_AUTH_UI_REQUEST, DELETE_AUTH_UI_SESSION, DecisionStatus,
    GET_AUTH_UI_REQUEST, GET_AUTH_UI_SESSION, Problem, START_AUTH_UI_EMAIL, ScopeInfo,
    StartLoginResponse, VERIFY_AUTH_UI_EMAIL, normalize_granted_scopes, scope_def,
};
use mttx_depot::{LoginVerify, NewLogin, NewSession, SessionRecord};
use mttx_domain::{Email, LoginId, OAuthRequestRecord, SessionId, SessionKind, SessionPrincipal};
use ruse::{Errors, Group, Handled, ResponseExt, Responses, SameSite, StatusCode};
use ruse_openapi::OpenAPI;

use crate::auth::{
    append_query, conflict, forbidden, gone, internal, not_found, problem, problem_with,
    unauthorized_code,
};
use crate::crypto;
use crate::http_util::OrInternal as _;
use crate::oauth::{ClientSnapshot, display_user_code};
use crate::state::ApiState;

const SESSION_COOKIE: &str = "mttx_session";
const CSRF_COOKIE: &str = "mttx_csrf";
const SESSION_DAYS: i64 = 30;

pub fn auth_ui(state: Arc<ApiState>) -> Group<AuthUi> {
    Group::<AuthUi>::new()
        // Internal to the first-party sign-in screens, not part of the public API.
        .annotate_endpoints(OpenAPI::Exclude(true))
        .annotate(OpenAPI::Description(
            "Endpoints used by the sign-in and consent screens. They authenticate with a browser session cookie.",
        ))
        .with(get_session(Arc::clone(&state)))
        .with(delete_session(Arc::clone(&state)))
        .with(email_start(Arc::clone(&state)))
        .with(email_verify(Arc::clone(&state)))
        .with(get_request(Arc::clone(&state)))
        .with(decide_request(state))
}

pub(crate) fn cookie_value(headers: &http::HeaderMap, name: &str) -> Option<String> {
    for header in headers.get_all(http::header::COOKIE) {
        let Ok(text) = header.to_str() else {
            continue;
        };
        for pair in text.split(';') {
            let pair = pair.trim();
            if let Some((key, value)) = pair.split_once('=')
                && key.trim() == name
            {
                return Some(value.trim().to_owned());
            }
        }
    }
    None
}

fn csrf_token(state: &ApiState, headers: &http::HeaderMap) -> String {
    cookie_value(headers, CSRF_COOKIE)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| crypto::generate_secret(&*state.entropy))
}

/// A secure, site-wide, `SameSite=Lax` cookie.
fn auth_cookie(name: &str, value: &str, http_only: bool, max_age: Duration) -> ruse::Cookie {
    ruse::Cookie::new(name, value)
        .path("/")
        .http_only(http_only)
        .secure(true)
        .same_site(SameSite::Lax)
        .max_age(max_age)
}

const COOKIE_MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

fn csrf_cookie(token: &str) -> ruse::Cookie {
    auth_cookie(CSRF_COOKIE, token, false, COOKIE_MAX_AGE)
}

pub(crate) fn session_cookie(id: &SessionId) -> ruse::Cookie {
    auth_cookie(SESSION_COOKIE, id.as_str(), true, COOKIE_MAX_AGE)
}

fn clear_session_cookie() -> ruse::Cookie {
    auth_cookie(SESSION_COOKIE, "", true, Duration::ZERO)
}

pub(crate) fn verify_csrf<L: ruse::ResponseSet>(
    headers: &http::HeaderMap,
) -> Result<String, Errors<L>> {
    let Some(cookie) = cookie_value(headers, CSRF_COOKIE) else {
        return Err(forbidden("csrf-failed", "missing CSRF cookie"));
    };
    let Some(header) = headers
        .get("x-csrf-token")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Err(forbidden("csrf-failed", "missing CSRF token header"));
    };
    if !crypto::constant_time_eq(cookie.as_bytes(), header.as_bytes()) {
        return Err(forbidden("csrf-failed", "CSRF token does not match"));
    }
    Ok(cookie)
}

async fn load_browser_session(
    state: &ApiState,
    headers: &http::HeaderMap,
    account_only: bool,
) -> Result<Option<SessionRecord>, String> {
    let Some(raw) = cookie_value(headers, SESSION_COOKIE) else {
        return Ok(None);
    };
    // A cookie that is not a session id (stale or tampered) means signed out.
    let Ok(id) = SessionId::parse(&raw) else {
        return Ok(None);
    };
    let Some(session) = state
        .depot
        .session_get(&id)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    if session.kind != SessionKind::Browser
        || session.revoked_at.is_some()
        || session.expires_at <= state.now()
        || (account_only && session.principal != SessionPrincipal::Account)
    {
        return Ok(None);
    }
    Ok(Some(session))
}

async fn current_browser_session(
    state: &ApiState,
    headers: &http::HeaderMap,
) -> Result<Option<SessionRecord>, String> {
    load_browser_session(state, headers, true).await
}

pub(crate) async fn browser_session_any(
    state: &ApiState,
    headers: &http::HeaderMap,
) -> Result<Option<SessionRecord>, String> {
    load_browser_session(state, headers, false).await
}

pub(crate) async fn create_browser_session_with(
    state: &ApiState,
    email: &Email,
    principal: SessionPrincipal,
    idp: Option<String>,
) -> Result<SessionRecord, Errors<()>> {
    let now = state.now();
    let session_id = state.new_id::<SessionId>();
    let expires_at = now.add_days(SESSION_DAYS);
    state
        .depot
        .session_create(NewSession {
            email: email.clone(),
            session_id: session_id.clone(),
            kind: SessionKind::Browser,
            principal,
            client_id: "mttx-web".to_owned(),
            scopes: String::new(),
            idp: idp.clone(),
            refresh_id: None,
            refresh_secret_sha256: None,
            access_id: None,
            access_secret_sha256: None,
            created_at: now,
            session_expires_at: expires_at,
            access_expires_at: None,
        })
        .await
        .or_internal()?;
    Ok(SessionRecord {
        id: session_id,
        email: email.clone(),
        kind: SessionKind::Browser,
        principal,
        client_id: "mttx-web".to_owned(),
        scopes: String::new(),
        idp,
        created_at: now,
        expires_at,
        revoked_at: None,
    })
}

async fn require_session<S: ruse::ResponseSet>(
    state: &ApiState,
    headers: &http::HeaderMap,
) -> Result<SessionRecord, Errors<S>> {
    match current_browser_session(state, headers).await {
        Ok(Some(session)) => Ok(session),
        Ok(None) => Err(unauthorized_code(
            "not-signed-in",
            "a browser session is required",
        )),
        Err(error) => Err(internal(error)),
    }
}

fn get_session(state: Arc<ApiState>) -> Handled<AuthUi> {
    GET_AUTH_UI_SESSION.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            let csrf = csrf_token(&state, &headers);
            let session = current_browser_session(&state, &headers)
                .await
                .or_internal()?;
            let info = BrowserSessionInfo {
                account: session.as_ref().map(|session| mttx_domain::Account {
                    email: session.email.clone(),
                }),
                expires_at: session.as_ref().map(|session| session.expires_at),
                csrf_token: csrf.clone(),
            };
            Ok::<_, Errors<()>>(Responses::new(info).set_cookie(csrf_cookie(&csrf)))
        }
    })
}

fn delete_session(state: Arc<ApiState>) -> Handled<AuthUi> {
    DELETE_AUTH_UI_SESSION.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            verify_csrf::<()>(&headers)?;
            if let Ok(Some(session)) = current_browser_session(&state, &headers).await {
                let _ = state
                    .depot
                    .session_revoke_by_id(&session.id, state.now())
                    .await;
            }
            Ok::<_, Errors<()>>(Responses::new(()).set_cookie(clear_session_cookie()))
        }
    })
}

fn email_start(state: Arc<ApiState>) -> Handled<AuthUi> {
    START_AUTH_UI_EMAIL.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            verify_csrf::<()>(&headers)?;
            let email = req.payload.email.clone();
            let Some(route) = crate::mail::route::login_code_route(&state, &email)
                .await
                .or_internal()?
            else {
                return Err(forbidden(
                    "email-login-disabled",
                    "email sign-in is disabled on this server",
                ));
            };
            let login_id = state.new_id::<LoginId>();
            let code = crypto::generate_login_code(&*state.entropy);
            let now = state.now();
            let expires_at = now.add_minutes(10);
            let code_hmac = state.crypto.login_code_hmac(&login_id, &code);
            state
                .depot
                .login_create(NewLogin {
                    id: login_id.clone(),
                    email: email.clone(),
                    code_hmac,
                    created_at: now,
                    expires_at,
                })
                .await
                .or_internal()?;
            crate::mail::route::send_login_code(&state, route, &email, &code)
                .await
                .map_err(|error| {
                    problem(StatusCode::SERVICE_UNAVAILABLE, "email-send-failed", error)
                })?;
            let login_id_response = login_id.clone();
            Ok::<_, Errors<()>>(Responses::new(StartLoginResponse {
                login_id: login_id_response,
                expires_at,
            }))
        }
    })
}

fn email_verify(state: Arc<ApiState>) -> Handled<AuthUi> {
    VERIFY_AUTH_UI_EMAIL.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            verify_csrf::<()>(&headers)?;
            let login_id = req.payload.login_id.clone();
            let code = req.payload.code.trim().to_owned();
            let hmac = state.crypto.login_code_hmac(&login_id, &code);
            match state
                .depot
                .login_verify(&login_id, &hmac)
                .await
                .or_internal()?
            {
                LoginVerify::Verified { email } => {
                    let session = create_browser_session_with(
                        &state,
                        &email,
                        SessionPrincipal::Account,
                        None,
                    )
                    .await?;
                    let csrf = csrf_token(&state, &headers);
                    let info = BrowserSessionInfo {
                        account: Some(mttx_domain::Account {
                            email: session.email.clone(),
                        }),
                        expires_at: Some(session.expires_at),
                        csrf_token: csrf.clone(),
                    };
                    Ok::<_, Errors<()>>(
                        Responses::new(info)
                            .set_cookie(session_cookie(&session.id))
                            .set_cookie(csrf_cookie(&csrf)),
                    )
                }
                LoginVerify::WrongCode { attempts_left } => Err(problem_with(
                    Problem::new(
                        StatusCode::UNAUTHORIZED,
                        "wrong-code",
                        "the sign-in code is incorrect",
                    )
                    .with_attempts_left(attempts_left),
                    &[],
                )),
                LoginVerify::Gone => Err(gone(
                    "login-gone",
                    "this sign-in attempt has expired or been used",
                )),
            }
        }
    })
}

async fn find_request(
    state: &ApiState,
    id: &str,
) -> Result<Option<OAuthRequestRecord>, Errors<()>> {
    if id.starts_with("oar_") {
        state.depot.oauth_request_get(id).await.or_internal()
    } else {
        let normalized = crate::oauth::normalize_user_code(id);
        state
            .depot
            .oauth_request_find_by_user_code(&normalized)
            .await
            .or_internal()
    }
}

/// Load an authorization request that can still be decided, by its `oar_`
/// id or a device's user code. User codes are short enough to guess, so
/// lookups by code are rate limited and an unknown code is reported the
/// same way as one that expired or was already used.
async fn load_pending_request(
    state: &ApiState,
    id: &str,
) -> Result<OAuthRequestRecord, Errors<()>> {
    let by_user_code = !id.starts_with("oar_");
    let not_found = || not_found("request-not-found", "authorization request not found");
    let Some(request) = find_request(state, id).await? else {
        return Err(not_found());
    };
    if !request.status.can_be_approved() || request.expires_at <= state.now() {
        if by_user_code {
            return Err(not_found());
        }
        return Err(gone(
            "request-expired",
            "this authorization request has expired or was already handled",
        ));
    }
    Ok(request)
}

fn get_request(state: Arc<ApiState>) -> Handled<AuthUi> {
    GET_AUTH_UI_REQUEST.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            let request = load_pending_request(&state, &req.path.id).await?;
            let snapshot: ClientSnapshot = serde_json::from_str(&request.client_snapshot)
                .unwrap_or(ClientSnapshot {
                    client_id: request.client_id.clone(),
                    client_name: "OAuth client".to_owned(),
                    logo_uri: None,
                    redirect_uris: Vec::new(),
                });
            let scopes = normalize_granted_scopes(request.scope_list())
                .into_iter()
                .map(|name| ScopeInfo {
                    description: scope_def(&name)
                        .map(|scope| scope.description.to_owned())
                        .unwrap_or_else(|| name.clone()),
                    name,
                })
                .collect();
            let session = current_browser_session(&state, &headers)
                .await
                .or_internal()?;
            let context = AuthRequestContext {
                id: request.id.clone(),
                kind: if request.device_code_hash.is_some() {
                    AuthRequestKind::Device
                } else {
                    AuthRequestKind::Consent
                },
                client_id: snapshot.client_id.clone(),
                client_name: snapshot.client_name.clone(),
                logo_uri: snapshot.logo_uri.clone(),
                client_source: request.client_source,
                redirect_uri: request.redirect_uri.clone(),
                scopes,
                state: request.state.clone(),
                user_code: request.user_code.as_deref().map(display_user_code),
                expires_at: request.expires_at,
                signed_in: session.map(|session| mttx_domain::Account {
                    email: session.email,
                }),
            };
            Ok(Responses::new(context))
        }
    })
}

fn decide_request(state: Arc<ApiState>) -> Handled<AuthUi> {
    DECIDE_AUTH_UI_REQUEST.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            verify_csrf::<()>(&headers)?;
            let session = require_session::<()>(&state, &headers).await?;
            let request = load_pending_request(&state, &req.path.id).await?;
            let now = state.now();
            let iss = state.base_url().trim_end_matches('/').to_owned();
            let decision = req.payload.decision;
            let is_device = request.device_code_hash.is_some();
            let handled = || {
                conflict(
                    "request-handled",
                    "this authorization request was already handled",
                )
            };
            if decision == AuthDecision::Deny {
                let Some(denied) = state
                    .depot
                    .oauth_request_deny(&request.id, &session.id, now)
                    .await
                    .or_internal()?
                else {
                    return Err(handled());
                };
                let _ = denied;
                let redirect_to = if is_device {
                    None
                } else {
                    let redirect_uri = request.redirect_uri.as_deref().unwrap_or("");
                    let mut params = vec![("error", "access_denied"), ("iss", iss.as_str())];
                    if let Some(state_param) = request.state.as_deref() {
                        params.push(("state", state_param));
                    }
                    Some(append_query(redirect_uri, &params))
                };
                return Ok(Responses::new(AuthRequestDecisionResponse {
                    redirect_to,
                    status: DecisionStatus::Denied,
                }));
            }
            if is_device {
                let Some(_) = state
                    .depot
                    .oauth_request_approve(
                        &request.id,
                        &session.id,
                        &session.email,
                        None,
                        None,
                        now,
                    )
                    .await
                    .or_internal()?
                else {
                    return Err(handled());
                };
                return Ok(Responses::new(AuthRequestDecisionResponse {
                    redirect_to: None,
                    status: DecisionStatus::Approved,
                }));
            }
            let code = URL_SAFE_NO_PAD.encode(crypto::generate_secret(&*state.entropy).as_bytes());
            let code_hash = crypto::hash_secret(&code);
            let code_expires_at = now.add_seconds(60);
            let Some(_) = state
                .depot
                .oauth_request_approve(
                    &request.id,
                    &session.id,
                    &session.email,
                    Some(&code_hash),
                    Some(code_expires_at),
                    now,
                )
                .await
                .or_internal()?
            else {
                return Err(handled());
            };
            let redirect_uri = request.redirect_uri.as_deref().unwrap_or("");
            let mut params = vec![("code", code.as_str()), ("iss", iss.as_str())];
            if let Some(state_param) = request.state.as_deref() {
                params.push(("state", state_param));
            }
            Ok(Responses::new(AuthRequestDecisionResponse {
                redirect_to: Some(append_query(redirect_uri, &params)),
                status: DecisionStatus::Approved,
            }))
        }
    })
}
