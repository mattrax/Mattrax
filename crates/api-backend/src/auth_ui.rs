//! Authorization-server UI API: browser sessions, email codes, passkeys and consent.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_api::{
    AuthDecision, AuthRequestContext, AuthRequestDecisionResponse, AuthRequestKind, AuthUi,
    BrowserSessionInfo, DECIDE_AUTH_UI_REQUEST, DELETE_AUTH_UI_SESSION, DecisionStatus,
    GET_AUTH_UI_REQUEST, GET_AUTH_UI_SESSION, PASSKEY_UI_OPTIONS, PASSKEY_UI_VERIFY, PasskeyMode,
    Problem, START_AUTH_UI_EMAIL, ScopeInfo, StartLoginResponse, VERIFY_AUTH_UI_EMAIL,
    normalize_granted_scopes, scope_def,
};
use mttx_depot::{LoginVerify, NewLogin, NewSession, SessionRecord};
use mttx_domain::{
    Email, LoginId, NewPasskey, OAuthRequestRecord, SessionId, SessionKind, SessionPrincipal,
};
use passkey_auth::{
    AuthenticationResponse, CosePublicKey, CredentialId, PasskeyCredential, RegistrationResponse,
    Webauthn,
};
use ruse::{Body, Errors, Group, Handled, ResponseExt, Responses, SameSite, StatusCode};
use ruse_openapi::OpenAPI;
use serde_json::{Value, json};
use url::Url;

use crate::auth::{
    append_query, bad_request, client_ip, conflict, forbidden, gone, internal, internal_code,
    not_found, problem, problem_with, rate_limited, rate_limited_exhausted, unauthorized_code,
};
use crate::crypto;
use crate::oauth::{ClientSnapshot, PasskeyChallenge, display_user_code};
use crate::state::{ApiState, RATE_WINDOW};

const SESSION_COOKIE: &str = "mttx_session";
const CSRF_COOKIE: &str = "mttx_csrf";
const SESSION_DAYS: i64 = 30;
const PASSKEY_TTL_SECONDS: u64 = 300;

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
        .with(passkey_options(Arc::clone(&state)))
        .with(passkey_verify(Arc::clone(&state)))
        .with(get_request(Arc::clone(&state)))
        .with(decide_request(state))
}

fn cookie_value(headers: &http::HeaderMap, name: &str) -> Option<String> {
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

fn csrf_token(headers: &http::HeaderMap) -> String {
    cookie_value(headers, CSRF_COOKIE)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(crypto::generate_secret)
}

fn csrf_cookie(token: &str) -> ruse::Cookie {
    ruse::Cookie::new(CSRF_COOKIE, token)
        .path("/")
        .http_only(false)
        .secure(true)
        .same_site(SameSite::Lax)
        .max_age(Duration::from_secs(30 * 24 * 60 * 60))
}

pub(crate) fn session_cookie(id: &SessionId) -> ruse::Cookie {
    ruse::Cookie::new(SESSION_COOKIE, id.as_str())
        .path("/")
        .http_only(true)
        .secure(true)
        .same_site(SameSite::Lax)
        .max_age(Duration::from_secs(30 * 24 * 60 * 60))
}

fn clear_session_cookie() -> ruse::Cookie {
    ruse::Cookie::new(SESSION_COOKIE, "")
        .path("/")
        .http_only(true)
        .secure(true)
        .same_site(SameSite::Lax)
        .max_age(Duration::from_secs(0))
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
    let session_id = SessionId::generate();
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
        .map_err(internal)?;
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

/// Refuse sessions from a tenant's own identity provider. A tenant's
/// administrators control that provider and can make it assert any email
/// address, so its sessions are only trusted for that tenant. A passkey
/// signs in without that restriction, so registering one needs a session
/// whose email the server verified itself (email code, passkey or a
/// server-wide provider).
fn require_global_identity(session: &SessionRecord) -> Result<(), Errors<()>> {
    match session.idp.as_deref() {
        Some(idp) if !idp.starts_with("env~") => Err(forbidden(
            "passkey-not-allowed",
            "sign in with an email code to add a passkey",
        )),
        _ => Ok(()),
    }
}

fn get_session(state: Arc<ApiState>) -> Handled<AuthUi> {
    GET_AUTH_UI_SESSION.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            let csrf = csrf_token(&headers);
            let session = current_browser_session(&state, &headers)
                .await
                .map_err(internal)?;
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
            let response = http::Response::builder()
                .status(StatusCode::NO_CONTENT)
                .header(
                    http::header::SET_COOKIE,
                    clear_session_cookie().to_header_value(),
                )
                .body(Body::empty())
                .unwrap_or_else(|_| http::Response::new(Body::empty()));
            Ok::<_, Errors<()>>(Responses::raw(response))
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
            let mailer = state.mailer.clone();
            let service_link = if mailer.is_none() {
                crate::services::active_link_for_account(&state, &email)
                    .await
                    .map_err(internal)?
            } else {
                None
            };
            if mailer.is_none() && service_link.is_none() {
                return Err(forbidden(
                    "email-login-disabled",
                    "email sign-in is disabled on this server",
                ));
            }
            if let Err(retry) =
                state
                    .limits
                    .check(&format!("email:{}", email.as_str()), 5, RATE_WINDOW)
            {
                let retry = retry.to_string();
                return Err(rate_limited(
                    "too many sign-in emails requested for this address",
                    &retry,
                ));
            }
            let ip = client_ip(&headers);
            if let Err(retry) = state.limits.check(&format!("ip:{ip}"), 20, RATE_WINDOW) {
                let retry = retry.to_string();
                return Err(rate_limited(
                    "too many sign-in requests from this address",
                    &retry,
                ));
            }
            let login_id = LoginId::generate();
            let code = crypto::generate_login_code();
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
                .map_err(internal)?;
            if let Some(mailer) = mailer {
                mailer.send_code(&email, &code).await.map_err(|error| {
                    problem(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "email-send-failed",
                        error.to_string(),
                    )
                })?;
            } else if let Some((tenant, link)) = service_link {
                crate::services::send_login_code_via_services(
                    &state, &tenant, &link, &email, &code,
                )
                .await
                .map_err(|error| {
                    problem(StatusCode::SERVICE_UNAVAILABLE, "email-send-failed", error)
                })?;
            }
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
            let ip = client_ip(&headers);
            if let Err(retry) = state
                .limits
                .check(&format!("email-verify:{ip}"), 30, RATE_WINDOW)
            {
                let retry = retry.to_string();
                return Err(rate_limited_exhausted(
                    "too many code verification attempts",
                    &retry,
                ));
            }
            let login_id = req.payload.login_id.clone();
            let code = req.payload.code.trim().to_owned();
            let hmac = state.crypto.login_code_hmac(&login_id, &code);
            match state
                .depot
                .login_verify(&login_id, &hmac)
                .await
                .map_err(internal)?
            {
                LoginVerify::Verified { email } => {
                    let session = create_browser_session_with(
                        &state,
                        &email,
                        SessionPrincipal::Account,
                        None,
                    )
                    .await?;
                    let csrf = csrf_token(&headers);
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

fn webauthn_for(state: &ApiState, headers: &http::HeaderMap) -> Result<Webauthn, Errors<()>> {
    let url = Url::parse(&state.base_url(headers))
        .map_err(|_| internal_code("internal-error", "invalid server origin for WebAuthn"))?;
    let rp_id = url
        .host_str()
        .ok_or_else(|| internal_code("internal-error", "server origin has no host for WebAuthn"))?;
    let origin = url.origin().ascii_serialization();
    Ok(Webauthn::new(rp_id, "Mattrax", &origin).require_user_verification(true))
}

fn raw_json(status: StatusCode, value: &Value, cookies: &[ruse::Cookie]) -> http::Response<Body> {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    let mut builder = http::Response::builder()
        .status(status)
        .header(http::header::CONTENT_TYPE, "application/json")
        .header(http::header::CACHE_CONTROL, "no-store");
    for cookie in cookies {
        builder = builder.header(http::header::SET_COOKIE, cookie.to_header_value());
    }
    builder
        .body(Body::from(body))
        .unwrap_or_else(|_| http::Response::new(Body::empty()))
}

fn passkey_options(state: Arc<ApiState>) -> Handled<AuthUi> {
    PASSKEY_UI_OPTIONS.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            verify_csrf::<()>(&headers)?;
            let ip = client_ip(&headers);
            if let Err(retry) =
                state
                    .limits
                    .check(&format!("passkey-options:{ip}"), 30, RATE_WINDOW)
            {
                let retry = retry.to_string();
                return Err(rate_limited("too many passkey requests", &retry));
            }
            let webauthn = webauthn_for(&state, &headers)?;
            let mode = req.payload.mode;
            let challenge_id = crypto::generate_secret();
            let (response, challenge) = match mode {
                PasskeyMode::Register => {
                    let session = require_session::<()>(&state, &headers).await?;
                    require_global_identity(&session)?;
                    let email = session.email.clone();
                    let existing = state
                        .depot
                        .passkey_list_for(&email)
                        .await
                        .map_err(internal)?;
                    let ids: Vec<_> = existing
                        .iter()
                        .filter_map(|passkey| {
                            CredentialId::from_b64url(&passkey.credential_id).ok()
                        })
                        .collect();
                    let (challenge, state_json) = webauthn.start_registration(
                        email.as_str().as_bytes(),
                        email.as_str(),
                        email.as_str(),
                        &ids,
                    );
                    let plan = PasskeyChallenge::Register {
                        email,
                        state: state_json,
                    };
                    (
                        json!({ "challenge_id": challenge_id, "publicKey": challenge }),
                        plan,
                    )
                }
                PasskeyMode::Login => {
                    let Some(email) = req.payload.email.clone() else {
                        return Err(bad_request(
                            "email-required",
                            "email is required for passkey sign-in",
                        ));
                    };
                    let records = state
                        .depot
                        .passkey_list_for(&email)
                        .await
                        .map_err(internal)?;
                    if records.is_empty() {
                        return Err(bad_request("no-passkeys", "this account has no passkeys"));
                    }
                    let credentials: Vec<_> =
                        records.iter().filter_map(passkey_credential).collect();
                    let (challenge, state_json) =
                        webauthn.start_authentication_with_creds(&credentials);
                    let plan = PasskeyChallenge::Login {
                        email,
                        state: state_json,
                    };
                    (
                        json!({ "challenge_id": challenge_id, "publicKey": challenge }),
                        plan,
                    )
                }
            };
            let now = state.now();
            state.oauth.passkey_challenges.insert(
                challenge_id,
                challenge,
                now.add_seconds(PASSKEY_TTL_SECONDS as i64),
                now,
            );
            Ok::<_, Errors<()>>(Responses::raw(raw_json(StatusCode::OK, &response, &[])))
        }
    })
}

fn passkey_credential(record: &mttx_domain::PasskeyRecord) -> Option<PasskeyCredential> {
    let id = CredentialId::from_b64url(&record.credential_id).ok()?;
    let mut credential = PasskeyCredential::new(
        id,
        CosePublicKey(record.public_key.clone()),
        u32::try_from(record.sign_count).unwrap_or(0),
    );
    credential.transports = record
        .transports
        .as_deref()
        .and_then(|value| serde_json::from_str(value).ok())
        .unwrap_or_default();
    Some(credential)
}

fn parse_passkey_verify(value: &Value) -> Result<(String, Value), String> {
    let Some(object) = value.as_object() else {
        return Err("body must be a JSON object".to_owned());
    };
    let Some(challenge_id) = object.get("challenge_id").and_then(Value::as_str) else {
        return Err("challenge_id is required".to_owned());
    };
    let mut rest = object.clone();
    rest.remove("challenge_id");
    Ok((challenge_id.to_owned(), Value::Object(rest)))
}

fn passkey_verify(state: Arc<ApiState>) -> Handled<AuthUi> {
    PASSKEY_UI_VERIFY.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            verify_csrf::<()>(&headers)?;
            let ip = client_ip(&headers);
            if let Err(retry) = state
                .limits
                .check(&format!("passkey-verify:{ip}"), 30, RATE_WINDOW)
            {
                let retry = retry.to_string();
                return Err(rate_limited("too many passkey attempts", &retry));
            }
            let bytes = req
                .payload
                .collect()
                .await
                .map_err(|_| bad_request("invalid-request", "could not read request body"))?;
            let value: Value = serde_json::from_slice(&bytes)
                .map_err(|_| bad_request("invalid-request", "request body must be JSON"))?;
            let (challenge_id, response_value) = parse_passkey_verify(&value)
                .map_err(|message| bad_request("invalid-request", message))?;
            let challenge = state
                .oauth
                .passkey_challenges
                .remove(&challenge_id, state.now())
                .ok_or_else(|| {
                    bad_request(
                        "invalid-challenge",
                        "the passkey challenge is missing or already used",
                    )
                })?;
            let webauthn = webauthn_for(&state, &headers)?;
            match challenge {
                PasskeyChallenge::Register {
                    email,
                    state: ceremony,
                } => {
                    let session = require_session::<()>(&state, &headers).await?;
                    require_global_identity(&session)?;
                    if session.email != email {
                        return Err(bad_request(
                            "invalid-challenge",
                            "passkey registration must match the signed-in account",
                        ));
                    }
                    if ceremony.is_expired(PASSKEY_TTL_SECONDS) {
                        return Err(bad_request(
                            "expired-challenge",
                            "the passkey challenge has expired",
                        ));
                    }
                    let response: RegistrationResponse = serde_json::from_value(response_value)
                        .map_err(|_| {
                            bad_request("invalid-request", "invalid passkey registration response")
                        })?;
                    let credential = webauthn
                        .finish_registration(&ceremony, &response)
                        .map_err(|error| bad_request("invalid-passkey", error.to_string()))?;
                    let credential_id = credential.id.to_b64url();
                    let transports = serde_json::to_string(&credential.transports).ok();
                    let aaguid = hex::encode(credential.aaguid);
                    state
                        .depot
                        .passkey_create(NewPasskey {
                            credential_id: credential_id.clone(),
                            email: email.clone(),
                            public_key: credential.public_key_cose.as_bytes().to_vec(),
                            sign_count: u64::from(credential.counter),
                            transports,
                            aaguid: Some(aaguid),
                            name: "Passkey".to_owned(),
                            created_at: state.now(),
                        })
                        .await
                        .map_err(internal)?;
                    Ok(Responses::raw(raw_json(
                        StatusCode::CREATED,
                        &json!({
                            "credential_id": credential_id,
                            "name": "Passkey",
                        }),
                        &[],
                    )))
                }
                PasskeyChallenge::Login {
                    email,
                    state: ceremony,
                } => {
                    if ceremony.is_expired(PASSKEY_TTL_SECONDS) {
                        return Err(bad_request(
                            "expired-challenge",
                            "the passkey challenge has expired",
                        ));
                    }
                    let response: AuthenticationResponse = serde_json::from_value(response_value)
                        .map_err(|_| {
                        bad_request("invalid-request", "invalid passkey authentication response")
                    })?;
                    let record = state
                        .depot
                        .passkey_get(&response.id)
                        .await
                        .ok()
                        .flatten()
                        .ok_or_else(|| {
                            bad_request("invalid-passkey", "passkey is not registered")
                        })?;
                    if record.email != email {
                        return Err(bad_request(
                            "invalid-passkey",
                            "passkey does not belong to this account",
                        ));
                    }
                    let credential = passkey_credential(&record).ok_or_else(|| {
                        bad_request("invalid-passkey", "passkey is not registered")
                    })?;
                    let outcome = webauthn
                        .finish_authentication(&ceremony, &response, &credential)
                        .map_err(|error| unauthorized_code("invalid-passkey", error.to_string()))?;
                    let _ = state
                        .depot
                        .passkey_update_use(
                            &record.credential_id,
                            u64::from(outcome.new_counter),
                            state.now(),
                        )
                        .await;
                    let session = create_browser_session_with(
                        &state,
                        &email,
                        SessionPrincipal::Account,
                        None,
                    )
                    .await
                    .map_err(|_| {
                        internal_code("internal-error", "could not create browser session")
                    })?;
                    let csrf = csrf_token(&headers);
                    let body = json!({
                        "account": { "email": email },
                        "expires_at": session.expires_at,
                        "csrf_token": csrf,
                    });
                    Ok(Responses::raw(raw_json(
                        StatusCode::OK,
                        &body,
                        &[session_cookie(&session.id), csrf_cookie(&csrf)],
                    )))
                }
            }
        }
    })
}

async fn find_request(
    state: &ApiState,
    id: &str,
) -> Result<Option<OAuthRequestRecord>, Errors<()>> {
    if id.starts_with("oar_") {
        state.depot.oauth_request_get(id).await.map_err(internal)
    } else {
        let normalized = crate::oauth::normalize_user_code(id);
        state
            .depot
            .oauth_request_find_by_user_code(&normalized)
            .await
            .map_err(internal)
    }
}

async fn load_pending_request(
    state: &ApiState,
    id: &str,
) -> Result<OAuthRequestRecord, Errors<()>> {
    let Some(request) = find_request(state, id).await? else {
        return Err(not_found(
            "request-not-found",
            "authorization request not found",
        ));
    };
    if !request.status.can_be_approved() || request.expires_at <= state.now() {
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
                .map_err(internal)?;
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
            let iss = state.base_url(&headers).trim_end_matches('/').to_owned();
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
                    .map_err(internal)?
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
                    .map_err(internal)?
                else {
                    return Err(handled());
                };
                return Ok(Responses::new(AuthRequestDecisionResponse {
                    redirect_to: None,
                    status: DecisionStatus::Approved,
                }));
            }
            let code = URL_SAFE_NO_PAD.encode(crypto::generate_secret().as_bytes());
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
                .map_err(internal)?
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
