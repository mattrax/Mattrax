//! The Auth and OAuth routes (part 02): sign-in, sessions, approvals and the
//! device-code token exchange.

use std::collections::BTreeMap;
use std::sync::Arc;

use mttx_api::{
    ApprovalContext, ApprovalDecision, ApprovalPath, ApprovalState, Auth, DELETE_SESSION,
    DeviceAuthorization, DeviceAuthorizationRequest, GET_APPROVAL, GET_AUTH_PROVIDERS, GET_SESSION,
    GET_SSO_CALLBACK, GET_SSO_METADATA, OAuth, POST_APPROVAL, POST_OAUTH_DEVICE_AUTHORIZATION,
    POST_OAUTH_TOKEN, POST_SSO_ACS, POST_SSO_START, ServerProviderKind as ApiServerKind,
    SessionInfo, SignInProvidersQuery, SignInProvidersResponse, SsoCallbackQuery, SsoStartRequest,
};
use mttx_config_schema::ServerProviderKind;
use ruse::{Body, Errors, Group, Handled, Responses, StatusCode};
use ruse_openapi::OpenAPI;

use crate::approvals::{self, APPROVAL_COOKIE, PollError};
use crate::auth::{
    PublicLayer, SESSION_COOKIE, SessionLayer, bad_request, cookie, forbidden, internal, problem,
    unauthorized_code,
};
use crate::dpop;
use crate::http_util::build;
use crate::sessions;
use crate::sso::{self, BINDING_COOKIE, SignedIn};
use crate::state::ApiState;
use mttx_api::access::Caller;

pub fn auth(state: Arc<ApiState>) -> Group<Auth> {
    Group::<Auth>::new()
        .annotate(OpenAPI::Description("Sign-in, sessions and approvals."))
        .with(get_providers(Arc::clone(&state)))
        .with(crate::enrollment::enrollment_info(Arc::clone(&state)))
        .with(start_sign_in(Arc::clone(&state)))
        .with(callback(Arc::clone(&state)))
        .with(acs(Arc::clone(&state)))
        .with(metadata(Arc::clone(&state)))
        .with(get_session(Arc::clone(&state)))
        .with(delete_session(Arc::clone(&state)))
        .with(get_approval(Arc::clone(&state)))
        .with(post_approval(state))
}

pub fn oauth(state: Arc<ApiState>) -> Group<OAuth> {
    Group::<OAuth>::new()
        .annotate(OpenAPI::Description("The device-code grant for mttx."))
        .with(device_authorization(Arc::clone(&state)))
        .with(token(state))
}

fn session_cookie(secret: &str) -> String {
    format!("{SESSION_COOKIE}={secret}; Path=/; HttpOnly; Secure; SameSite=Lax")
}

fn clear_cookie(name: &str, same_site: &str) -> String {
    format!("{name}=; Path=/; HttpOnly; Secure; SameSite={same_site}; Max-Age=0")
}

fn binding_cookie(secret: &str) -> String {
    format!(
        "{BINDING_COOKIE}={secret}; Path=/; HttpOnly; Secure; SameSite=None; Max-Age={}",
        sso::SIGN_IN_TTL_SECONDS
    )
}

fn approval_cookie(secret: &str) -> String {
    format!(
        "{APPROVAL_COOKIE}={secret}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={}",
        approvals::CLI_TTL_SECONDS
    )
}

fn redirect(location: &str, cookies: &[String]) -> Result<http::Response<Body>, Errors<()>> {
    let mut response = build(StatusCode::SEE_OTHER, &[("location", location)], Vec::new());
    for value in cookies {
        let value = http::HeaderValue::from_str(value).map_err(internal)?;
        response
            .headers_mut()
            .append(http::header::SET_COOKIE, value);
    }
    Ok(response)
}

fn require_origin(state: &ApiState, headers: &http::HeaderMap) -> Result<(), Errors<()>> {
    let origin = headers
        .get(http::header::ORIGIN)
        .and_then(|value| value.to_str().ok());
    if origin == Some(state.base_url().trim_end_matches('/')) {
        Ok(())
    } else {
        Err(forbidden(
            "origin-mismatch",
            "this request must come from the server's own origin",
        ))
    }
}

fn binding_secret(headers: &http::HeaderMap) -> Option<String> {
    cookie(headers, BINDING_COOKIE)
}

fn approval_secret(headers: &http::HeaderMap) -> Option<String> {
    cookie(headers, APPROVAL_COOKIE)
}

fn get_providers(state: Arc<ApiState>) -> Handled<Auth> {
    GET_AUTH_PROVIDERS.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let query: SignInProvidersQuery = req.query;
            let response: SignInProvidersResponse = match query.tenant {
                Some(tenant) => {
                    let context = state.tenant_context(&tenant, false).await?;
                    sso::sign_in_providers(&state, Some(&context))?
                }
                None => sso::sign_in_providers(&state, None)?,
            };
            Ok(Responses::new(response))
        }
    })
}

fn start_sign_in(state: Arc<ApiState>) -> Handled<Auth> {
    POST_SSO_START.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            require_origin(&state, &req.raw().headers)?;
            let body: SsoStartRequest = req.payload;
            let (provider, tenant) = if body.provider == "server" {
                let tenant = match body.tenant {
                    Some(tenant) => {
                        let context = state.tenant_context(&tenant, false).await?;
                        if !context.access.uses_server() {
                            return Err(forbidden(
                                "provider-not-offered",
                                "this tenant doesn't accept the server's sign-in",
                            ));
                        }
                        Some(tenant)
                    }
                    None => None,
                };
                (state.server_provider.clone(), tenant)
            } else {
                let tenant = body.tenant.ok_or_else(|| {
                    bad_request("tenant-required", "a tenant provider needs the tenant")
                })?;
                let context = state.tenant_context(&tenant, false).await?;
                let id = body
                    .provider
                    .split_once('/')
                    .map(|(_, id)| id.to_owned())
                    .unwrap_or_else(|| body.provider.clone());
                let provider = sso::tenant_provider(&state, &context, &id)?.ok_or_else(|| {
                    problem(
                        StatusCode::NOT_FOUND,
                        "provider-not-found",
                        "the tenant has no such provider",
                    )
                })?;
                (provider, Some(tenant))
            };
            let started = sso::start(
                &state,
                &provider,
                tenant.as_ref(),
                &body.return_to,
                body.approval,
            )
            .await?;
            let location = match started.redirect {
                saml::Dispatch::Redirect(url) => url.to_string(),
                _ => {
                    return Err(internal(
                        "the identity provider needs a form post, which isn't supported",
                    ));
                }
            };
            let cookies = [binding_cookie(&started.binding_secret)];
            Ok(Responses::raw(redirect(&location, &cookies)?))
        }
    })
}

fn callback(state: Arc<ApiState>) -> Handled<Auth> {
    GET_SSO_CALLBACK.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            let query: SsoCallbackQuery = req.query;
            if let Some(error) = query.error {
                return Err(unauthorized_code(
                    "idp-rejected",
                    format!("the identity provider said: {error}"),
                ));
            }
            let code = query
                .code
                .ok_or_else(|| bad_request("invalid-response", "the response has no code"))?;
            let state_param = query
                .state
                .ok_or_else(|| bad_request("invalid-response", "the response has no state"))?;
            let signed = sso::callback(
                &state,
                &code,
                &state_param,
                binding_secret(&headers).as_deref(),
            )
            .await?;
            Ok(Responses::raw(finish(&state, signed).await?))
        }
    })
}

fn acs(state: Arc<ApiState>) -> Handled<Auth> {
    POST_SSO_ACS.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            let bytes =
                req.payload.collect().await.map_err(|_| {
                    bad_request("invalid-response", "could not read the SAML response")
                })?;
            let form: BTreeMap<String, String> = url::form_urlencoded::parse(&bytes)
                .map(|(key, value)| (key.into_owned(), value.into_owned()))
                .collect();
            let relay = form
                .get("RelayState")
                .ok_or_else(|| bad_request("invalid-response", "the response has no RelayState"))?;
            let saml = form.get("SAMLResponse").ok_or_else(|| {
                bad_request("invalid-response", "the response has no SAMLResponse")
            })?;
            let signed = sso::acs(&state, relay, saml, binding_secret(&headers).as_deref()).await?;
            Ok(Responses::raw(finish(&state, signed).await?))
        }
    })
}

/// Turns a finished sign-in into its result: an approval's signed-in state, or a session.
async fn finish(
    state: &ApiState,
    mut signed: SignedIn,
) -> Result<http::Response<Body>, Errors<()>> {
    signed.identity.via_server = signed.provider.identity == state.server_provider.identity;
    let clear = clear_cookie(BINDING_COOKIE, "None");
    if let Some(approval) = signed.approval.clone() {
        let secret = approvals::signed_in(state, &approval, &signed).await?;
        let location = format!(
            "{}/approvals/{approval}",
            state.base_url().trim_end_matches('/')
        );
        return redirect(&location, &[clear, approval_cookie(&secret)]);
    }
    let origin = match (&signed.tenant, signed.provider.id == "server") {
        (Some(tenant), true) => {
            let context = state.tenant_context(tenant, false).await?;
            if !sso::accepts_identity(&context.access, &signed.identity) {
                return Err(forbidden(
                    "not-granted",
                    "this sign-in isn't granted access to this tenant",
                ));
            }
            format!("server@{tenant}")
        }
        (Some(tenant), false) => {
            let context = state.tenant_context(tenant, false).await?;
            if !sso::accepts_identity(&context.access, &signed.identity) {
                return Err(forbidden(
                    "not-granted",
                    "this sign-in isn't granted access to this tenant",
                ));
            }
            format!("{tenant}/{}", signed.provider.id)
        }
        (None, true) => {
            if !state.login_allows(&signed.identity) {
                return Err(forbidden(
                    "login-denied",
                    "this sign-in isn't allowed to sign in to the server; use your organisation's sign-in link",
                ));
            }
            "server".to_owned()
        }
        (None, false) => {
            return Err(bad_request(
                "tenant-required",
                "a tenant provider signs in through its tenant's start URL",
            ));
        }
    };
    let secret = sessions::create(
        state,
        &signed.identity,
        &origin,
        None,
        signed.idp_refresh_token.as_deref(),
    )
    .await?;
    let location = safe_location(state, &signed.return_to);
    redirect(&location, &[session_cookie(&secret), clear])
}

fn safe_location(state: &ApiState, path: &str) -> String {
    format!("{}{path}", state.base_url().trim_end_matches('/'))
}

fn metadata(state: Arc<ApiState>) -> Handled<Auth> {
    GET_SSO_METADATA.handle_with((PublicLayer,), move |_req| {
        let state = Arc::clone(&state);
        async move {
            let xml = sso::sp_metadata(&state)?;
            let response = build(
                StatusCode::OK,
                &[("content-type", "application/samlmetadata+xml")],
                xml.into_bytes(),
            );
            Ok(Responses::raw(response))
        }
    })
}

fn get_session(state: Arc<ApiState>) -> Handled<Auth> {
    let layer = SessionLayer::new(&state);
    GET_SESSION.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &Caller = req.provided.get();
            let session = caller.session().ok_or_else(|| {
                unauthorized_code("session-required", "this endpoint needs a session")
            })?;
            let record = state
                .depot
                .session_get(session)
                .await
                .map_err(internal)?
                .ok_or_else(|| unauthorized_code("session-revoked", "this session has ended"))?;
            let identity = sessions::identity_of(&record, &state.server_provider.identity);
            let via_server = caller.via_server();
            Ok(Responses::new(SessionInfo {
                provider: identity.provider.clone(),
                subject: identity.subject.clone(),
                email: identity
                    .email
                    .as_deref()
                    .and_then(|email| mttx_domain::Email::parse(email).ok()),
                claims_checked_at: record.claims_checked_at,
                via_server,
                server_provider: api_kind(&state.server_sign_in.kind),
                can_create_tenants: via_server && state.login_allows(&identity),
            }))
        }
    })
}

fn api_kind(kind: &ServerProviderKind) -> ApiServerKind {
    match kind {
        ServerProviderKind::MattraxSso { .. } => ApiServerKind::MattraxSso,
        ServerProviderKind::Oidc { .. } => ApiServerKind::Oidc,
        ServerProviderKind::Saml { .. } => ApiServerKind::Saml,
    }
}

fn delete_session(state: Arc<ApiState>) -> Handled<Auth> {
    let layer = SessionLayer::new(&state);
    DELETE_SESSION.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let caller: &Caller = req.provided.get();
            if let Some(session) = caller.session() {
                sessions::revoke(&state, session).await?;
            }
            Ok(Responses::new(()))
        }
    })
}

fn get_approval(state: Arc<ApiState>) -> Handled<Auth> {
    GET_APPROVAL.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            let approval: ApprovalPath = req.path;
            let context: ApprovalContext = approvals::context(
                &state,
                &approval.approval,
                approval_secret(&headers).as_deref(),
            )
            .await?;
            Ok(Responses::new(context))
        }
    })
}

fn post_approval(state: Arc<ApiState>) -> Handled<Auth> {
    POST_APPROVAL.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            require_origin(&state, &headers)?;
            let path: ApprovalPath = req.path;
            let decision: ApprovalDecision = req.payload;
            let outcome: ApprovalState = approvals::decide(
                &state,
                &path.approval,
                approval_secret(&headers).as_deref(),
                decision.decision,
                &decision.user_code,
                decision.device_user,
            )
            .await?;
            Ok(Responses::new(outcome))
        }
    })
}

fn device_authorization(state: Arc<ApiState>) -> Handled<OAuth> {
    POST_OAUTH_DEVICE_AUTHORIZATION.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let body: DeviceAuthorizationRequest = req.payload;
            let authorization: DeviceAuthorization =
                approvals::create_cli(&state, body.tenant).await?;
            Ok(Responses::new(authorization))
        }
    })
}

fn token(state: Arc<ApiState>) -> Handled<OAuth> {
    POST_OAUTH_TOKEN.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            let method = req.raw().method.clone();
            let uri = req.raw().uri.clone();
            let bytes =
                req.payload.collect().await.map_err(|_| {
                    bad_request("invalid-request", "could not read the token request")
                })?;
            let form: BTreeMap<String, String> = url::form_urlencoded::parse(&bytes)
                .map(|(key, value)| (key.into_owned(), value.into_owned()))
                .collect();
            let response = match token_inner(&state, &headers, &method, &uri, &form).await {
                Ok(token) => json(
                    StatusCode::OK,
                    &serde_json::json!({ "access_token": token, "token_type": "DPoP" }),
                ),
                Err(error) => error_response(error),
            };
            Ok(Responses::raw(response))
        }
    })
}

async fn token_inner(
    state: &ApiState,
    headers: &http::HeaderMap,
    method: &http::Method,
    uri: &http::Uri,
    form: &BTreeMap<String, String>,
) -> Result<String, PollError> {
    if form.get("grant_type").map(String::as_str)
        != Some("urn:ietf:params:oauth:grant-type:device_code")
    {
        return Err(PollError::InvalidGrant);
    }
    let proof = headers
        .get("dpop")
        .and_then(|value| value.to_str().ok())
        .ok_or(PollError::InvalidGrant)?;
    let url = format!("{}{}", state.base_url().trim_end_matches('/'), uri.path());
    let verified = dpop::verify(proof, method.as_str(), &url, None, state.now())
        .map_err(|_| PollError::InvalidGrant)?;
    let device_code = form.get("device_code").ok_or(PollError::InvalidGrant)?;
    approvals::token(state, device_code, &verified.jkt).await
}

fn json(status: StatusCode, value: &serde_json::Value) -> http::Response<Body> {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    build(status, &[("content-type", "application/json")], body)
}

fn error_response(error: PollError) -> http::Response<Body> {
    let (status, code) = match error {
        PollError::AuthorizationPending => (StatusCode::BAD_REQUEST, "authorization_pending"),
        PollError::AccessDenied => (StatusCode::BAD_REQUEST, "access_denied"),
        PollError::ExpiredToken => (StatusCode::BAD_REQUEST, "expired_token"),
        PollError::InvalidGrant => (StatusCode::BAD_REQUEST, "invalid_grant"),
        PollError::Server(_) => (StatusCode::INTERNAL_SERVER_ERROR, "server_error"),
    };
    json(status, &serde_json::json!({ "error": code }))
}
