//! Typed-ish HTTP client for the Mattrax API with credential handling.

use std::time::Duration;

use mttx_api::{
    AppleApnsCertificateSummary, AppleApnsStatus, ApproveDeploymentRequest, CloudRedirectResponse,
    CompleteFileUploadRequest, CreateDeploymentRequest, CreateEnrollmentRequest,
    CreateFileDownloadsRequest, CreateFileDownloadsResponse, CreateFileUploadPartsRequest,
    CreateFileUploadPartsResponse, CreateFileUploadsRequest, CreateFileUploadsResponse,
    CreateTenantRequest, CreateTenantResponse, DeploymentList, DeviceAction, DeviceActionType,
    DeviceDetail, DeviceList, DeviceMode, DevicePlatform, DeviceStatus, EnrollmentCreated, Health,
    ImportAppleApnsRequest, ListDeploymentsQuery, ListTenantsQuery, MeInfo, OAuthTokenGrant,
    Problem, PutSecretRequest, SecretList, ServiceOutboxItem, StartAppleApnsRequest,
    StartAppleApnsResponse, StartTenantLinkRequest, StartTenantLinkResponse, TenantList,
    TenantServices, UploadedPartInput,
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

use crate::credentials::{Credentials, LockGuard, StoredCredential};
use crate::error::{ApiError, Error};

/// Default server URL used when a config omits `tenant.server` (Mattrax Cloud).
pub const CLOUD_URL: &str = "https://api.mattrax.app";

/// A Mattrax API client bound to one server.
pub struct Client {
    /// Normalised server base URL, without a trailing slash.
    server: String,
    http: reqwest::Client,
    /// An explicit bearer token (from --token, MTTX_TOKEN, or admin auth) that
    /// bypasses the stored credential.
    explicit_token: Option<String>,
    credentials: Credentials,
    oidc_token: Option<(String, Timestamp)>,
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

    /// Create a client using an explicit token instead of stored credentials.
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

    /// The stored credentials as last loaded or refreshed.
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

        if let Some(stored) = self.credentials.get(&self.server).cloned() {
            match stored {
                StoredCredential::Session { .. } => {
                    self.ensure_session_fresh(false).await?;
                    if let Some(token) = self.stored_token() {
                        return Ok(token);
                    }
                }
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
        let audience = format!("{}{}audience={}", url, separator, self.server);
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
        let expires_at = Timestamp::now().add_minutes(5);
        self.oidc_token = Some((token.clone(), expires_at));
        Ok(token)
    }

    async fn ensure_session_fresh(&mut self, force: bool) -> Result<(), Error> {
        let Some(StoredCredential::Session {
            access_expires_at, ..
        }) = self.credentials.get(&self.server).cloned()
        else {
            return Ok(());
        };
        if !force && access_expires_at > Timestamp::now().add_seconds(60) {
            return Ok(());
        }

        let _guard = LockGuard::acquire(&self.server).map_err(Error::Credentials)?;
        let mut disk = Credentials::load().map_err(Error::Credentials)?;
        let Some(StoredCredential::Session {
            refresh_token,
            access_expires_at,
            ..
        }) = disk.get(&self.server).cloned()
        else {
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
        let status = response.status();
        if !status.is_success() {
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
        if bytes.is_empty() {
            return serde_json::from_slice(b"null").map_err(Error::Json);
        }
        serde_json::from_slice(&bytes).map_err(Error::Json)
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

    /// GET /health (no authentication).
    ///
    /// Returns the report for both `200` and `503`. When `error` is set the
    /// server is unhealthy.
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
        self.send_json::<MeInfo, ()>(Method::GET, "/me", None).await
    }

    pub async fn list_tenants(&mut self, include_deleted: bool) -> Result<TenantList, Error> {
        let query = ListTenantsQuery {
            include_deleted: include_deleted.then_some(true),
        };
        let mut path = "/tenants".to_owned();
        if include_deleted {
            path.push_str("?include_deleted=true");
        }
        let _ = query;
        self.send_json::<TenantList, ()>(Method::GET, &path, None)
            .await
    }

    pub async fn create_tenant(
        &mut self,
        name: String,
        owner_email: Option<Email>,
    ) -> Result<CreateTenantResponse, Error> {
        self.send_json(
            Method::POST,
            "/tenants",
            Some(&CreateTenantRequest { name, owner_email }),
        )
        .await
    }

    pub async fn get_tenant(&mut self, id: &TenantId) -> Result<Tenant, Error> {
        self.send_json::<Tenant, ()>(Method::GET, &format!("/tenants/{id}"), None)
            .await
    }

    pub async fn delete_tenant(&mut self, id: &TenantId) -> Result<Tenant, Error> {
        self.send_json::<Tenant, ()>(Method::DELETE, &format!("/tenants/{id}"), None)
            .await
    }

    pub async fn restore_tenant(&mut self, id: &TenantId) -> Result<Tenant, Error> {
        self.send_json::<Tenant, ()>(Method::POST, &format!("/tenants/{id}/restore"), None)
            .await
    }

    pub async fn list_secrets(
        &mut self,
        tenant: &TenantId,
        include_deleted: bool,
    ) -> Result<SecretList, Error> {
        let path = if include_deleted {
            format!("/tenants/{tenant}/secrets?include_deleted=true")
        } else {
            format!("/tenants/{tenant}/secrets")
        };
        self.send_json::<SecretList, ()>(Method::GET, &path, None)
            .await
    }

    pub async fn put_secret(
        &mut self,
        tenant: &TenantId,
        name: &SecretName,
        value: &str,
    ) -> Result<SecretVersionInfo, Error> {
        self.send_json(
            Method::PUT,
            &format!("/tenants/{tenant}/secrets/{name}"),
            Some(&PutSecretRequest {
                value: value.to_owned(),
            }),
        )
        .await
    }

    pub async fn delete_secret(
        &mut self,
        tenant: &TenantId,
        name: &SecretName,
    ) -> Result<(), Error> {
        self.send_empty::<()>(
            Method::DELETE,
            &format!("/tenants/{tenant}/secrets/{name}"),
            None,
        )
        .await
    }

    pub async fn create_deployment(
        &mut self,
        tenant: &TenantId,
        config: ResolvedConfig,
        message: Option<String>,
    ) -> Result<Deployment, Error> {
        self.send_json(
            Method::POST,
            &format!("/tenants/{tenant}/deployments"),
            Some(&CreateDeploymentRequest { config, message }),
        )
        .await
    }

    pub async fn list_deployments(
        &mut self,
        tenant: &TenantId,
        limit: Option<u32>,
        cursor: Option<DeploymentVersion>,
    ) -> Result<DeploymentList, Error> {
        let mut path = format!("/tenants/{tenant}/deployments");
        let mut parts = Vec::new();
        if let Some(limit) = limit {
            parts.push(format!("limit={limit}"));
        }
        if let Some(cursor) = cursor {
            parts.push(format!("cursor={cursor}"));
        }
        if !parts.is_empty() {
            path.push('?');
            path.push_str(&parts.join("&"));
        }
        let _ = ListDeploymentsQuery { limit, cursor };
        self.send_json::<DeploymentList, ()>(Method::GET, &path, None)
            .await
    }

    pub async fn get_deployment(
        &mut self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<DeploymentDetail, Error> {
        self.send_json::<DeploymentDetail, ()>(
            Method::GET,
            &format!("/tenants/{tenant}/deployments/{version}"),
            None,
        )
        .await
    }

    pub async fn get_deployment_config(
        &mut self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<ResolvedConfig, Error> {
        self.send_json::<ResolvedConfig, ()>(
            Method::GET,
            &format!("/tenants/{tenant}/deployments/{version}/config"),
            None,
        )
        .await
    }

    pub async fn approve_deployment(
        &mut self,
        tenant: &TenantId,
        version: DeploymentVersion,
        force: bool,
    ) -> Result<Deployment, Error> {
        self.send_json(
            Method::POST,
            &format!("/tenants/{tenant}/deployments/{version}/approve"),
            Some(&ApproveDeploymentRequest {
                force: force.then_some(true),
            }),
        )
        .await
    }

    pub async fn promote_deployment(
        &mut self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Deployment, Error> {
        self.send_json::<Deployment, ()>(
            Method::POST,
            &format!("/tenants/{tenant}/deployments/{version}/promote"),
            None,
        )
        .await
    }

    pub async fn create_file_uploads(
        &mut self,
        tenant: &TenantId,
        files: Vec<mttx_api::FileUploadSpec>,
    ) -> Result<CreateFileUploadsResponse, Error> {
        self.send_json(
            Method::POST,
            &format!("/tenants/{tenant}/files/uploads"),
            Some(&CreateFileUploadsRequest { files }),
        )
        .await
    }

    pub async fn create_file_upload_parts(
        &mut self,
        tenant: &TenantId,
        upload_id: &str,
        parts: Vec<u32>,
    ) -> Result<CreateFileUploadPartsResponse, Error> {
        self.send_json(
            Method::POST,
            &format!("/tenants/{tenant}/files/uploads/{upload_id}/parts"),
            Some(&CreateFileUploadPartsRequest { parts }),
        )
        .await
    }

    pub async fn complete_file_upload(
        &mut self,
        tenant: &TenantId,
        upload_id: &str,
        parts: Vec<UploadedPartInput>,
    ) -> Result<FileInfo, Error> {
        self.send_json(
            Method::POST,
            &format!("/tenants/{tenant}/files/uploads/{upload_id}/complete"),
            Some(&CompleteFileUploadRequest { parts }),
        )
        .await
    }

    pub async fn abort_file_upload(
        &mut self,
        tenant: &TenantId,
        upload_id: &str,
    ) -> Result<(), Error> {
        self.send_empty::<()>(
            Method::DELETE,
            &format!("/tenants/{tenant}/files/uploads/{upload_id}"),
            None,
        )
        .await
    }

    pub async fn create_file_downloads(
        &mut self,
        tenant: &TenantId,
        hashes: Vec<Sha256>,
    ) -> Result<CreateFileDownloadsResponse, Error> {
        self.send_json(
            Method::POST,
            &format!("/tenants/{tenant}/files/downloads"),
            Some(&CreateFileDownloadsRequest { sha256: hashes }),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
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
        let mut parts = Vec::new();
        if let Some(platform) = platform {
            let text = match platform {
                DevicePlatform::Android => "android",
                DevicePlatform::Apple => "apple",
            };
            parts.push(format!("platform={text}"));
        }
        if let Some(mode) = mode {
            let text = match mode {
                DeviceMode::DeviceOwner => "device_owner",
                DeviceMode::WorkProfile => "work_profile",
            };
            parts.push(format!("mode={text}"));
        }
        if let Some(state) = state {
            let text = match state {
                DeviceStatus::Enrolling => "enrolling",
                DeviceStatus::Enrolled => "enrolled",
                DeviceStatus::Unenrolling => "unenrolling",
                DeviceStatus::Unenrolled => "unenrolled",
                DeviceStatus::UnenrollUnconfirmed => "unenroll_unconfirmed",
                DeviceStatus::Revoked => "revoked",
            };
            parts.push(format!("state={text}"));
        }
        if let Some(search) = search {
            parts.push(format!("search={}", url_escape(&search)));
        }
        if let Some(limit) = limit {
            parts.push(format!("limit={limit}"));
        }
        if let Some(cursor) = cursor {
            parts.push(format!("cursor={}", url_escape(&cursor)));
        }
        let mut path = format!("/tenants/{tenant}/devices");
        if !parts.is_empty() {
            path.push('?');
            path.push_str(&parts.join("&"));
        }
        self.send_json::<DeviceList, ()>(Method::GET, &path, None)
            .await
    }

    pub async fn get_device(
        &mut self,
        tenant: &TenantId,
        device: &str,
    ) -> Result<DeviceDetail, Error> {
        self.send_json::<DeviceDetail, ()>(
            Method::GET,
            &format!("/tenants/{tenant}/devices/{device}"),
            None,
        )
        .await
    }

    pub async fn create_device_action(
        &mut self,
        tenant: &TenantId,
        device: &str,
        action_type: DeviceActionType,
    ) -> Result<DeviceAction, Error> {
        self.send_json(
            Method::POST,
            &format!("/tenants/{tenant}/devices/{device}/actions"),
            Some(&action_type),
        )
        .await
    }

    pub async fn get_device_action(
        &mut self,
        tenant: &TenantId,
        device: &str,
        action: &str,
    ) -> Result<DeviceAction, Error> {
        self.send_json::<DeviceAction, ()>(
            Method::GET,
            &format!("/tenants/{tenant}/devices/{device}/actions/{action}"),
            None,
        )
        .await
    }

    pub async fn cancel_device_action(
        &mut self,
        tenant: &TenantId,
        device: &str,
        action: &str,
    ) -> Result<DeviceAction, Error> {
        self.send_json::<DeviceAction, ()>(
            Method::DELETE,
            &format!("/tenants/{tenant}/devices/{device}/actions/{action}"),
            None,
        )
        .await
    }

    pub async fn delete_device(&mut self, tenant: &TenantId, device: &str) -> Result<(), Error> {
        self.send_empty::<()>(
            Method::DELETE,
            &format!("/tenants/{tenant}/devices/{device}"),
            None,
        )
        .await
    }

    pub async fn create_enrollment(
        &mut self,
        tenant: &TenantId,
        platform: DevicePlatform,
        expires_in_seconds: Option<u32>,
    ) -> Result<EnrollmentCreated, Error> {
        self.send_json(
            Method::POST,
            &format!("/tenants/{tenant}/enrollments"),
            Some(&CreateEnrollmentRequest {
                platform,
                expires_in_seconds,
            }),
        )
        .await
    }

    pub async fn start_apple_apns_request(
        &mut self,
        tenant: &TenantId,
        apple_id: &str,
    ) -> Result<StartAppleApnsResponse, Error> {
        self.send_json(
            Method::POST,
            &format!("/tenants/{tenant}/apple/apns/requests"),
            Some(&StartAppleApnsRequest {
                apple_id: apple_id.to_owned(),
            }),
        )
        .await
    }

    pub async fn import_apple_apns(
        &mut self,
        tenant: &TenantId,
        request: &ImportAppleApnsRequest,
    ) -> Result<AppleApnsCertificateSummary, Error> {
        self.send_json(
            Method::POST,
            &format!("/tenants/{tenant}/apple/apns/import"),
            Some(request),
        )
        .await
    }

    pub async fn get_apple_apns(&mut self, tenant: &TenantId) -> Result<AppleApnsStatus, Error> {
        self.send_json::<AppleApnsStatus, ()>(
            Method::GET,
            &format!("/tenants/{tenant}/apple/apns"),
            None,
        )
        .await
    }

    pub async fn get_tenant_services(
        &mut self,
        tenant: &TenantId,
    ) -> Result<TenantServices, Error> {
        self.send_json::<TenantServices, ()>(
            Method::GET,
            &format!("/tenants/{tenant}/services"),
            None,
        )
        .await
    }

    pub async fn start_tenant_services_link(
        &mut self,
        tenant: &TenantId,
        request: &StartTenantLinkRequest,
    ) -> Result<StartTenantLinkResponse, Error> {
        self.send_json(
            Method::POST,
            &format!("/tenants/{tenant}/services/link"),
            Some(request),
        )
        .await
    }

    pub async fn get_tenant_service_outbox(
        &mut self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<ServiceOutboxItem, Error> {
        self.send_json::<ServiceOutboxItem, ()>(
            Method::GET,
            &format!("/tenants/{tenant}/services/outbox/{}", url_escape(id)),
            None,
        )
        .await
    }

    pub async fn retry_tenant_services(
        &mut self,
        tenant: &TenantId,
    ) -> Result<TenantServices, Error> {
        self.send_json::<TenantServices, ()>(
            Method::POST,
            &format!("/tenants/{tenant}/services/retry"),
            None,
        )
        .await
    }

    pub async fn unlink_tenant_services(
        &mut self,
        tenant: &TenantId,
    ) -> Result<TenantServices, Error> {
        self.send_json::<TenantServices, ()>(
            Method::DELETE,
            &format!("/tenants/{tenant}/services"),
            None,
        )
        .await
    }

    pub async fn start_tenant_cloud_checkout(
        &mut self,
        tenant: &TenantId,
    ) -> Result<CloudRedirectResponse, Error> {
        self.send_json::<CloudRedirectResponse, ()>(
            Method::POST,
            &format!("/tenants/{tenant}/services/cloud/checkout"),
            None,
        )
        .await
    }

    pub async fn start_tenant_cloud_portal(
        &mut self,
        tenant: &TenantId,
    ) -> Result<CloudRedirectResponse, Error> {
        self.send_json::<CloudRedirectResponse, ()>(
            Method::POST,
            &format!("/tenants/{tenant}/services/cloud/portal"),
            None,
        )
        .await
    }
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
    let base = trimmed.strip_suffix("/api/v1").unwrap_or(trimmed);
    base.to_owned()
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
