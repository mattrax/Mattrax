//! Authorization-server UI API: browser sessions, email codes, passkeys and consent.

use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_api::{
    ALL_SCOPES, AuthDecision, AuthRequestContext, AuthRequestDecisionResponse, AuthUi,
    BrowserSessionInfo, DECIDE_AUTH_UI_REQUEST, DELETE_AUTH_UI_SESSION, GET_AUTH_UI_REQUEST,
    GET_AUTH_UI_SESSION, PASSKEY_UI_OPTIONS, PASSKEY_UI_VERIFY, PasskeyMode, Problem,
    START_AUTH_UI_EMAIL, ScopeInfo, StartLoginResponse, VERIFY_AUTH_UI_EMAIL,
};
use mttx_depot::{LoginVerify, NewLogin, NewSession, SessionRecord};
use mttx_domain::{
    Email, LoginId, NewPasskey, OAuthClientSource, OAuthRequestRecord, OAuthRequestStatus,
    SessionId, SessionKind, SessionPrincipal, Timestamp,
};
use passkey_auth::{
    AuthenticationResponse, CosePublicKey, CredentialId, PasskeyCredential, RegistrationResponse,
    Webauthn,
};
use ruse::{Body, Errors, Group, Handled, ResponseExt, Responses, SameSite, StatusCode};
use ruse_openapi::OpenAPI;
use serde_json::{Value, json};
use url::Url;

use crate::auth::{internal, problem, problem_with};
use crate::crypto;
use crate::oauth::{ClientSnapshot, PasskeyChallenge};
use crate::state::{ApiState, RATE_WINDOW};

const SESSION_COOKIE: &str = "mttx_session";
const CSRF_COOKIE: &str = "mttx_csrf";
const SESSION_DAYS: i64 = 30;
const PASSKEY_TTL_SECONDS: u64 = 300;

pub fn auth_ui(state: Arc<ApiState>) -> Group<AuthUi> {
    Group::<AuthUi>::new()
        .annotate(OpenAPI::Description(
            "Cookie-authenticated browser endpoints for the auth UI.",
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

fn client_ip(headers: &http::HeaderMap) -> String {
    headers
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(',').next())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("unknown")
        .to_owned()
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

fn csrf_token(headers: &http::HeaderMap) -> (String, bool) {
    if let Some(existing) = cookie_value(headers, CSRF_COOKIE).filter(|value| !value.is_empty()) {
        return (existing, false);
    }
    (crypto::generate_secret(), true)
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

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (left, right) in a.iter().zip(b) {
        diff |= left ^ right;
    }
    diff == 0
}

pub(crate) fn verify_csrf<L>(headers: &http::HeaderMap) -> Result<String, Errors<L>> {
    let Some(cookie) = cookie_value(headers, CSRF_COOKIE) else {
        return Err(problem(
            StatusCode::FORBIDDEN,
            "csrf-failed",
            "missing CSRF cookie",
        ));
    };
    let Some(header) = headers
        .get("x-csrf-token")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Err(problem(
            StatusCode::FORBIDDEN,
            "csrf-failed",
            "missing CSRF token header",
        ));
    };
    if !constant_time_eq(cookie.as_bytes(), header.as_bytes()) {
        return Err(problem(
            StatusCode::FORBIDDEN,
            "csrf-failed",
            "CSRF token does not match",
        ));
    }
    Ok(cookie)
}

async fn current_browser_session(
    state: &ApiState,
    headers: &http::HeaderMap,
) -> Result<Option<SessionRecord>, String> {
    let Some(raw) = cookie_value(headers, SESSION_COOKIE) else {
        return Ok(None);
    };
    let id = SessionId::parse(&raw).map_err(|error| error.to_string())?;
    let Some(session) = state
        .depot
        .session_get(&id)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Ok(None);
    };
    if session.kind != SessionKind::Browser
        || session.principal != SessionPrincipal::Account
        || session.revoked_at.is_some()
        || session.expires_at <= Timestamp::now()
    {
        return Ok(None);
    }
    Ok(Some(session))
}

pub(crate) async fn browser_session_any(
    state: &ApiState,
    headers: &http::HeaderMap,
) -> Result<Option<SessionRecord>, String> {
    let Some(raw) = cookie_value(headers, SESSION_COOKIE) else {
        return Ok(None);
    };
    let id = SessionId::parse(&raw).map_err(|error| error.to_string())?;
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
        || session.expires_at <= Timestamp::now()
    {
        return Ok(None);
    }
    Ok(Some(session))
}

pub(crate) async fn create_browser_session_with(
    state: &ApiState,
    email: &Email,
    principal: SessionPrincipal,
    idp: Option<String>,
) -> Result<SessionRecord, Errors<()>> {
    let now = Timestamp::now();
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
            client_source: OAuthClientSource::BuiltIn,
            client_snapshot: None,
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
        client_source: OAuthClientSource::BuiltIn,
        client_snapshot: None,
        scopes: String::new(),
        idp,
        passkey_challenge: None,
        created_at: now,
        expires_at,
        revoked_at: None,
    })
}

async fn require_session<S>(
    state: &ApiState,
    headers: &http::HeaderMap,
) -> Result<SessionRecord, Errors<S>> {
    match current_browser_session(state, headers).await {
        Ok(Some(session)) => Ok(session),
        Ok(None) => Err(problem(
            StatusCode::UNAUTHORIZED,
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
            let (csrf, new_csrf) = csrf_token(&headers);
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
            let mut response = Responses::new(info);
            if new_csrf || cookie_value(&headers, CSRF_COOKIE).is_none() {
                response = response.set_cookie(csrf_cookie(&csrf));
            } else {
                response = response.set_cookie(csrf_cookie(&csrf));
            }
            Ok::<_, Errors<()>>(response)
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
                    .session_revoke_by_id(&session.id, Timestamp::now())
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
            let Some(mailer) = state.mailer.clone() else {
                return Err(problem(
                    StatusCode::FORBIDDEN,
                    "email-login-disabled",
                    "email sign-in is disabled on this server",
                ));
            };
            let email = req.payload.email.clone();
            if let Err(retry) =
                state
                    .limits
                    .check(&format!("email:{}", email.as_str()), 5, RATE_WINDOW)
            {
                let retry = retry.to_string();
                return Err(problem_with(
                    Problem::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        "too-many-requests",
                        "too many sign-in emails requested for this address",
                    ),
                    &[("retry-after", retry.as_str())],
                ));
            }
            let ip = headers
                .get("x-forwarded-for")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.split(',').next())
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .unwrap_or("unknown")
                .to_owned();
            if let Err(retry) = state.limits.check(&format!("ip:{ip}"), 20, RATE_WINDOW) {
                let retry = retry.to_string();
                return Err(problem_with(
                    Problem::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        "too-many-requests",
                        "too many sign-in requests from this address",
                    ),
                    &[("retry-after", retry.as_str())],
                ));
            }
            let login_id = LoginId::generate();
            let code = crypto::generate_login_code();
            let now = Timestamp::now();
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
            let login_id_response = login_id.clone();
            tokio::spawn(async move {
                if let Err(error) = mailer.send_code(&email, &code).await {
                    eprintln!("could not send sign-in code: {error}");
                }
            });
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
                return Err(problem_with(
                    Problem::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        "too-many-requests",
                        "too many code verification attempts",
                    )
                    .with_attempts_left(0),
                    &[("retry-after", retry.as_str())],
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
                    let session = create_browser_session(&state, &email).await?;
                    let (csrf, _) = csrf_token(&headers);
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
                LoginVerify::Gone => Err(problem(
                    StatusCode::GONE,
                    "login-gone",
                    "this sign-in attempt has expired or been used",
                )),
            }
        }
    })
}

pub(crate) async fn create_browser_session(
    state: &ApiState,
    email: &Email,
) -> Result<SessionRecord, Errors<()>> {
    let now = Timestamp::now();
    let session_id = SessionId::generate();
    let expires_at = now.add_days(SESSION_DAYS);
    state
        .depot
        .session_create(NewSession {
            email: email.clone(),
            session_id: session_id.clone(),
            kind: SessionKind::Browser,
            principal: SessionPrincipal::Account,
            client_id: "mttx-web".to_owned(),
            client_source: OAuthClientSource::BuiltIn,
            client_snapshot: None,
            scopes: String::new(),
            idp: None,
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
        principal: SessionPrincipal::Account,
        client_id: "mttx-web".to_owned(),
        client_source: OAuthClientSource::BuiltIn,
        client_snapshot: None,
        scopes: String::new(),
        idp: None,
        passkey_challenge: None,
        created_at: now,
        expires_at,
        revoked_at: None,
    })
}

fn webauthn_for(state: &ApiState, headers: &http::HeaderMap) -> Result<Webauthn, Errors<()>> {
    let origin = state.base_url(headers);
    let parsed = Url::parse(&origin).map_err(|_| {
        problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal-error",
            "invalid server origin for WebAuthn",
        )
    })?;
    let rp_id = parsed.host_str().ok_or_else(|| {
        problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal-error",
            "server origin has no host for WebAuthn",
        )
    })?;
    let origin = format!(
        "{}://{}",
        parsed.scheme(),
        match parsed.port() {
            Some(port) => format!("{rp_id}:{port}"),
            None => rp_id.to_owned(),
        }
    );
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

fn raw_problem_with_retry(
    status: StatusCode,
    code: &str,
    detail: &str,
    retry: &str,
) -> http::Response<Body> {
    let body = serde_json::to_vec(&json!({
        "type": format!("about:blank#{code}"),
        "title": status.canonical_reason().unwrap_or("Error"),
        "status": status.as_u16(),
        "code": code,
        "detail": detail,
    }))
    .unwrap_or_default();
    http::Response::builder()
        .status(status)
        .header(http::header::CONTENT_TYPE, "application/problem+json")
        .header(http::header::RETRY_AFTER, retry)
        .header(http::header::CACHE_CONTROL, "no-store")
        .body(Body::from(body))
        .unwrap_or_else(|_| http::Response::new(Body::empty()))
}

fn raw_problem(status: StatusCode, code: &str, detail: &str) -> http::Response<Body> {
    raw_json(
        status,
        &json!({
            "type": format!("about:blank#{code}"),
            "title": status.canonical_reason().unwrap_or("Error"),
            "status": status.as_u16(),
            "code": code,
            "detail": detail,
        }),
        &[],
    )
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
                return Err(problem_with(
                    Problem::new(
                        StatusCode::TOO_MANY_REQUESTS,
                        "too-many-requests",
                        "too many passkey requests",
                    ),
                    &[("retry-after", retry.as_str())],
                ));
            }
            let webauthn = webauthn_for(&state, &headers)?;
            let mode = req.payload.mode;
            let challenge_id = crypto::generate_secret();
            let (response, challenge) = match mode {
                PasskeyMode::Register => {
                    let session = require_session::<()>(&state, &headers).await?;
                    let email = session.email.clone();
                    let existing = state
                        .depot
                        .passkey_list_for(&email)
                        .await
                        .map_err(internal)?;
                    let mut ids = Vec::new();
                    for passkey in &existing {
                        if let Ok(id) = CredentialId::from_b64url(&passkey.credential_id) {
                            ids.push(id);
                        }
                    }
                    let (challenge, state_json) = webauthn.start_registration(
                        email.as_str().as_bytes(),
                        email.as_str(),
                        email.as_str(),
                        &ids,
                    );
                    let _ = state
                        .depot
                        .session_set_passkey_challenge(
                            &session.id,
                            Some(&serde_json::to_string(&state_json).unwrap_or_default()),
                        )
                        .await;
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
                        return Ok(Responses::raw(raw_problem(
                            StatusCode::BAD_REQUEST,
                            "email-required",
                            "email is required for passkey sign-in",
                        )));
                    };
                    let records = state
                        .depot
                        .passkey_list_for(&email)
                        .await
                        .map_err(internal)?;
                    if records.is_empty() {
                        return Ok(Responses::raw(raw_problem(
                            StatusCode::BAD_REQUEST,
                            "no-passkeys",
                            "this account has no passkeys",
                        )));
                    }
                    let mut credentials = Vec::new();
                    for record in &records {
                        if let Ok(id) = CredentialId::from_b64url(&record.credential_id) {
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
                            credentials.push(credential);
                        }
                    }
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
            {
                let mut challenges = state
                    .oauth
                    .passkey_challenges
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                challenges.insert(challenge_id, (Instant::now(), challenge));
            }
            Ok::<_, Errors<()>>(Responses::raw(raw_json(StatusCode::OK, &response, &[])))
        }
    })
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
                return Ok(Responses::raw(raw_problem_with_retry(
                    StatusCode::TOO_MANY_REQUESTS,
                    "too-many-requests",
                    "too many passkey attempts",
                    &retry,
                )));
            }
            let bytes = match req.payload.collect().await {
                Ok(bytes) => bytes,
                Err(_) => {
                    return Ok(Responses::raw(raw_problem(
                        StatusCode::BAD_REQUEST,
                        "invalid-request",
                        "could not read request body",
                    )));
                }
            };
            let value: Value = match serde_json::from_slice(&bytes) {
                Ok(value) => value,
                Err(_) => {
                    return Ok(Responses::raw(raw_problem(
                        StatusCode::BAD_REQUEST,
                        "invalid-request",
                        "request body must be JSON",
                    )));
                }
            };
            let (challenge_id, response_value) = match parse_passkey_verify(&value) {
                Ok(parsed) => parsed,
                Err(message) => {
                    return Ok(Responses::raw(raw_problem(
                        StatusCode::BAD_REQUEST,
                        "invalid-request",
                        &message,
                    )));
                }
            };
            let challenge = {
                let mut challenges = state
                    .oauth
                    .passkey_challenges
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                challenges
                    .remove(&challenge_id)
                    .map(|(_, challenge)| challenge)
            };
            let Some(challenge) = challenge else {
                return Ok(Responses::raw(raw_problem(
                    StatusCode::BAD_REQUEST,
                    "invalid-challenge",
                    "the passkey challenge is missing or already used",
                )));
            };
            let webauthn = match webauthn_for(&state, &headers) {
                Ok(webauthn) => webauthn,
                Err(_) => {
                    return Ok(Responses::raw(raw_problem(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "internal-error",
                        "could not configure WebAuthn",
                    )));
                }
            };
            match challenge {
                PasskeyChallenge::Register {
                    email,
                    state: ceremony,
                } => {
                    let session = match require_session::<()>(&state, &headers).await {
                        Ok(session) => session,
                        Err(_) => {
                            return Ok(Responses::raw(raw_problem(
                                StatusCode::UNAUTHORIZED,
                                "not-signed-in",
                                "a browser session is required",
                            )));
                        }
                    };
                    if session.email != email {
                        return Ok(Responses::raw(raw_problem(
                            StatusCode::BAD_REQUEST,
                            "invalid-challenge",
                            "passkey registration must match the signed-in account",
                        )));
                    }
                    if ceremony.is_expired(PASSKEY_TTL_SECONDS) {
                        return Ok(Responses::raw(raw_problem(
                            StatusCode::BAD_REQUEST,
                            "expired-challenge",
                            "the passkey challenge has expired",
                        )));
                    }
                    let response: RegistrationResponse =
                        match serde_json::from_value(response_value) {
                            Ok(response) => response,
                            Err(_) => {
                                return Ok(Responses::raw(raw_problem(
                                    StatusCode::BAD_REQUEST,
                                    "invalid-request",
                                    "invalid passkey registration response",
                                )));
                            }
                        };
                    let credential = match webauthn.finish_registration(&ceremony, &response) {
                        Ok(credential) => credential,
                        Err(error) => {
                            return Ok(Responses::raw(raw_problem(
                                StatusCode::BAD_REQUEST,
                                "invalid-passkey",
                                &error.to_string(),
                            )));
                        }
                    };
                    let credential_id = credential.id.to_b64url();
                    let transports = serde_json::to_string(&credential.transports).ok();
                    let aaguid = hex::encode(credential.aaguid);
                    if let Err(error) = state
                        .depot
                        .passkey_create(NewPasskey {
                            credential_id: credential_id.clone(),
                            email: email.clone(),
                            public_key: credential.public_key_cose.as_bytes().to_vec(),
                            sign_count: u64::from(credential.counter),
                            transports,
                            aaguid: Some(aaguid),
                            name: "Passkey".to_owned(),
                            created_at: Timestamp::now(),
                        })
                        .await
                    {
                        return Ok(Responses::raw(raw_problem(
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "internal-error",
                            &error.to_string(),
                        )));
                    }
                    let _ = state
                        .depot
                        .session_set_passkey_challenge(&session.id, None)
                        .await;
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
                        return Ok(Responses::raw(raw_problem(
                            StatusCode::BAD_REQUEST,
                            "expired-challenge",
                            "the passkey challenge has expired",
                        )));
                    }
                    let response: AuthenticationResponse =
                        match serde_json::from_value(response_value) {
                            Ok(response) => response,
                            Err(_) => {
                                return Ok(Responses::raw(raw_problem(
                                    StatusCode::BAD_REQUEST,
                                    "invalid-request",
                                    "invalid passkey authentication response",
                                )));
                            }
                        };
                    let Some(record) = state.depot.passkey_get(&response.id).await.ok().flatten()
                    else {
                        return Ok(Responses::raw(raw_problem(
                            StatusCode::BAD_REQUEST,
                            "invalid-passkey",
                            "passkey is not registered",
                        )));
                    };
                    if record.email != email {
                        return Ok(Responses::raw(raw_problem(
                            StatusCode::BAD_REQUEST,
                            "invalid-passkey",
                            "passkey does not belong to this account",
                        )));
                    }
                    let mut credential = PasskeyCredential::new(
                        CredentialId::from_b64url(&record.credential_id)
                            .unwrap_or(CredentialId(Vec::new())),
                        CosePublicKey(record.public_key.clone()),
                        u32::try_from(record.sign_count).unwrap_or(0),
                    );
                    credential.transports = record
                        .transports
                        .as_deref()
                        .and_then(|value| serde_json::from_str(value).ok())
                        .unwrap_or_default();
                    let outcome =
                        match webauthn.finish_authentication(&ceremony, &response, &credential) {
                            Ok(outcome) => outcome,
                            Err(error) => {
                                return Ok(Responses::raw(raw_problem(
                                    StatusCode::UNAUTHORIZED,
                                    "invalid-passkey",
                                    &error.to_string(),
                                )));
                            }
                        };
                    let _ = state
                        .depot
                        .passkey_update_use(
                            &record.credential_id,
                            u64::from(outcome.new_counter),
                            Timestamp::now(),
                        )
                        .await;
                    let session = match create_browser_session(&state, &email).await {
                        Ok(session) => session,
                        Err(_) => {
                            return Ok(Responses::raw(raw_problem(
                                StatusCode::INTERNAL_SERVER_ERROR,
                                "internal-error",
                                "could not create browser session",
                            )));
                        }
                    };
                    let (csrf, _) = csrf_token(&headers);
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

fn get_request(state: Arc<ApiState>) -> Handled<AuthUi> {
    GET_AUTH_UI_REQUEST.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            let Some(request) = find_request(&state, &req.path.id).await? else {
                return Err(problem(
                    StatusCode::NOT_FOUND,
                    "request-not-found",
                    "authorization request not found",
                ));
            };
            if request.status != OAuthRequestStatus::Pending
                || request.expires_at <= Timestamp::now()
            {
                return Err(problem(
                    StatusCode::GONE,
                    "request-expired",
                    "this authorization request has expired or was already handled",
                ));
            }
            let snapshot: ClientSnapshot = serde_json::from_str(&request.client_snapshot)
                .unwrap_or(ClientSnapshot {
                    client_id: request.client_id.clone(),
                    client_name: "OAuth client".to_owned(),
                    logo_uri: None,
                    redirect_uris: Vec::new(),
                    is_builtin: false,
                });
            let scopes = request
                .scope_list()
                .into_iter()
                .map(|name| ScopeInfo {
                    description: ALL_SCOPES
                        .iter()
                        .find(|scope| scope.name == name)
                        .map(|scope| scope.description.to_owned())
                        .unwrap_or_else(|| name.clone()),
                    name,
                })
                .collect();
            let redirect_origin = request.redirect_uri.as_deref().and_then(|uri| {
                Url::parse(uri).ok().and_then(|url| {
                    let host = url.host_str()?.to_owned();
                    Some(match url.port() {
                        Some(port) => format!("{}://{host}:{port}", url.scheme()),
                        None => format!("{}://{host}", url.scheme()),
                    })
                })
            });
            let session = current_browser_session(&state, &headers)
                .await
                .map_err(internal)?;
            let context = AuthRequestContext {
                id: request.id.clone(),
                kind: if request.device_code_hash.is_some() {
                    "device".to_owned()
                } else {
                    "consent".to_owned()
                },
                client_id: snapshot.client_id.clone(),
                client_name: snapshot.client_name.clone(),
                logo_uri: snapshot.logo_uri.clone(),
                client_source: request.client_source.as_str().to_owned(),
                is_builtin: snapshot.is_builtin
                    || request.client_source == OAuthClientSource::BuiltIn,
                redirect_uri: request.redirect_uri.clone(),
                redirect_origin,
                scopes,
                state: request.state.clone(),
                user_code: request.user_code.as_deref().map(|code| {
                    if code.len() == 8 {
                        format!("{}-{}", &code[..4], &code[4..])
                    } else {
                        code.to_owned()
                    }
                }),
                expires_at: request.expires_at,
                signed_in: session.map(|session| mttx_domain::Account {
                    email: session.email,
                }),
            };
            Ok(Responses::new(context))
        }
    })
}

fn append_query(url: &str, params: &[(&str, &str)]) -> String {
    fn encode(input: &str) -> String {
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
    let mut out = url.to_owned();
    let mut first = !url.contains('?');
    for (key, value) in params {
        out.push(if first { '?' } else { '&' });
        first = false;
        out.push_str(&encode(key));
        out.push('=');
        out.push_str(&encode(value));
    }
    out
}

fn decide_request(state: Arc<ApiState>) -> Handled<AuthUi> {
    DECIDE_AUTH_UI_REQUEST.handle(move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            verify_csrf::<()>(&headers)?;
            let session = require_session::<()>(&state, &headers).await?;
            let Some(request) = find_request(&state, &req.path.id).await? else {
                return Err(problem(
                    StatusCode::NOT_FOUND,
                    "request-not-found",
                    "authorization request not found",
                ));
            };
            if request.status != OAuthRequestStatus::Pending
                || request.expires_at <= Timestamp::now()
            {
                return Err(problem(
                    StatusCode::GONE,
                    "request-expired",
                    "this authorization request has expired or was already handled",
                ));
            }
            let now = Timestamp::now();
            let iss = state.base_url(&headers).trim_end_matches('/').to_owned();
            let decision = req.payload.decision;
            let is_device = request.device_code_hash.is_some();
            if decision == AuthDecision::Deny {
                let Some(denied) = state
                    .depot
                    .oauth_request_deny(&request.id, &session.id, now)
                    .await
                    .map_err(internal)?
                else {
                    return Err(problem(
                        StatusCode::CONFLICT,
                        "request-handled",
                        "this authorization request was already handled",
                    ));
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
                    status: "denied".to_owned(),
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
                    return Err(problem(
                        StatusCode::CONFLICT,
                        "request-handled",
                        "this authorization request was already handled",
                    ));
                };
                return Ok(Responses::new(AuthRequestDecisionResponse {
                    redirect_to: None,
                    status: "approved".to_owned(),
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
                return Err(problem(
                    StatusCode::CONFLICT,
                    "request-handled",
                    "this authorization request was already handled",
                ));
            };
            let redirect_uri = request.redirect_uri.as_deref().unwrap_or("");
            let mut params = vec![("code", code.as_str()), ("iss", iss.as_str())];
            if let Some(state_param) = request.state.as_deref() {
                params.push(("state", state_param));
            }
            Ok(Responses::new(AuthRequestDecisionResponse {
                redirect_to: Some(append_query(redirect_uri, &params)),
                status: "approved".to_owned(),
            }))
        }
    })
}
