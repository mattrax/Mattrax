//! Browser pages for Android enrollment email authorization.
//!
//! These pages exist so an embedded WebView or system browser can sign in with
//! the existing email login flow and approve a specific enrollment session.
//! They share no session cookies with the JSON API: approval is carried by a
//! short-lived HMAC token tied to the enrollment session and state.

use std::sync::Arc;
use std::time::Duration;

use android_dm_protocol::EnrollmentSessionId;
use mttx_api::{
    EnrollPages, GET_ANDROID_ENROLL_AUTHORIZE, POST_ANDROID_ENROLL_APPROVE,
    POST_ANDROID_ENROLL_AUTHORIZE, POST_ANDROID_ENROLL_VERIFY,
};
use mttx_depot::{EnrollmentSessionRecord, LoginVerify, NewLogin};
use mttx_domain::{Email, LoginId, Timestamp};
use ruse::{Body, Errors, Group, Handled, Responses, StatusCode, response};
use ruse_openapi::OpenAPI;

use crate::auth::{PublicLayer, problem, problem_with};
use crate::crypto;
use crate::state::{ApiState, RATE_WINDOW};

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

/// Deterministic one-time authorization code for an enrollment session.
pub fn enrollment_code(state: &ApiState, session: &EnrollmentSessionId) -> String {
    let mac = state.crypto.hmac(
        b"mattrax android enrollment code v1",
        session.as_str().as_bytes(),
    );
    state_crypto_b64url(&state.crypto, &mac[..16])
}

pub fn state_crypto_b64url(_crypto: &crypto::SecretCrypto, bytes: &[u8]) -> String {
    crypto::SecretCrypto::base64url(bytes)
}

pub fn enrollment_code_hash(_state: &ApiState, code: &str) -> [u8; 32] {
    crypto::hash_secret(code)
}

fn html_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn form_parse(body: &[u8]) -> Result<Vec<(String, String)>, String> {
    let text = std::str::from_utf8(body).map_err(|_| "form body is not UTF-8".to_owned())?;
    let mut fields = Vec::new();
    for pair in text.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        fields.push((form_decode(key)?, form_decode(value)?));
    }
    Ok(fields)
}

fn form_decode(input: &str) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                if index + 2 >= bytes.len() {
                    return Err("invalid percent encoding".to_owned());
                }
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3])
                    .map_err(|_| "invalid percent encoding".to_owned())?;
                let value = u8::from_str_radix(hex, 16)
                    .map_err(|_| "invalid percent encoding".to_owned())?;
                out.push(value);
                index += 3;
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            other => {
                out.push(other);
                index += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| "form value is not UTF-8".to_owned())
}

fn field<'a>(fields: &'a [(String, String)], name: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

type PageResult<L> = Result<Responses<response::Ok<Body>>, Errors<L>>;

fn ok_html<L>(html: String) -> PageResult<L> {
    status_html(StatusCode::OK, html)
}

fn status_html<L>(status: StatusCode, html: String) -> PageResult<L> {
    let response = http::Response::builder()
        .status(status)
        .header(http::header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(http::header::CACHE_CONTROL, "no-store")
        .body(Body::from(html))
        .unwrap_or_else(|_| http::Response::new(Body::empty()));
    Ok(Responses::raw(response))
}

fn redirect<L>(location: &str) -> PageResult<L> {
    let response = http::Response::builder()
        .status(StatusCode::FOUND)
        .header(http::header::LOCATION, location)
        .header(http::header::CACHE_CONTROL, "no-store")
        .body(Body::empty())
        .unwrap_or_else(|_| http::Response::new(Body::empty()));
    Ok(Responses::raw(response))
}

fn page(title: &str, body: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>{title}</title><style>body{{font-family:system-ui,sans-serif;max-width:32rem;margin:2rem auto;padding:0 1rem;line-height:1.5}}button{{padding:.6rem 1rem;margin-right:.5rem}}input{{width:100%;padding:.5rem;box-sizing:border-box}}.muted{{color:#666}}code{{word-break:break-all}}</style></head><body><h1>{title}</h1>{body}</body></html>"
    )
}

fn error_page(message: &str) -> String {
    page(
        "Enrollment failed",
        &format!(
            "<p>{}</p><p class=\"muted\">You can close this window and try again from the Mattrax app.</p>",
            html_escape(message)
        ),
    )
}

fn approval_token(state: &ApiState, session: &str, enroll_state: &str, email: &Email) -> String {
    let message = format!("{session}\0{enroll_state}\0{}", email.as_str());
    let mac = state.crypto.hmac(
        b"mattrax android enrollment approval v1",
        message.as_bytes(),
    );
    format!(
        "{}.{}",
        crypto::SecretCrypto::base64url(email.as_str().as_bytes()),
        crypto::SecretCrypto::base64url(&mac)
    )
}

fn verify_approval_token(
    state: &ApiState,
    token: &str,
    session: &str,
    enroll_state: &str,
    email: &Email,
) -> bool {
    let Some((email_part, mac_part)) = token.split_once('.') else {
        return false;
    };
    let Ok(email_bytes) = crypto::SecretCrypto::base64url_decode(email_part) else {
        return false;
    };
    if email_bytes != email.as_str().as_bytes() {
        return false;
    }
    let Ok(mac) = crypto::SecretCrypto::base64url_decode(mac_part) else {
        return false;
    };
    let message = format!("{session}\0{enroll_state}\0{}", email.as_str());
    state.crypto.hmac_verify(
        b"mattrax android enrollment approval v1",
        message.as_bytes(),
        &mac,
    )
}

async fn load_session(
    state: &ApiState,
    session: &str,
    enroll_state: &str,
) -> Result<EnrollmentSessionRecord, String> {
    let id: EnrollmentSessionId = session.parse()?;
    let Some(record) = state
        .depot
        .enrollment_session_get(&id)
        .await
        .map_err(|error| error.to_string())?
    else {
        return Err("enrollment session not found".to_owned());
    };
    if record.token_sha256.is_some() {
        return Err("this enrollment session does not use browser authorization".to_owned());
    }
    if !constant_time_eq(record.state.as_bytes(), enroll_state.as_bytes()) {
        return Err("the enrollment state does not match".to_owned());
    }
    if record.consumed_at.is_some() {
        return Err("this enrollment session has already been completed".to_owned());
    }
    if Timestamp::now() > record.expires_at {
        return Err("this enrollment session has expired".to_owned());
    }
    Ok(record)
}

pub fn pages(state: Arc<ApiState>) -> Group<EnrollPages> {
    Group::<EnrollPages>::new()
        .annotate(OpenAPI::Description(
            "Android enrollment browser authorization pages.",
        ))
        .with(authorize_get(Arc::clone(&state)))
        .with(authorize_post(Arc::clone(&state)))
        .with(verify_post(Arc::clone(&state)))
        .with(approve_post(state))
}

fn authorize_get(state: Arc<ApiState>) -> Handled<EnrollPages> {
    GET_ANDROID_ENROLL_AUTHORIZE.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let session = req.query.session.clone().unwrap_or_default();
            let enroll_state = req.query.state.clone().unwrap_or_default();
            let record = match load_session(&state, &session, &enroll_state).await {
                Ok(record) => record,
                Err(message) => return status_html(StatusCode::BAD_REQUEST, error_page(&message)),
            };
            let Some(tenant) = state
                .depot
                .tenant_get(&record.tenant_id)
                .await
                .map_err(crate::auth::internal)?
            else {
                return status_html(StatusCode::BAD_REQUEST, error_page("tenant not found"));
            };
            let body = format!(
                "<p>Sign in to approve enrolling a device into <strong>{}</strong>.</p><form method=\"post\" action=\"/api/v1/android/enroll/authorize\"><input type=\"hidden\" name=\"session\" value=\"{}\"><input type=\"hidden\" name=\"state\" value=\"{}\"><label>Email address<input type=\"email\" name=\"email\" required autocomplete=\"email\"></label><p><button type=\"submit\">Send sign-in code</button></p></form>",
                html_escape(&tenant.name),
                html_escape(&session),
                html_escape(&enroll_state),
            );
            ok_html(page("Approve Android enrollment", &body))
        }
    })
}

fn authorize_post(state: Arc<ApiState>) -> Handled<EnrollPages> {
    POST_ANDROID_ENROLL_AUTHORIZE.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let payload = req.payload;
            let bytes = match payload.collect().await {
                Ok(bytes) => bytes,
                Err(_) => return status_html(StatusCode::BAD_REQUEST, error_page("could not read form body")),
            };
            let fields = match form_parse(&bytes) {
                Ok(fields) => fields,
                Err(message) => return status_html(StatusCode::BAD_REQUEST, error_page(&message)),
            };
            let session = field(&fields, "session").unwrap_or_default().to_owned();
            let enroll_state = field(&fields, "state").unwrap_or_default().to_owned();
            let email_raw = field(&fields, "email").unwrap_or_default().to_owned();
            if let Err(message) = load_session(&state, &session, &enroll_state).await {
                return status_html(StatusCode::BAD_REQUEST, error_page(&message));
            }
            let email = match Email::parse(&email_raw) {
                Ok(email) => email,
                Err(error) => {
                    return status_html(StatusCode::BAD_REQUEST, error_page(&error.to_string()));
                }
            };
            let Some(mailer) = state.mailer.clone() else {
                return status_html(
                    StatusCode::FORBIDDEN,
                    error_page("email sign-in is disabled on this server"),
                );
            };
            if let Err(retry) = state.limits.check(
                &format!("enroll-email:{}", email.as_str()),
                5,
                RATE_WINDOW,
            ) {
                let _ = retry;
                return status_html(
                    StatusCode::TOO_MANY_REQUESTS,
                    error_page("too many sign-in codes requested; wait and try again"),
                );
            }
            let login_id = LoginId::generate();
            let code = crypto::generate_login_code();
            let now = Timestamp::now();
            let code_hmac = state.crypto.login_code_hmac(&login_id, &code);
            state
                .depot
                .login_create(NewLogin {
                    id: login_id.clone(),
                    email: email.clone(),
                    code_hmac,
                    created_at: now,
                    expires_at: now.add_minutes(10),
                })
                .await
                .map_err(crate::auth::internal)?;
            let email_for_mail = email.clone();
            tokio::spawn(async move {
                if let Err(error) = mailer.send_code(&email_for_mail, &code).await {
                    eprintln!("could not send sign-in code: {error}");
                }
            });
            let _ = Duration::from_secs(0);
            let body = format!(
                "<p>A sign-in code was sent to <strong>{}</strong> for <strong>{}</strong>.</p><form method=\"post\" action=\"/api/v1/android/enroll/verify\"><input type=\"hidden\" name=\"session\" value=\"{}\"><input type=\"hidden\" name=\"state\" value=\"{}\"><input type=\"hidden\" name=\"login_id\" value=\"{}\"><label>Sign-in code<input name=\"code\" inputmode=\"numeric\" autocomplete=\"one-time-code\" required></label><p><button type=\"submit\">Verify</button></p></form>",
                html_escape(email.as_str()),
                html_escape(&session),
                html_escape(&session),
                html_escape(&enroll_state),
                html_escape(login_id.as_str()),
            );
            ok_html(page("Enter sign-in code", &body))
        }
    })
}

fn verify_post(state: Arc<ApiState>) -> Handled<EnrollPages> {
    POST_ANDROID_ENROLL_VERIFY.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let payload = req.payload;
            let bytes = match payload.collect().await {
                Ok(bytes) => bytes,
                Err(_) => return status_html(StatusCode::BAD_REQUEST, error_page("could not read form body")),
            };
            let fields = match form_parse(&bytes) {
                Ok(fields) => fields,
                Err(message) => return status_html(StatusCode::BAD_REQUEST, error_page(&message)),
            };
            let session = field(&fields, "session").unwrap_or_default().to_owned();
            let enroll_state = field(&fields, "state").unwrap_or_default().to_owned();
            let login_id_raw = field(&fields, "login_id").unwrap_or_default().to_owned();
            let code = field(&fields, "code").unwrap_or_default().trim().to_owned();
            let record = match load_session(&state, &session, &enroll_state).await {
                Ok(record) => record,
                Err(message) => return status_html(StatusCode::BAD_REQUEST, error_page(&message)),
            };
            let login_id = match LoginId::parse(&login_id_raw) {
                Ok(id) => id,
                Err(error) => {
                    return status_html(StatusCode::BAD_REQUEST, error_page(&error.to_string()));
                }
            };
            let hmac = state.crypto.login_code_hmac(&login_id, &code);
            let email = match state
                .depot
                .login_verify(&login_id, &hmac)
                .await
                .map_err(crate::auth::internal)?
            {
                LoginVerify::Verified { email } => email,
                LoginVerify::WrongCode { .. } => {
                    return status_html(StatusCode::UNAUTHORIZED, error_page("the sign-in code is incorrect"));
                }
                LoginVerify::Gone => {
                    return status_html(StatusCode::GONE, error_page("the sign-in code has expired; start again"));
                }
            };
            let Some(tenant) = state
                .depot
                .tenant_get(&record.tenant_id)
                .await
                .map_err(crate::auth::internal)?
            else {
                return status_html(StatusCode::BAD_REQUEST, error_page("tenant not found"));
            };
            let token = approval_token(&state, &session, &enroll_state, &email);
            let mode = record.mode.as_str();
            let body = format!(
                "<p>Signed in as <strong>{}</strong>.</p><dl><dt>Tenant</dt><dd>{}</dd><dt>Mode</dt><dd>{}</dd><dt>Key fingerprint</dt><dd><code>{}</code></dd></dl><p>Only approve this if you started the enrollment on your device.</p><form method=\"post\" action=\"/api/v1/android/enroll/approve\"><input type=\"hidden\" name=\"session\" value=\"{}\"><input type=\"hidden\" name=\"state\" value=\"{}\"><input type=\"hidden\" name=\"email\" value=\"{}\"><input type=\"hidden\" name=\"approval_token\" value=\"{}\"><button type=\"submit\" name=\"decision\" value=\"approve\">Approve</button><button type=\"submit\" name=\"decision\" value=\"deny\">Deny</button></form>",
                html_escape(email.as_str()),
                html_escape(&tenant.name),
                html_escape(mode),
                html_escape(&record.csr_public_key_sha256),
                html_escape(&session),
                html_escape(&enroll_state),
                html_escape(email.as_str()),
                html_escape(&token),
            );
            ok_html(page("Confirm enrollment", &body))
        }
    })
}

fn approve_post(state: Arc<ApiState>) -> Handled<EnrollPages> {
    POST_ANDROID_ENROLL_APPROVE.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let payload = req.payload;
            let bytes = match payload.collect().await {
                Ok(bytes) => bytes,
                Err(_) => {
                    return status_html(
                        StatusCode::BAD_REQUEST,
                        error_page("could not read form body"),
                    );
                }
            };
            let fields = match form_parse(&bytes) {
                Ok(fields) => fields,
                Err(message) => return status_html(StatusCode::BAD_REQUEST, error_page(&message)),
            };
            let session = field(&fields, "session").unwrap_or_default().to_owned();
            let enroll_state = field(&fields, "state").unwrap_or_default().to_owned();
            let email_raw = field(&fields, "email").unwrap_or_default().to_owned();
            let token = field(&fields, "approval_token").unwrap_or_default();
            let decision = field(&fields, "decision").unwrap_or_default();
            let record = match load_session(&state, &session, &enroll_state).await {
                Ok(record) => record,
                Err(message) => return status_html(StatusCode::BAD_REQUEST, error_page(&message)),
            };
            let email = match Email::parse(&email_raw) {
                Ok(email) => email,
                Err(error) => {
                    return status_html(StatusCode::BAD_REQUEST, error_page(&error.to_string()));
                }
            };
            if !verify_approval_token(&state, token, &session, &enroll_state, &email) {
                return status_html(
                    StatusCode::FORBIDDEN,
                    error_page("the approval token is invalid"),
                );
            }
            let callback = format!(
                "mattrax://enroll/callback?v=1&session={}&state={}",
                percent_encode(&session),
                percent_encode(&enroll_state)
            );
            if decision != "approve" {
                return redirect(&format!("{callback}&error=access_denied"));
            }
            let code = enrollment_code(&state, &record.id);
            let code_hash = enrollment_code_hash(&state, &code);
            match state
                .depot
                .enrollment_session_authorize(&record.id, code_hash, &email, Timestamp::now())
                .await
                .map_err(crate::auth::internal)?
            {
                Some(_) => redirect(&format!("{callback}&code={}", percent_encode(&code))),
                None => status_html(
                    StatusCode::CONFLICT,
                    error_page("the enrollment session can no longer be approved"),
                ),
            }
        }
    })
}

fn percent_encode(input: &str) -> String {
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

/// Validate an enrollment session's browser flow code during completion.
pub fn verify_browser_code(
    state: &ApiState,
    session: &EnrollmentSessionRecord,
    code: &str,
) -> Result<(), &'static str> {
    if session.token_sha256.is_some() {
        if !constant_time_eq(
            code.as_bytes(),
            enrollment_code(state, &session.id).as_bytes(),
        ) {
            return Err("invalid authorization code");
        }
        return Ok(());
    }
    if session.approved_at.is_none() {
        return Err("enrollment has not been approved");
    }
    let expected = enrollment_code(state, &session.id);
    if !constant_time_eq(code.as_bytes(), expected.as_bytes()) {
        return Err("invalid authorization code");
    }
    if let Some(stored) = &session.code_sha256 {
        let hash = crypto::hash_secret(code);
        if !constant_time_eq(stored, &hash) {
            return Err("invalid authorization code");
        }
    }
    Ok(())
}

/// Build the callback URL for a browser enrollment session.
pub fn authorization_callback(session: &EnrollmentSessionId, state: &str, code: &str) -> String {
    format!(
        "mattrax://enroll/callback?v=1&session={}&state={}&code={}",
        percent_encode(session.as_str()),
        percent_encode(state),
        percent_encode(code)
    )
}

/// Small helper for tests and callers that need an error response.
pub fn bad_request<L>(code: &str, detail: &str) -> Errors<L> {
    problem(StatusCode::BAD_REQUEST, code, detail)
}

pub fn rate_limited<L>() -> Errors<L> {
    problem_with(
        mttx_api::Problem::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too-many-requests",
            "too many enrollment attempts",
        ),
        &[],
    )
}
