//! The Auth and OAuth routes (part 02, authority.clone()): sign-in, sessions, handoffs and the
//! device-code grant. The sign-in protocol endpoints sit at the origin root;
//! the JSON routes are mounted under `/api/v1`, and the web UI's routes under
//! `/internal`.

use std::collections::BTreeMap;
use std::sync::Arc;

use mttx_api::{
    Auth, CONFIRM_HANDOFF, ConfirmHandoffRequest, DELETE_SESSION, DENY_HANDOFF, DenyHandoffRequest,
    DeviceAuthorization, DeviceAuthorizationRequest, GET_AUTH_PROVIDERS, GET_HANDOFF, GET_SESSION,
    GET_SSO_CALLBACK, GET_SSO_METADATA, HandoffContext, HandoffOutcome, HandoffPath, Internal,
    OAuth, POST_OAUTH_DEVICE_AUTHORIZATION, POST_OAUTH_TOKEN, POST_SSO_ACS, POST_SSO_START,
    PostOAuthTokenError, Protocol, SessionInfo, SignInProvidersQuery, SignInProvidersResponse,
    SsoCallbackQuery, SsoStartRequest, TokenResponse,
};
use mttx_config_schema::MATTRAX_PROVIDER;
use mttx_domain::audit::RequestOrigin;
use ruse::{Body, Errors, Group, Handled, PeerAddr, Responses, StatusCode};
use ruse_openapi::OpenAPI;

use crate::http::domains::windows_discovery::email_domain;
use crate::http::handlers::branding::tenant_branding;
use crate::http::handlers::handlers_files;
use crate::http::origin::client_origin;
use crate::http::sign_in::auth::{
    NOT_GRANTED, PublicLayer, SESSION_COOKIE, SessionLayer, cookie, record_sign_in_refused,
    record_signed_in,
};
use crate::http::sign_in::handoffs::{self, HANDOFF_COOKIE};
use crate::http_util::build;
use crate::http_util::{bad_request, forbidden, internal, problem, unauthorized_code};
use crate::identity::dpop;
use crate::identity::handoff_machine::{CLI_TTL_SECONDS, Decision};
use crate::identity::sessions;
use crate::identity::sign_in::Origin;
use crate::identity::sso::{self, BINDING_COOKIE, SignedIn};
use crate::state::ApiState;
use mttx_api::access::Caller;

pub fn sso_protocol(state: Arc<ApiState>) -> Group<Protocol> {
    Group::<Protocol>::new()
        .annotate(OpenAPI::Description(
            "Sign-in protocol endpoints identity providers call. Register these URLs with each identity provider.",
        ))
        .with(callback(Arc::clone(&state)))
        .with(acs(Arc::clone(&state)))
        .with(metadata(state))
}

pub fn web_ui(state: Arc<ApiState>) -> Group<Internal> {
    handlers_files::blob_endpoints(Arc::clone(&state)).into_iter().fold(
        Group::<Internal>::new()
            .annotate(OpenAPI::Description(
                "Web UI routes with no stability promise: starting a sign-in, confirming or denying handoffs, and the signed URLs that receive and serve files when the server stores them on its local filesystem.",
            ))
            .with(start_sign_in(Arc::clone(&state)))
            .with(get_handoff(Arc::clone(&state)))
            .with(confirm_handoff(Arc::clone(&state)))
            .with(deny_handoff(state)),
        |group, endpoint| group.with(endpoint),
    )
}

pub fn auth(state: Arc<ApiState>) -> Group<Auth> {
    Group::<Auth>::new()
        .annotate(OpenAPI::Description("Sign-in options and sessions."))
        .with(get_providers(Arc::clone(&state)))
        .with(get_session(Arc::clone(&state)))
        .with(delete_session(state))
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

fn handoff_cookie(secret: &str) -> String {
    format!(
        "{HANDOFF_COOKIE}={secret}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={}",
        CLI_TTL_SECONDS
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

/// Where a request came from, as the audit log records it.
fn request_origin(
    state: &ApiState,
    peer: Option<PeerAddr>,
    headers: &http::HeaderMap,
) -> Option<RequestOrigin> {
    client_origin(
        peer.map(|PeerAddr(addr)| addr.ip()),
        headers,
        &state.server.origin,
    )
}

fn binding_secret(headers: &http::HeaderMap) -> Option<String> {
    cookie(headers, BINDING_COOKIE)
}

fn handoff_secret(headers: &http::HeaderMap) -> Option<String> {
    cookie(headers, HANDOFF_COOKIE)
}

fn get_providers(state: Arc<ApiState>) -> Handled<Auth> {
    GET_AUTH_PROVIDERS.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let query: SignInProvidersQuery = req.query;
            let tenant = match query.tenant {
                Some(tenant) => Some(tenant),
                None => match query.email.as_deref().and_then(email_domain) {
                    Some(domain) => state
                        .store
                        .depot
                        .tenant_find_by_domain(&domain)
                        .await
                        .map_err(internal)?
                        .map(|tenant| tenant.id),
                    None => None,
                },
            };
            let response = match tenant {
                Some(tenant) => {
                    let context = state.env().tenant_context(&tenant, false).await?;
                    SignInProvidersResponse {
                        providers: sso::sign_in_providers(&state.env(), Some(&context)),
                        tenant_id: Some(tenant),
                        tenant: Some(tenant_branding(&state, &context.tenant).await?),
                    }
                }
                None => SignInProvidersResponse {
                    providers: sso::sign_in_providers(&state.env(), None),
                    tenant_id: None,
                    tenant: None,
                },
            };
            Ok(Responses::new(response))
        }
    })
}

fn start_sign_in(state: Arc<ApiState>) -> Handled<Internal> {
    POST_SSO_START.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            require_origin(&state, &req.raw().headers)?;
            let body: SsoStartRequest = req.payload;
            let (provider, origin, tenant) = if body.provider == MATTRAX_PROVIDER {
                let mattrax = state.cloud.mattrax.clone().ok_or_else(|| {
                    problem(
                        StatusCode::NOT_FOUND,
                        "provider-not-found",
                        "Mattrax SSO needs Mattrax Cloud Services, which this server has turned off",
                    )
                })?;
                let tenant = match body.tenant {
                    Some(tenant) => {
                        let context = state.env().tenant_context(&tenant, false).await?;
                        if !context.access.offers_mattrax() {
                            return Err(forbidden(
                                "provider-not-offered",
                                "this tenant doesn't accept Mattrax SSO",
                            ));
                        }
                        Some(tenant)
                    }
                    None => None,
                };
                (mattrax, Origin::Mattrax, tenant)
            } else {
                let tenant = body.tenant.ok_or_else(|| {
                    bad_request("tenant-required", "a tenant provider needs the tenant")
                })?;
                let context = state.env().tenant_context(&tenant, false).await?;
                let provider = sso::tenant_provider(&context, &body.provider).ok_or_else(|| {
                    problem(
                        StatusCode::NOT_FOUND,
                        "provider-not-found",
                        "the tenant has no such provider",
                    )
                })?;
                (
                    provider,
                    Origin::Tenant(tenant.clone(), body.provider.clone()),
                    Some(tenant),
                )
            };
            let started = sso::start(
                &state.env(),
                &provider,
                origin,
                tenant.as_ref(),
                &body.return_to,
                body.handoff,
            )
            .await?;
            let cookies = [binding_cookie(&started.binding_secret)];
            Ok(Responses::raw(redirect(started.redirect.as_str(), &cookies)?))
        }
    })
}

fn callback(state: Arc<ApiState>) -> Handled<Protocol> {
    GET_SSO_CALLBACK.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            let origin = request_origin(&state, req.peer_addr(), &headers);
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
                &state.env(),
                &code,
                &state_param,
                binding_secret(&headers).as_deref(),
            )
            .await?;
            Ok(Responses::raw(finish(&state, signed, origin).await?))
        }
    })
}

fn acs(state: Arc<ApiState>) -> Handled<Protocol> {
    POST_SSO_ACS.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            let origin = request_origin(&state, req.peer_addr(), &headers);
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
            let signed = sso::acs(
                &state.env(),
                relay,
                saml,
                binding_secret(&headers).as_deref(),
            )
            .await?;
            Ok(Responses::raw(finish(&state, signed, origin).await?))
        }
    })
}

/// Turns a finished sign-in into its result: a handoff's signed-in state, or a session.
async fn finish(
    state: &ApiState,
    signed: SignedIn,
    origin: Option<RequestOrigin>,
) -> Result<http::Response<Body>, Errors<()>> {
    let clear = clear_cookie(BINDING_COOKIE, "None");
    if let Some(handoff) = signed.handoff.clone() {
        let secret = handoffs::signed_in(state, &handoff, signed.sign_in, origin).await?;
        let location = safe_location(state, &format!("/handoff/{handoff}"));
        return redirect(&location, &[clear, handoff_cookie(&secret)]);
    }
    if let Some(tenant) = &signed.tenant {
        let context = state.env().tenant_context(tenant, false).await?;
        if !sso::accepts_identity(&context.access, &signed.sign_in.identity) {
            record_sign_in_refused(state, tenant, &signed.sign_in, origin, NOT_GRANTED).await?;
            return Err(forbidden("not-granted", NOT_GRANTED));
        }
    }
    record_signed_in(state, signed.tenant.as_ref(), &signed.sign_in, origin).await?;
    let secret = sessions::create(&state.env(), &signed.sign_in, None).await?;
    let location = safe_location(state, &signed.return_to);
    redirect(&location, &[session_cookie(&secret), clear])
}

fn safe_location(state: &ApiState, path: &str) -> String {
    format!("{}{path}", state.base_url().trim_end_matches('/'))
}

fn metadata(state: Arc<ApiState>) -> Handled<Protocol> {
    GET_SSO_METADATA.handle_with((PublicLayer,), move |_req| {
        let state = Arc::clone(&state);
        async move {
            let xml = sso::sp_metadata(&state.env())?;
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
    GET_SESSION.handle_with((layer,), move |req| async move {
        let caller: &Caller = req.provided.get();
        let session = caller.session.as_ref().ok_or_else(|| {
            unauthorized_code("session-required", "this endpoint needs a session")
        })?;
        Ok(Responses::new(SessionInfo {
            actor: caller.identity.actor.clone(),
            claims_checked_at: session.claims_checked_at,
        }))
    })
}

fn delete_session(state: Arc<ApiState>) -> Handled<Auth> {
    let layer = SessionLayer::new(&state);
    DELETE_SESSION.handle_with((layer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let origin = request_origin(&state, req.peer_addr(), &req.raw().headers);
            let caller: &Caller = req.provided.get();
            if let Some(key) = caller
                .session
                .as_ref()
                .and_then(|session| session.key.as_ref())
            {
                sessions::revoke(&state.env(), &key.0, origin).await?;
            }
            Ok(Responses::new(()))
        }
    })
}

fn get_handoff(state: Arc<ApiState>) -> Handled<Internal> {
    GET_HANDOFF.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            let handoff: HandoffPath = req.path;
            let context: HandoffContext = handoffs::context(
                &state,
                &handoff.handoff,
                handoff_secret(&headers).as_deref(),
            )
            .await?;
            Ok(Responses::new(context))
        }
    })
}

fn confirm_handoff(state: Arc<ApiState>) -> Handled<Internal> {
    CONFIRM_HANDOFF.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            require_origin(&state, &headers)?;
            let origin = request_origin(&state, req.peer_addr(), &headers);
            let path: HandoffPath = req.path;
            let body: ConfirmHandoffRequest = req.payload;
            let outcome: HandoffOutcome = handoffs::decide(
                &state,
                &path.handoff,
                handoff_secret(&headers).as_deref(),
                Decision::Confirm,
                &body.user_code,
                body.ownership,
                origin,
            )
            .await?;
            Ok(Responses::new(outcome))
        }
    })
}

fn deny_handoff(state: Arc<ApiState>) -> Handled<Internal> {
    DENY_HANDOFF.handle_with((PublicLayer,), move |req| {
        let state = Arc::clone(&state);
        async move {
            let headers = req.raw().headers.clone();
            require_origin(&state, &headers)?;
            let origin = request_origin(&state, req.peer_addr(), &headers);
            let path: HandoffPath = req.path;
            let body: DenyHandoffRequest = req.payload;
            let outcome: HandoffOutcome = handoffs::decide(
                &state,
                &path.handoff,
                handoff_secret(&headers).as_deref(),
                Decision::Deny,
                &body.user_code,
                None,
                origin,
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
                handoffs::create_cli(&state, body.tenant).await?;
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
            let Ok(bytes) = req.payload.collect().await else {
                return Ok(Responses::raw(json(
                    StatusCode::BAD_REQUEST,
                    &PostOAuthTokenError::InvalidGrant,
                )));
            };
            let form: BTreeMap<String, String> = url::form_urlencoded::parse(&bytes)
                .map(|(key, value)| (key.into_owned(), value.into_owned()))
                .collect();
            let response = match token_inner(&state, &headers, &method, &uri, &form).await {
                Ok(token) => json(StatusCode::OK, &token),
                Err(error) => {
                    let status = if error == PostOAuthTokenError::ServerError {
                        StatusCode::INTERNAL_SERVER_ERROR
                    } else {
                        StatusCode::BAD_REQUEST
                    };
                    json(status, &error)
                }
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
) -> Result<TokenResponse, PostOAuthTokenError> {
    let grant_type = form.get("grant_type").map(String::as_str);
    if grant_type != Some(DEVICE_CODE_GRANT) {
        return Err(PostOAuthTokenError::InvalidGrant);
    }
    let proof = headers
        .get("dpop")
        .and_then(|value| value.to_str().ok())
        .ok_or(PostOAuthTokenError::InvalidGrant)?;
    let url = format!("{}{}", state.base_url().trim_end_matches('/'), uri.path());
    let verified = dpop::verify(proof, method.as_str(), &url, None, state.now())
        .map_err(|_| PostOAuthTokenError::InvalidGrant)?;
    let device_code = form
        .get("device_code")
        .ok_or(PostOAuthTokenError::InvalidGrant)?;
    handoffs::token(state, device_code, &verified.jkt).await
}

const DEVICE_CODE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

fn json(status: StatusCode, value: &impl serde::Serialize) -> http::Response<Body> {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    build(status, &[("content-type", "application/json")], body)
}
