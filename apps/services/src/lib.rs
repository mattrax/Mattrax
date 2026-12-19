//! Cloudflare Worker hosting Mattrax's APNs CSR signing service.
//!
//! This crate only targets WebAssembly; the native build is empty so workspace
//! builds and tests do not pull the `worker`/`wasm-bindgen` stack.

#![cfg(target_arch = "wasm32")]

use serde::Serialize;
use serde::de::DeserializeOwned;
use services_api::{
    ApproveRequest, CF_CONNECTING_IP_HEADER, CreateLinkRequest, ErrorResponse, POLL_TOKEN_QUERY,
    SendEmailRequest, VerifyCodeRequest,
};
use services_backend::{
    ApnsLinkStore, ApnsService, Clock, LINK_STATE_EXPIRED, LINK_STATE_PENDING, ServiceError,
};
use worker::{Context, Env, Headers, Method, Request, Response, event};

mod d1;
mod page;
mod platform;

use d1::D1Store;
use platform::{WorkerClock, WorkerEmailSender, WorkerTurnstile, WorkerVendorSigner};

type Service =
    ApnsService<D1Store, WorkerClock, WorkerEmailSender, WorkerTurnstile, WorkerVendorSigner>;

const MAX_BODY_BYTES: usize = 64 * 1024;

#[event(fetch)]
pub async fn fetch(mut req: Request, env: Env, _ctx: Context) -> worker::Result<Response> {
    let method = req.method();
    let path = req.path();
    let segments: Vec<&str> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();

    match (method, segments.as_slice()) {
        (Method::Get, ["health"]) => Ok(health(&env)),
        (Method::Post, ["v1", "apns", "links"]) => create_link(&mut req, &env).await,
        (Method::Post, ["v1", "apns", "links", link_id, "email"]) => {
            send_email(link_id, &mut req, &env).await
        }
        (Method::Post, ["v1", "apns", "links", link_id, "verify"]) => {
            verify_code(link_id, &mut req, &env).await
        }
        (Method::Post, ["v1", "apns", "links", link_id, "approve"]) => {
            approve(link_id, &mut req, &env).await
        }
        (Method::Get, ["v1", "apns", "links", link_id]) => get_link(link_id, &req, &env).await,
        (Method::Get, ["link", link_id]) => link_page(link_id, &env).await,
        _ => Ok(error_response(404, "not_found", "Not found.")),
    }
}

fn build_service(env: &Env) -> Result<Service, String> {
    let db = env
        .d1("DB")
        .map_err(|_| "DB binding is missing".to_string())?;
    let signer = WorkerVendorSigner::from_env(env)?;
    let turnstile_secret = env
        .secret("TURNSTILE_SECRET")
        .map_err(|_| "TURNSTILE_SECRET is not configured".to_string())?
        .to_string();
    if turnstile_secret.trim().is_empty() {
        return Err("TURNSTILE_SECRET is empty".into());
    }
    let email = env
        .send_email("EMAIL")
        .map_err(|_| "EMAIL binding is missing".to_string())?;
    let email_from = env
        .var("EMAIL_FROM")
        .map(|value| value.to_string())
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "no-reply@services.mattrax.app".to_string());
    let public_url = env
        .var("PUBLIC_URL")
        .map(|value| value.to_string())
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "https://services.mattrax.app".to_string());

    Ok(ApnsService::new(
        D1Store::new(db),
        WorkerClock,
        WorkerEmailSender::new(email, email_from),
        WorkerTurnstile::new(turnstile_secret),
        signer,
        public_url,
    ))
}

fn health(env: &Env) -> Response {
    let Ok(signer) = WorkerVendorSigner::from_env(env) else {
        return error_response(503, "unhealthy", "Vendor identity is missing or invalid.");
    };
    let Ok(chain) = services_backend::VendorSigner::chain_pem(&signer) else {
        return error_response(503, "unhealthy", "Vendor certificate chain is invalid.");
    };
    if chain.trim().is_empty() || apple_certs::Certificate::parse_pem_chain(&chain).is_err() {
        return error_response(503, "unhealthy", "Vendor certificate chain is invalid.");
    }
    json_response(200, &serde_json::json!({ "ok": true }))
}

async fn create_link(req: &mut Request, env: &Env) -> worker::Result<Response> {
    let ip = remote_ip(req);
    let request: CreateLinkRequest = match read_json(req).await {
        Ok(request) => request,
        Err(response) => return Ok(response),
    };
    let service = match build_service(env) {
        Ok(service) => service,
        Err(_) => return Ok(service_unavailable()),
    };
    match service.create_link(&request, ip.as_deref()).await {
        Ok(response) => Ok(json_response(200, &response)),
        Err(error) => Ok(service_error_response(error)),
    }
}

async fn send_email(link_id: &str, req: &mut Request, env: &Env) -> worker::Result<Response> {
    let ip = remote_ip(req);
    let request: SendEmailRequest = match read_json(req).await {
        Ok(request) => request,
        Err(response) => return Ok(response),
    };
    let service = match build_service(env) {
        Ok(service) => service,
        Err(_) => return Ok(service_unavailable()),
    };
    match service.send_email(link_id, &request, ip.as_deref()).await {
        Ok(response) => Ok(json_response(200, &response)),
        Err(error) => Ok(service_error_response(error)),
    }
}

async fn verify_code(link_id: &str, req: &mut Request, env: &Env) -> worker::Result<Response> {
    let ip = remote_ip(req);
    let request: VerifyCodeRequest = match read_json(req).await {
        Ok(request) => request,
        Err(response) => return Ok(response),
    };
    let service = match build_service(env) {
        Ok(service) => service,
        Err(_) => return Ok(service_unavailable()),
    };
    match service.verify_code(link_id, &request, ip.as_deref()).await {
        Ok(response) => Ok(json_response(200, &response)),
        Err(error) => Ok(service_error_response(error)),
    }
}

async fn approve(link_id: &str, req: &mut Request, env: &Env) -> worker::Result<Response> {
    let request: ApproveRequest = match read_json(req).await {
        Ok(request) => request,
        Err(response) => return Ok(response),
    };
    let service = match build_service(env) {
        Ok(service) => service,
        Err(_) => return Ok(service_unavailable()),
    };
    match service.approve(link_id, &request).await {
        Ok(response) => Ok(json_response(200, &response)),
        Err(error) => Ok(service_error_response(error)),
    }
}

async fn get_link(link_id: &str, req: &Request, env: &Env) -> worker::Result<Response> {
    let url = match req.url() {
        Ok(url) => url,
        Err(_) => {
            return Ok(error_response(
                400,
                "invalid_request",
                "Invalid request URL.",
            ));
        }
    };
    let poll_token = url
        .query_pairs()
        .find(|(key, _)| key == POLL_TOKEN_QUERY)
        .map(|(_, value)| value.into_owned())
        .unwrap_or_default();
    let service = match build_service(env) {
        Ok(service) => service,
        Err(_) => return Ok(service_unavailable()),
    };
    match service.get_status(link_id, &poll_token).await {
        Ok(response) => Ok(json_response(200, &response)),
        Err(error) => Ok(service_error_response(error)),
    }
}

async fn link_page(link_id: &str, env: &Env) -> worker::Result<Response> {
    let db = match env.d1("DB") {
        Ok(db) => db,
        Err(_) => {
            return Ok(html_response(
                503,
                page::render_message("Service unavailable", "This service is not configured."),
            ));
        }
    };
    let store = D1Store::new(db);
    let now = WorkerClock.now();
    let mut link = match store.link_get(link_id).await {
        Ok(Some(link)) => link,
        Ok(None) => {
            return Ok(html_response(
                404,
                page::render_message("Request not found", "This signing request does not exist."),
            ));
        }
        Err(_) => {
            return Ok(html_response(
                500,
                page::render_message("Something went wrong", "Could not load this request."),
            ));
        }
    };
    if link.state == LINK_STATE_PENDING && now >= link.expires_at {
        let _ = store
            .link_set_state(&link.id, LINK_STATE_EXPIRED, None, now)
            .await;
        link.state = LINK_STATE_EXPIRED.to_string();
    }
    let site_key = env
        .var("TURNSTILE_SITE_KEY")
        .map(|value| value.to_string())
        .unwrap_or_default();
    Ok(html_response(200, page::render_link_page(&link, &site_key)))
}

fn remote_ip(req: &Request) -> Option<String> {
    req.headers()
        .get(CF_CONNECTING_IP_HEADER)
        .ok()
        .flatten()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

async fn read_json<T: DeserializeOwned>(req: &mut Request) -> Result<T, Response> {
    if let Ok(Some(length)) = req.headers().get("content-length") {
        if let Ok(length) = length.trim().parse::<usize>() {
            if length > MAX_BODY_BYTES {
                return Err(error_response(
                    413,
                    "payload_too_large",
                    "Request body is too large.",
                ));
            }
        }
    }
    let body = match req.bytes().await {
        Ok(body) => body,
        Err(_) => {
            return Err(error_response(
                400,
                "invalid_request",
                "Could not read the request body.",
            ));
        }
    };
    if body.len() > MAX_BODY_BYTES {
        return Err(error_response(
            413,
            "payload_too_large",
            "Request body is too large.",
        ));
    }
    serde_json::from_slice(&body)
        .map_err(|_| error_response(400, "invalid_json", "Request body must be valid JSON."))
}

fn service_unavailable() -> Response {
    error_response(503, "service_unavailable", "The service is not configured.")
}

fn service_error_response(error: ServiceError) -> Response {
    json_response(error.status, &error.error_response())
}

fn error_response(status: u16, code: &str, message: impl Into<String>) -> Response {
    json_response(status, &ErrorResponse::new(code, message))
}

fn json_response<T: Serialize>(status: u16, value: &T) -> Response {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| {
        br#"{"code":"internal_error","message":"Could not encode response."}"#.to_vec()
    });
    let headers = Headers::new();
    let _ = headers.set("content-type", "application/json");
    let _ = headers.set("cache-control", "no-store");
    let _ = headers.set("x-content-type-options", "nosniff");
    Response::builder()
        .with_status(status)
        .with_headers(headers)
        .fixed(body)
}

fn html_response(status: u16, html: String) -> Response {
    let headers = Headers::new();
    let _ = headers.set("content-type", "text/html; charset=utf-8");
    let _ = headers.set("cache-control", "no-store");
    let _ = headers.set("x-content-type-options", "nosniff");
    let _ = headers.set("x-frame-options", "DENY");
    let _ = headers.set("referrer-policy", "no-referrer");
    let _ = headers.set(
        "content-security-policy",
        "default-src 'none'; script-src 'self' 'unsafe-inline' https://challenges.cloudflare.com; frame-src https://challenges.cloudflare.com; connect-src 'self'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
    );
    Response::builder()
        .with_status(status)
        .with_headers(headers)
        .fixed(html.into_bytes())
}
