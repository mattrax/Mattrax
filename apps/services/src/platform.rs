//! Cloudflare Workers implementations of the backend traits.

use async_trait::async_trait;
use serde::Deserialize;
use services_backend::{Clock, EmailSender, Turnstile, VendorSigner};
use worker::{
    Date, Env, Fetch, Headers, Method, Request, RequestInit, SendEmail, SendEmailBuilder,
};
use worker::wasm_bindgen::JsValue;

pub struct WorkerClock;

impl Clock for WorkerClock {
    fn now(&self) -> i64 {
        (Date::now().as_millis() / 1000) as i64
    }
}

pub struct WorkerEmailSender {
    binding: SendEmail,
    from: String,
}

impl WorkerEmailSender {
    pub fn new(binding: SendEmail, from: String) -> Self {
        Self { binding, from }
    }
}

#[async_trait(?Send)]
impl EmailSender for WorkerEmailSender {
    async fn send_code(
        &self,
        to: &str,
        code: &str,
        tenant_name: &str,
        verification_url: &str,
    ) -> Result<(), String> {
        let subject = format!("Your Mattrax verification code for {tenant_name}");
        let body = format!(
            "Your verification code for {tenant_name} is: {code}\n\n\
             Open this link to approve the Apple Push certificate request:\n{verification_url}\n\n\
             The code expires in 10 minutes. If you did not request this, ignore this email.\n"
        );
        let builder = SendEmailBuilder::new(&self.from, to, &subject);
        builder.set_text(&body);
        self.binding
            .send_with_builder(&builder)
            .await
            .map(|_| ())
            .map_err(|err| format!("email binding failed: {err:?}"))
    }
}

pub struct WorkerTurnstile {
    secret: String,
}

impl WorkerTurnstile {
    pub fn new(secret: String) -> Self {
        Self { secret }
    }
}

#[derive(Deserialize)]
struct TurnstileResponse {
    success: bool,
}

#[async_trait(?Send)]
impl Turnstile for WorkerTurnstile {
    async fn verify(&self, token: &str, remote_ip: Option<&str>) -> Result<bool, String> {
        let mut init = RequestInit::new();
        init.with_method(Method::Post);
        let headers = Headers::new();
        headers
            .set("content-type", "application/json")
            .map_err(|err| format!("turnstile request headers: {err}"))?;
        init.with_headers(headers);

        let mut body = serde_json::json!({
            "secret": self.secret,
            "response": token,
        });
        if let Some(ip) = remote_ip.filter(|ip| !ip.trim().is_empty()) {
            body["remoteip"] = serde_json::Value::String(ip.to_string());
        }
        let encoded = serde_json::to_string(&body)
            .map_err(|err| format!("turnstile request encoding: {err}"))?;
        init.with_body(Some(JsValue::from_str(&encoded)));

        let request = Request::new_with_init(
            "https://challenges.cloudflare.com/turnstile/v0/siteverify",
            &init,
        )
        .map_err(|err| format!("turnstile request: {err}"))?;
        let mut response = Fetch::Request(request)
            .send()
            .await
            .map_err(|err| format!("turnstile fetch: {err}"))?;
        let verdict: TurnstileResponse = response
            .json()
            .await
            .map_err(|err| format!("turnstile response: {err}"))?;
        Ok(verdict.success)
    }
}

pub struct WorkerVendorSigner {
    cert: String,
    key: String,
}

impl WorkerVendorSigner {
    pub fn from_env(env: &Env) -> Result<Self, String> {
        let cert = env
            .secret("APPLE_VENDOR_CERT")
            .map_err(|_| "APPLE_VENDOR_CERT is not configured".to_string())?
            .to_string();
        let key = env
            .secret("APPLE_VENDOR_KEY")
            .map_err(|_| "APPLE_VENDOR_KEY is not configured".to_string())?
            .to_string();
        if cert.trim().is_empty() || key.trim().is_empty() {
            return Err("vendor certificate or key is empty".into());
        }
        let parsed_cert = apple_certs::Certificate::from_pem(&cert)
            .map_err(|_| "APPLE_VENDOR_CERT is not a valid PEM certificate".to_string())?;
        let parsed_key = apple_certs::PrivateKey::from_pem(&key)
            .map_err(|_| "APPLE_VENDOR_KEY is not a valid PEM private key".to_string())?;
        if !parsed_cert.matches_private_key(&parsed_key) {
            return Err("APPLE_VENDOR_KEY does not match APPLE_VENDOR_CERT".into());
        }
        Ok(Self { cert, key })
    }
}

impl VendorSigner for WorkerVendorSigner {
    fn chain_pem(&self) -> Result<String, String> {
        apple_certs::apple_push_certificate_chain(&self.cert)
            .map_err(|err| format!("vendor chain failed: {err}"))
    }

    fn sign_csr(&self, csr_der: &[u8]) -> Result<Vec<u8>, String> {
        apple_certs::sign_apple_push_csr(csr_der, &self.cert, &self.key)
            .map_err(|err| format!("vendor signing failed: {err}"))
    }
}
