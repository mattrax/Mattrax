use crate::credentials::{Credentials, LockGuard, StoredCredential};
use crate::error::{ApiError, Error};
use mttx_api::{
    AppleApnsCertificateSummary, AppleApnsStatus, ApproveDeploymentRequest,
    CompleteFileUploadRequest, CreateDeploymentRequest, CreateEnrollmentRequest,
    CreateFileDownloadsRequest, CreateFileDownloadsResponse, CreateFileUploadPartsRequest,
    CreateFileUploadPartsResponse, CreateFileUploadsRequest, CreateFileUploadsResponse,
    CreateTenantRequest, CreateTenantResponse, DeploymentList, DeviceAction, DeviceActionType,
    DeviceDetail, DeviceList, DeviceMode, DevicePlatform, DeviceStatus, EnrollmentCreated, Health,
    ImportAppleApnsRequest, MeInfo, OAuthTokenGrant, Problem, PutSecretRequest, SecretList,
    StartAppleApnsRequest, StartAppleApnsResponse, TenantList, UploadedPartInput,
};
use mttx_config::ResolvedConfig;
use mttx_domain::{
    Deployment, DeploymentDetail, DeploymentVersion, Email, FileInfo, SecretName,
    SecretVersionInfo, Sha256, Tenant, TenantId, Timestamp,
};
use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::time::Duration;
pub const CLOUD_URL: &str = "https://api.mattrax.app";
pub struct Client {
    server: String,
    http: reqwest::Client,
    explicit_token: Option<String>,
    credentials: Credentials,
    oidc_token: Option<(String, Timestamp)>,
}
struct Query(Vec<(&'static str, String)>);
impl Query {
    fn new() -> Self {
        Self(Vec::new())
    }
    fn push(mut self, key: &'static str, value: impl Into<String>) -> Self {
        self.0.push((key, value.into()));
        self
    }
    fn push_some<T: ToString>(self, key: &'static str, value: Option<T>) -> Self {
        match value {
            Some(value) => self.push(key, value.to_string()),
            None => self,
        }
    }
    fn render(self, path: &str) -> String {
        if self.0.is_empty() {
            return path.to_owned();
        }
        let query = self
            .0
            .iter()
            .map(|(key, value)| format!("{key}={}", url_escape(value)))
            .collect::<Vec<_>>()
            .join("&");
        format!("{path}?{query}")
    }
}
fn tenant_path(tenant: &TenantId, suffix: &str) -> String {
    format!("/tenants/{tenant}{suffix}")
}
macro_rules! api {
    ($name:ident($($arg:ident: $ty:ty),* $(,)?) -> $ret:ty, GET $path:literal) => {
        pub async fn $name(&mut self $(, $arg: $ty)*) -> Result<$ret, Error> {
            self.get(&format!($path)).await
        }
    };
    ($name:ident($($arg:ident: $ty:ty),* $(,)?) -> $ret:ty, DELETE $path:literal) => {
        pub async fn $name(&mut self $(, $arg: $ty)*) -> Result<$ret, Error> {
            self.delete(&format!($path)).await
        }
    };
    ($name:ident($($arg:ident: $ty:ty),* $(,)?), DELETE $path:literal) => {
        pub async fn $name(&mut self $(, $arg: $ty)*) -> Result<(), Error> {
            self.delete_empty(&format!($path)).await
        }
    };
    ($name:ident($($arg:ident: $ty:ty),* $(,)?) -> $ret:ty, POST $path:literal) => {
        pub async fn $name(&mut self $(, $arg: $ty)*) -> Result<$ret, Error> {
            self.post_empty(&format!($path)).await
        }
    };
    ($name:ident($($arg:ident: $ty:ty),* $(,)?) -> $ret:ty, POST $path:literal, $body:expr) => {
        pub async fn $name(&mut self $(, $arg: $ty)*) -> Result<$ret, Error> {
            self.post(&format!($path), $body).await
        }
    };
    ($name:ident($($arg:ident: $ty:ty),* $(,)?) -> $ret:ty, PUT $path:literal, $body:expr) => {
        pub async fn $name(&mut self $(, $arg: $ty)*) -> Result<$ret, Error> {
            self.put(&format!($path), $body).await
        }
    };
}
impl Client {
    pub fn new(server: impl Into<String>) -> Result<Self, Error> {
        let server = normalise_server(&server.into());
        let credentials = Credentials::load().map_err(Error::Credentials)?;
        install_tls_provider();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()?;
        Ok(Self {
            server,
            http,
            explicit_token: None,
            credentials,
            oidc_token: None,
        })
    }
    pub fn with_token(server: impl Into<String>, token: impl Into<String>) -> Result<Self, Error> {
        let mut client = Self::new(server)?;
        client.explicit_token = Some(token.into());
        Ok(client)
    }
    pub fn server(&self) -> &str {
        &self.server
    }
    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }
    pub fn api_url(&self, path: &str) -> String {
        format!("{}/api/v1{path}", self.server)
    }
    pub fn explicit_token(&self) -> Option<&str> {
        self.explicit_token.as_deref()
    }
    pub fn credentials(&self) -> &Credentials {
        &self.credentials
    }
    pub fn reload_credentials(&mut self) -> Result<(), Error> {
        self.credentials = Credentials::load().map_err(Error::Credentials)?;
        Ok(())
    }
    fn stored_token(&self) -> Option<String> {
        self.credentials
            .get(&self.server)
            .map(|credential| match credential {
                StoredCredential::Session { access_token, .. } => access_token.clone(),
            })
    }
    async fn current_token(&mut self) -> Result<String, Error> {
        if let Some(token) = &self.explicit_token {
            return Ok(token.clone());
        }
        if let Ok(token) = std::env::var("MTTX_TOKEN")
            && !token.trim().is_empty()
        {
            return Ok(token.trim().to_owned());
        }
        if let Some(StoredCredential::Session { .. }) = self.credentials.get(&self.server).cloned()
        {
            self.ensure_session_fresh(false).await?;
            if let Some(token) = self.stored_token() {
                return Ok(token);
            }
        }
        if std::env::var("ACTIONS_ID_TOKEN_REQUEST_URL").is_ok() {
            return self.github_oidc_token().await;
        }
        Err(Error::NotLoggedIn(format!(
            "not signed in to {}; run `mttx auth login`",
            self.server
        )))
    }
    async fn github_oidc_token(&mut self) -> Result<String, Error> {
        if let Some((token, expires_at)) = &self.oidc_token
            && *expires_at > Timestamp::now().add_seconds(30)
        {
            return Ok(token.clone());
        }
        let url = std::env::var("ACTIONS_ID_TOKEN_REQUEST_URL")
            .map_err(|_| Error::Other("ACTIONS_ID_TOKEN_REQUEST_URL is not set".to_owned()))?;
        let request_token = std::env::var("ACTIONS_ID_TOKEN_REQUEST_TOKEN").unwrap_or_default();
        let separator = if url.contains('?') { '&' } else { '?' };
        let audience = format!("{url}{separator}audience={}", self.server);
        let response = self
            .http
            .get(audience)
            .bearer_auth(request_token)
            .header("accept", "application/json")
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(Error::Other(format!(
                "GitHub Actions OIDC request failed with {}",
                response.status()
            )));
        }
        let value: serde_json::Value = response.json().await?;
        let token = value
            .get("value")
            .and_then(|value| value.as_str())
            .ok_or_else(|| Error::Other("GitHub OIDC response has no value".to_owned()))?
            .to_owned();
        self.oidc_token = Some((token.clone(), Timestamp::now().add_minutes(5)));
        Ok(token)
    }
    async fn ensure_session_fresh(&mut self, force: bool) -> Result<(), Error> {
        let session = |credentials: &Credentials| match credentials.get(&self.server) {
            Some(StoredCredential::Session {
                access_expires_at,
                refresh_token,
                ..
            }) => Some((*access_expires_at, refresh_token.clone())),
            _ => None,
        };
        let Some((access_expires_at, _)) = session(&self.credentials) else {
            return Ok(());
        };
        if !force && access_expires_at > Timestamp::now().add_seconds(60) {
            return Ok(());
        }
        let _guard = LockGuard::acquire(&self.server).map_err(Error::Credentials)?;
        let mut disk = Credentials::load().map_err(Error::Credentials)?;
        let Some((access_expires_at, refresh_token)) = session(&disk) else {
            self.credentials = disk;
            return Ok(());
        };
        if !force && access_expires_at > Timestamp::now().add_seconds(60) {
            self.credentials = disk;
            return Ok(());
        }
        if refresh_token.is_empty() {
            return Err(Error::Credentials(
                "stored session has no refresh token".to_owned(),
            ));
        }
        let response = self
            .oauth_post(
                "/oauth/token",
                &[
                    ("grant_type", "refresh_token"),
                    ("refresh_token", refresh_token.as_str()),
                    ("client_id", "mttx-cli"),
                ],
            )
            .await?;
        if !response.status().is_success() {
            let error = parse_oauth_error(response).await;
            if error.contains("invalid_grant") {
                disk.remove(&self.server);
                let _ = disk.save();
                self.credentials = disk;
                return Err(Error::NotLoggedIn(format!(
                    "your session was revoked; sign in again with `mttx auth login --server {}`",
                    self.server
                )));
            }
            return Err(Error::Other(error));
        }
        let tokens: OAuthTokenGrant = response.json().await?;
        let refresh_token = tokens
            .refresh_token
            .ok_or_else(|| Error::Other("the server did not return a refresh token".to_owned()))?;
        let email = match disk.get(&self.server) {
            Some(credential) => credential.email().clone(),
            None => Email::parse("unknown@invalid").map_err(|e| Error::Other(e.to_string()))?,
        };
        let now = Timestamp::now();
        disk.insert(
            self.server.clone(),
            StoredCredential::Session {
                email,
                access_token: tokens.access_token,
                refresh_token,
                access_expires_at: now.add_seconds(i64::try_from(tokens.expires_in).unwrap_or(900)),
                refresh_expires_at: now.add_days(30),
            },
        );
        disk.save().map_err(Error::Credentials)?;
        self.credentials = disk;
        Ok(())
    }
    async fn send_json<T: DeserializeOwned, B: Serialize + ?Sized>(
        &mut self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> Result<T, Error> {
        let response = self.send_raw(method, path, body).await?;
        let bytes = response.bytes().await?;
        let slice: &[u8] = if bytes.is_empty() { b"null" } else { &bytes };
        serde_json::from_slice(slice).map_err(Error::Json)
    }
    async fn send_raw<B: Serialize + ?Sized>(
        &mut self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> Result<reqwest::Response, Error> {
        let mut retried = false;
        loop {
            let token = self.current_token().await?;
            let mut builder = self
                .http
                .request(method.clone(), self.api_url(path))
                .header("accept", "application/json")
                .bearer_auth(token);
            if let Some(body) = body {
                builder = builder.json(body);
            }
            let response = builder.send().await?;
            if response.status() == StatusCode::UNAUTHORIZED
                && !retried
                && self.explicit_token.is_none()
                && std::env::var("MTTX_TOKEN").is_err()
                && matches!(
                    self.credentials.get(&self.server),
                    Some(StoredCredential::Session { .. })
                )
            {
                retried = true;
                self.ensure_session_fresh(true).await?;
                continue;
            }
            if response.status().is_success() {
                return Ok(response);
            }
            let status = response.status();
            let problem = parse_problem(response).await?;
            return Err(Error::Api(Box::new(ApiError { status, problem })));
        }
    }
    async fn send_empty<B: Serialize + ?Sized>(
        &mut self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> Result<(), Error> {
        let response = self.send_raw(method, path, body).await?;
        let _ = response.bytes().await?;
        Ok(())
    }
    async fn get<T: DeserializeOwned>(&mut self, path: &str) -> Result<T, Error> {
        self.send_json::<T, ()>(Method::GET, path, None).await
    }
    async fn delete<T: DeserializeOwned>(&mut self, path: &str) -> Result<T, Error> {
        self.send_json::<T, ()>(Method::DELETE, path, None).await
    }
    async fn post<T: DeserializeOwned>(
        &mut self,
        path: &str,
        body: &impl Serialize,
    ) -> Result<T, Error> {
        self.send_json(Method::POST, path, Some(body)).await
    }
    async fn post_empty<T: DeserializeOwned>(&mut self, path: &str) -> Result<T, Error> {
        self.send_json::<T, ()>(Method::POST, path, None).await
    }
    async fn put<T: DeserializeOwned>(
        &mut self,
        path: &str,
        body: &impl Serialize,
    ) -> Result<T, Error> {
        self.send_json(Method::PUT, path, Some(body)).await
    }
    async fn delete_empty(&mut self, path: &str) -> Result<(), Error> {
        self.send_empty::<()>(Method::DELETE, path, None).await
    }
    pub async fn health(&mut self) -> Result<Health, Error> {
        let response = self
            .http
            .get(self.api_url("/health"))
            .header("accept", "application/json")
            .send()
            .await?;
        let status = response.status();
        let bytes = response.bytes().await?;
        if status.is_success() {
            return serde_json::from_slice::<Health>(&bytes).map_err(Error::Json);
        }
        if status == StatusCode::SERVICE_UNAVAILABLE
            && let Ok(health) = serde_json::from_slice::<Health>(&bytes)
        {
            return Ok(health);
        }
        let problem = parse_problem_bytes(status, &bytes)?;
        Err(Error::Api(Box::new(ApiError { status, problem })))
    }
    async fn oauth_post(
        &self,
        path: &str,
        form: &[(&str, &str)],
    ) -> Result<reqwest::Response, Error> {
        self.http
            .post(format!("{}{path}", self.server))
            .header("accept", "application/json")
            .form(form)
            .send()
            .await
            .map_err(Error::from)
    }
    async fn oauth_post_ok(
        &self,
        path: &str,
        form: &[(&str, &str)],
    ) -> Result<reqwest::Response, Error> {
        let response = self.oauth_post(path, form).await?;
        if !response.status().is_success() {
            return Err(Error::Other(parse_oauth_error(response).await));
        }
        Ok(response)
    }
    pub async fn oauth_device_authorize(
        &mut self,
        client_id: &str,
        scope: &str,
    ) -> Result<DeviceAuthorization, Error> {
        let response = self
            .oauth_post_ok(
                "/oauth/device_authorization",
                &[("client_id", client_id), ("scope", scope)],
            )
            .await?;
        Ok(response.json().await?)
    }
    pub async fn oauth_device_token(
        &mut self,
        client_id: &str,
        device_code: &str,
    ) -> Result<DeviceTokenOutcome, Error> {
        let response = self
            .oauth_post(
                "/oauth/token",
                &[
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                    ("device_code", device_code),
                    ("client_id", client_id),
                ],
            )
            .await?;
        if response.status().is_success() {
            return Ok(DeviceTokenOutcome::Granted(response.json().await?));
        }
        let value: serde_json::Value = response.json().await.unwrap_or_default();
        match value.get("error").and_then(|v| v.as_str()) {
            Some("authorization_pending") => Ok(DeviceTokenOutcome::Pending),
            Some("slow_down") => Ok(DeviceTokenOutcome::SlowDown),
            Some("access_denied") => Ok(DeviceTokenOutcome::Denied),
            Some("expired_token") => Ok(DeviceTokenOutcome::Expired),
            Some(other) => Err(Error::Other(format!(
                "{}: {}",
                other,
                value
                    .get("error_description")
                    .and_then(|v| v.as_str())
                    .unwrap_or("OAuth error")
            ))),
            None => Err(Error::Other("invalid OAuth token response".to_owned())),
        }
    }
    pub async fn oauth_exchange_code(
        &mut self,
        client_id: &str,
        code: &str,
        redirect_uri: &str,
        code_verifier: &str,
    ) -> Result<OAuthTokenGrant, Error> {
        let response = self
            .oauth_post_ok(
                "/oauth/token",
                &[
                    ("grant_type", "authorization_code"),
                    ("code", code),
                    ("redirect_uri", redirect_uri),
                    ("client_id", client_id),
                    ("code_verifier", code_verifier),
                ],
            )
            .await?;
        Ok(response.json().await?)
    }
    pub async fn oauth_revoke(&mut self, client_id: &str, token: &str) -> Result<(), Error> {
        self.oauth_post_ok(
            "/oauth/revoke",
            &[("token", token), ("client_id", client_id)],
        )
        .await?;
        Ok(())
    }
    pub async fn get_me(&mut self) -> Result<MeInfo, Error> {
        self.get("/me").await
    }
    pub async fn list_tenants(&mut self, include_deleted: bool) -> Result<TenantList, Error> {
        let path = if include_deleted {
            "/tenants?include_deleted=true"
        } else {
            "/tenants"
        };
        self.get(path).await
    }
    api!(create_tenant(name: String, owner_email: Option<Email>) -> CreateTenantResponse, POST "/tenants", &CreateTenantRequest { name, owner_email });
    api!(get_tenant(id: &TenantId) -> Tenant, GET "/tenants/{id}");
    api!(delete_tenant(id: &TenantId) -> Tenant, DELETE "/tenants/{id}");
    api!(restore_tenant(id: &TenantId) -> Tenant, POST "/tenants/{id}/restore");
    pub async fn list_secrets(
        &mut self,
        tenant: &TenantId,
        include_deleted: bool,
    ) -> Result<SecretList, Error> {
        let path = tenant_path(
            tenant,
            if include_deleted {
                "/secrets?include_deleted=true"
            } else {
                "/secrets"
            },
        );
        self.get(&path).await
    }
    api!(put_secret(tenant: &TenantId, name: &SecretName, value: &str) -> SecretVersionInfo, PUT "/tenants/{tenant}/secrets/{name}", &PutSecretRequest { value: value.to_owned() });
    api!(delete_secret(tenant: &TenantId, name: &SecretName), DELETE "/tenants/{tenant}/secrets/{name}");
    api!(create_deployment(tenant: &TenantId, config: ResolvedConfig, message: Option<String>) -> Deployment, POST "/tenants/{tenant}/deployments", &CreateDeploymentRequest { config, message });
    pub async fn list_deployments(
        &mut self,
        tenant: &TenantId,
        limit: Option<u32>,
        cursor: Option<DeploymentVersion>,
    ) -> Result<DeploymentList, Error> {
        let path = Query::new()
            .push_some("limit", limit)
            .push_some("cursor", cursor)
            .render(&tenant_path(tenant, "/deployments"));
        self.get(&path).await
    }
    api!(get_deployment(tenant: &TenantId, version: DeploymentVersion) -> DeploymentDetail, GET "/tenants/{tenant}/deployments/{version}");
    api!(get_deployment_config(tenant: &TenantId, version: DeploymentVersion) -> ResolvedConfig, GET "/tenants/{tenant}/deployments/{version}/config");
    api!(approve_deployment(tenant: &TenantId, version: DeploymentVersion, force: bool) -> Deployment, POST "/tenants/{tenant}/deployments/{version}/approve", &ApproveDeploymentRequest { force: force.then_some(true) });
    api!(promote_deployment(tenant: &TenantId, version: DeploymentVersion) -> Deployment, POST "/tenants/{tenant}/deployments/{version}/promote");
    api!(create_file_uploads(tenant: &TenantId, files: Vec<mttx_api::FileUploadSpec>) -> CreateFileUploadsResponse, POST "/tenants/{tenant}/files/uploads", &CreateFileUploadsRequest { files });
    api!(create_file_upload_parts(tenant: &TenantId, upload_id: &str, parts: Vec<u32>) -> CreateFileUploadPartsResponse, POST "/tenants/{tenant}/files/uploads/{upload_id}/parts", &CreateFileUploadPartsRequest { parts });
    api!(complete_file_upload(tenant: &TenantId, upload_id: &str, parts: Vec<UploadedPartInput>) -> FileInfo, POST "/tenants/{tenant}/files/uploads/{upload_id}/complete", &CompleteFileUploadRequest { parts });
    api!(abort_file_upload(tenant: &TenantId, upload_id: &str), DELETE "/tenants/{tenant}/files/uploads/{upload_id}");
    api!(create_file_downloads(tenant: &TenantId, hashes: Vec<Sha256>) -> CreateFileDownloadsResponse, POST "/tenants/{tenant}/files/downloads", &CreateFileDownloadsRequest { sha256: hashes });
    pub async fn list_devices(
        &mut self,
        tenant: &TenantId,
        platform: Option<DevicePlatform>,
        mode: Option<DeviceMode>,
        state: Option<DeviceStatus>,
        search: Option<String>,
        limit: Option<u32>,
        cursor: Option<String>,
    ) -> Result<DeviceList, Error> {
        let platform = platform.map(|value| match value {
            DevicePlatform::Android => "android",
            DevicePlatform::Apple => "apple",
        });
        let mode = mode.map(|value| match value {
            DeviceMode::DeviceOwner => "device_owner",
            DeviceMode::WorkProfile => "work_profile",
        });
        let state = state.map(|value| match value {
            DeviceStatus::Enrolling => "enrolling",
            DeviceStatus::Enrolled => "enrolled",
            DeviceStatus::Unenrolling => "unenrolling",
            DeviceStatus::Unenrolled => "unenrolled",
            DeviceStatus::UnenrollUnconfirmed => "unenroll_unconfirmed",
            DeviceStatus::Revoked => "revoked",
        });
        let path = Query::new()
            .push_some("platform", platform)
            .push_some("mode", mode)
            .push_some("state", state)
            .push_some("search", search)
            .push_some("limit", limit)
            .push_some("cursor", cursor)
            .render(&tenant_path(tenant, "/devices"));
        self.get(&path).await
    }
    api!(get_device(tenant: &TenantId, device: &str) -> DeviceDetail, GET "/tenants/{tenant}/devices/{device}");
    api!(create_device_action(tenant: &TenantId, device: &str, action_type: DeviceActionType) -> DeviceAction, POST "/tenants/{tenant}/devices/{device}/actions", &action_type);
    api!(get_device_action(tenant: &TenantId, device: &str, action: &str) -> DeviceAction, GET "/tenants/{tenant}/devices/{device}/actions/{action}");
    api!(cancel_device_action(tenant: &TenantId, device: &str, action: &str) -> DeviceAction, DELETE "/tenants/{tenant}/devices/{device}/actions/{action}");
    api!(delete_device(tenant: &TenantId, device: &str), DELETE "/tenants/{tenant}/devices/{device}");
    api!(create_enrollment(tenant: &TenantId, platform: DevicePlatform, expires_in_seconds: Option<u32>) -> EnrollmentCreated, POST "/tenants/{tenant}/enrollments", &CreateEnrollmentRequest { platform, expires_in_seconds });
    api!(start_apple_apns_request(tenant: &TenantId, apple_id: &str) -> StartAppleApnsResponse, POST "/tenants/{tenant}/apple/apns/requests", &StartAppleApnsRequest { apple_id: apple_id.to_owned() });
    api!(import_apple_apns(tenant: &TenantId, request: &ImportAppleApnsRequest) -> AppleApnsCertificateSummary, POST "/tenants/{tenant}/apple/apns/import", request);
    api!(get_apple_apns(tenant: &TenantId) -> AppleApnsStatus, GET "/tenants/{tenant}/apple/apns");
}
fn url_escape(input: &str) -> String {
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
#[derive(Clone, Debug, Deserialize)]
pub struct DeviceAuthorization {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    #[serde(default)]
    pub verification_uri_complete: Option<String>,
    pub expires_in: u64,
    pub interval: u64,
}
#[derive(Debug)]
pub enum DeviceTokenOutcome {
    Granted(OAuthTokenGrant),
    Pending,
    SlowDown,
    Denied,
    Expired,
}
async fn parse_oauth_error(response: reqwest::Response) -> String {
    let status = response.status();
    match response.json::<serde_json::Value>().await {
        Ok(value) => {
            let error = value
                .get("error")
                .and_then(|value| value.as_str())
                .unwrap_or("oauth_error");
            let detail = value
                .get("error_description")
                .or_else(|| value.get("detail"))
                .and_then(|value| value.as_str())
                .unwrap_or(status.canonical_reason().unwrap_or("request failed"));
            format!("oauth:{error}:{detail}")
        }
        Err(_) => format!("oauth:http-error:{status}"),
    }
}
pub fn normalise_server(server: &str) -> String {
    let trimmed = server.trim().trim_end_matches('/');
    trimmed
        .strip_suffix("/api/v1")
        .unwrap_or(trimmed)
        .to_owned()
}
async fn parse_problem(response: reqwest::Response) -> Result<Problem, Error> {
    let status = response.status();
    let bytes = response.bytes().await?;
    parse_problem_bytes(status, &bytes)
}
fn parse_problem_bytes(status: StatusCode, bytes: &[u8]) -> Result<Problem, Error> {
    if let Ok(problem) = serde_json::from_slice::<Problem>(bytes) {
        return Ok(problem);
    }
    let detail = String::from_utf8_lossy(bytes).trim().to_owned();
    Ok(Problem::new(
        status,
        "http-error",
        if detail.is_empty() {
            status
                .canonical_reason()
                .unwrap_or("request failed")
                .to_owned()
        } else {
            detail
        },
    ))
}
#[allow(deprecated)]
fn install_tls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}
