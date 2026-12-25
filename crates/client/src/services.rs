//! Mattrax Cloud Services: the Mattrax account's device sign-in, the ID tokens
//! it mints for servers, and tenant creation grants.

use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::{HeaderValue, Method, StatusCode};
use mttx_domain::TenantId;
use mttx_egress::{Policy, Request, Response};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::client::{header_value, json_request, normalise_server, parse_url};
use crate::context::Context;
use crate::error::Error;

/// Mattrax Cloud Services. Only debug builds may point elsewhere, with `MATTRAX_SERVICES_URL`.
pub const DEFAULT_SERVICES_URL: &str = "https://mattrax.app";

/// Cloud Services' URL from `MATTRAX_SERVICES` (`on` or `off`, default `on`) and
/// `MATTRAX_SERVICES_URL`, which only a debug build reads. `None` means off.
pub fn configured_url(
    debug: bool,
    services: Option<&str>,
    url: Option<&str>,
) -> Result<Option<String>, String> {
    let on = match services.map(str::to_ascii_lowercase).as_deref() {
        None | Some("on") => true,
        Some("off") => false,
        Some(other) => {
            return Err(format!(
                "MATTRAX_SERVICES must be `on` or `off`, not `{other}`"
            ));
        }
    };
    match url {
        Some(url) if url.eq_ignore_ascii_case("off") => Err(
            "MATTRAX_SERVICES_URL=off is gone: set MATTRAX_SERVICES=off to turn Cloud Services off"
                .to_owned(),
        ),
        Some(_) if !debug => Err(format!(
            "MATTRAX_SERVICES_URL is only read by debug builds; release builds always use {DEFAULT_SERVICES_URL} (set MATTRAX_SERVICES=off to turn Cloud Services off)"
        )),
        Some(url) => Ok(on.then(|| url.trim_end_matches('/').to_owned())),
        None => Ok(on.then(|| DEFAULT_SERVICES_URL.to_owned())),
    }
}

/// The OAuth client ID `mttx` signs in to Cloud Services as.
pub const CLIENT_ID: &str = "mttx";

/// A started device sign-in to a Mattrax account (RFC 8628).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct AccountDeviceCode {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    #[serde(default)]
    pub verification_uri_complete: Option<String>,
    pub expires_in: u64,
    #[serde(default = "default_interval")]
    pub interval: u64,
}

fn default_interval() -> u64 {
    5
}

/// Why a poll of the account device sign-in returned no token.
#[derive(Debug)]
pub enum AccountPollError {
    Pending,
    SlowDown,
    Expired,
    Denied,
    Failed(Error),
}

#[derive(Deserialize)]
struct DeviceToken {
    access_token: String,
}

#[derive(Deserialize)]
struct IdToken {
    id_token: String,
}

#[derive(Deserialize)]
struct TenantGrant {
    grant: String,
}

/// Cloud Services at one URL.
pub struct Services {
    url: String,
    context: Context,
}

impl Services {
    pub fn new(url: &str, context: Context) -> Self {
        Self {
            url: normalise_server(url),
            context,
        }
    }

    /// Cloud Services as the context names it, or an error when it is off.
    pub fn from_context(context: &Context) -> Result<Self, Error> {
        let url = context.services_url.as_deref().ok_or_else(|| {
            Error::Other("Mattrax Cloud Services is turned off (MATTRAX_SERVICES=off)".to_owned())
        })?;
        Ok(Self::new(url, context.clone()))
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    async fn post(&self, path: &str, token: Option<&str>, body: &Value) -> Result<Response, Error> {
        let mut request = json_request(Method::POST, &format!("{}{path}", self.url))?;
        request
            .headers
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        if let Some(token) = token {
            request
                .headers
                .insert(AUTHORIZATION, header_value(&format!("Bearer {token}"))?);
        }
        request.body = serde_json::to_vec(body)?.into();
        self.send(request).await
    }

    async fn send(&self, request: Request) -> Result<Response, Error> {
        self.context
            .egress
            .send(Policy::Trusted, request)
            .await
            .map_err(Error::Http)
    }

    /// Starts a device sign-in to a Mattrax account.
    pub async fn device_code(&self) -> Result<AccountDeviceCode, Error> {
        let response = self
            .post(
                "/services/auth/device/code",
                None,
                &json!({ "client_id": CLIENT_ID }),
            )
            .await?;
        let mut code: AccountDeviceCode = decode(&response)?;
        code.verification_uri = self.absolute(&code.verification_uri)?;
        code.verification_uri_complete = code
            .verification_uri_complete
            .map(|uri| self.absolute(&uri))
            .transpose()?;
        Ok(code)
    }

    fn absolute(&self, uri: &str) -> Result<String, Error> {
        parse_url(&format!("{}/", self.url))?
            .join(uri)
            .map(String::from)
            .map_err(|error| Error::Other(format!("invalid URL '{uri}': {error}")))
    }

    /// Polls the device sign-in, returning the account's bearer token once approved.
    pub async fn device_token(&self, device_code: &str) -> Result<String, AccountPollError> {
        let response = self
            .post(
                "/services/auth/device/token",
                None,
                &json!({
                    "grant_type": "urn:ietf:params:oauth:grant-type:device_code",
                    "device_code": device_code,
                    "client_id": CLIENT_ID,
                }),
            )
            .await
            .map_err(AccountPollError::Failed)?;
        if response.status.is_success() {
            return decode::<DeviceToken>(&response)
                .map(|token| token.access_token)
                .map_err(AccountPollError::Failed);
        }
        let error = serde_json::from_slice::<Value>(&response.body)
            .ok()
            .and_then(|body| body.get("error").and_then(Value::as_str).map(str::to_owned));
        Err(match error.as_deref() {
            Some("authorization_pending") => AccountPollError::Pending,
            Some("slow_down") => AccountPollError::SlowDown,
            Some("expired_token") => AccountPollError::Expired,
            Some("access_denied") => AccountPollError::Denied,
            _ => AccountPollError::Failed(failure(&response)),
        })
    }

    /// The signed-in account's email address.
    pub async fn account_email(&self, token: &str) -> Result<Option<String>, Error> {
        let mut request = json_request(
            Method::GET,
            &format!("{}/services/auth/get-session", self.url),
        )?;
        request
            .headers
            .insert(AUTHORIZATION, header_value(&format!("Bearer {token}"))?);
        let response = self.send(request).await?;
        let session: Value = decode(&response)?;
        if session.is_null() {
            return Err(Error::AccountSignedOut);
        }
        Ok(session
            .get("user")
            .and_then(|user| user.get("email"))
            .and_then(Value::as_str)
            .map(str::to_owned))
    }

    /// An ID token for the account whose audience is the server at `server`.
    pub async fn id_token(&self, token: &str, server: &str) -> Result<String, Error> {
        let response = self
            .post(
                "/services/api/id-token",
                Some(token),
                &json!({ "audience": normalise_server(server) }),
            )
            .await?;
        decode::<IdToken>(&response).map(|token| token.id_token)
    }

    /// A grant to create `tenant` on the server at `server`.
    pub async fn tenant_grant(
        &self,
        token: &str,
        server: &str,
        tenant: &TenantId,
    ) -> Result<String, Error> {
        let response = self
            .post(
                "/services/api/tenant-grants",
                Some(token),
                &json!({ "server": normalise_server(server), "tenant_id": tenant.as_str() }),
            )
            .await?;
        decode::<TenantGrant>(&response).map(|grant| grant.grant)
    }

    /// Ends the account's session on Cloud Services.
    pub async fn sign_out(&self, token: &str) -> Result<(), Error> {
        let response = self
            .post("/services/auth/sign-out", Some(token), &json!({}))
            .await?;
        if response.status.is_success() {
            Ok(())
        } else {
            Err(failure(&response))
        }
    }
}

fn decode<T: DeserializeOwned>(response: &Response) -> Result<T, Error> {
    if !response.status.is_success() {
        return Err(failure(response));
    }
    serde_json::from_slice(&response.body).map_err(Error::Json)
}

fn failure(response: &Response) -> Error {
    if response.status == StatusCode::UNAUTHORIZED {
        return Error::AccountSignedOut;
    }
    let body = serde_json::from_slice::<Value>(&response.body).unwrap_or(Value::Null);
    let field = |name: &str| body.get(name).and_then(Value::as_str).map(str::to_owned);
    let code = field("code").or_else(|| field("error"));
    if response.status == StatusCode::FORBIDDEN && code.as_deref() == Some("not_allowed") {
        return Error::NotAllowed(field("message").unwrap_or_else(|| {
            "Mattrax Cloud Services doesn't allow your account to do this".to_owned()
        }));
    }
    if code.as_deref() == Some("email_unverified") {
        return Error::Other(
            "your Mattrax account's email address isn't verified; verify it on mattrax.app and try again".to_owned(),
        );
    }
    let message = field("message")
        .or_else(|| field("error_description"))
        .or(code)
        .unwrap_or_else(|| response.status.to_string());
    Error::Other(format!(
        "Mattrax Cloud Services is having an issue, try again: {message}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tear_pbt::test]
    fn only_debug_builds_leave_mattrax_app_and_off_is_always_off(
        debug: bool,
        on: Option<bool>,
        url: Option<String>,
    ) {
        let services = on.map(|on| if on { "on" } else { "off" });
        match configured_url(debug, services, url.as_deref()) {
            Ok(Some(configured)) => {
                assert_ne!(on, Some(false));
                assert!(debug || configured == DEFAULT_SERVICES_URL);
            }
            Ok(None) => assert_eq!(on, Some(false)),
            Err(_) => assert!(url.is_some()),
        }
    }
}
