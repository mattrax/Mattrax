//! Typed-ish HTTP client for the Mattrax API with credential handling.

use std::fmt;
use std::time::Duration;

use mttx_api::{
    ApproveDeploymentRequest, CompleteFileUploadRequest, CreateDeploymentRequest,
    CreateFileDownloadsRequest, CreateFileDownloadsResponse, CreateFileUploadPartsRequest,
    CreateFileUploadPartsResponse, CreateFileUploadsRequest, CreateFileUploadsResponse,
    CreateTenantRequest, CreateTenantResponse, CreateTokenRequest, DeploymentList,
    Health, ListDeploymentsQuery, ListTenantsQuery, LogoutRequest, Problem,
    PutSecretRequest, RedeployDeploymentRequest, RefreshRequest, SecretList, SessionInfo,
    StartLoginRequest, StartLoginResponse, TenantList, TokenList, Unhealthy, UploadedPartInput,
    VerifyLoginRequest,
};
use mttx_config::ResolvedConfig;
use mttx_domain::{
    Deployment, DeploymentDetail, DeploymentVersion, Email, FileInfo, LoginId, NewApiToken,
    NewSession, SecretInfo, SecretName, Sha256, Tenant, TenantId, Timestamp, TokenId, TokenPair,
};
use reqwest::{Method, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::credentials::{Credentials, LockGuard, StoredCredential};

/// Default server URL used when a config omits `tenant.server` (Mattrax Cloud).
pub const CLOUD_URL: &str = "https://api.mattrax.app";

/// An API error response.
#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: StatusCode,
    pub problem: Problem,
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.problem.code, self.problem.detail)
    }
}

impl std::error::Error for ApiError {}

/// Anything that can go wrong in a client call.
#[derive(Debug)]
pub enum Error {
    Http(reqwest::Error),
    Json(serde_json::Error),
    Api(ApiError),
    Credentials(String),
    NotLoggedIn(String),
    Other(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http(error) => write!(f, "request failed: {error}"),
            Self::Json(error) => write!(f, "could not parse response: {error}"),
            Self::Api(error) => write!(f, "{error}"),
            Self::Credentials(message) | Self::NotLoggedIn(message) | Self::Other(message) => {
                f.write_str(message)
            }
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Http(error) => Some(error),
            Self::Json(error) => Some(error),
            Self::Api(error) => Some(error),
            _ => None,
        }
    }
}

impl From<reqwest::Error> for Error {
    fn from(error: reqwest::Error) -> Self {
        Self::Http(error)
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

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

#[derive(Clone, Copy)]
enum Auth {
    None,
    Required,
}

impl Client {
    pub fn new(server: impl Into<String>) -> Result<Self, Error> {
        let server = normalise_server(&server.into());
        let credentials = Credentials::load().map_err(Error::Credentials)?;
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

    /// Get the stored credentials map (reloads from disk).
    pub fn credentials(&self) -> &Credentials {
        &self.credentials
    }

    pub fn reload_credentials(&mut self) -> Result<(), Error> {
        self.credentials = Credentials::load().map_err(Error::Credentials)?;
        Ok(())
    }

    fn stored_token(&self) -> Option<String> {
        self.credentials.get(&self.server).map(|credential| match credential {
            StoredCredential::Session { access_token, .. } => access_token.clone(),
            StoredCredential::Personal { token, .. } => token.clone(),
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
                StoredCredential::Personal { token, .. } => return Ok(token),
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
            access_token,
            access_expires_at,
            ..
        }) = disk.get(&self.server).cloned()
        else {
            self.credentials = disk;
            return Ok(());
        };
        if !force && access_expires_at > Timestamp::now().add_seconds(60) {
            self.credentials = disk;
            let _ = access_token;
            return Ok(());
        }
        if refresh_token.is_empty() {
            return Err(Error::Credentials(
                "stored session has no refresh token".to_owned(),
            ));
        }

        let response = self
            .http
            .post(self.api_url("/auth/refresh"))
            .json(&RefreshRequest { refresh_token: refresh_token.clone() })
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            let problem = parse_problem(response).await?;
            if problem.code == "refresh-token-reused" {
                disk.remove(&self.server);
                let _ = disk.save();
                self.credentials = disk;
                return Err(Error::NotLoggedIn(format!(
                    "your session was revoked; sign in again with `mttx auth login --server {}`",
                    self.server
                )));
            }
            return Err(Error::Api(ApiError { status, problem }));
        }
        let tokens: TokenPair = response.json().await?;
        let email = match disk.get(&self.server) {
            Some(credential) => credential.email().clone(),
            None => Email::parse("unknown@invalid").map_err(|e| Error::Other(e.to_string()))?,
        };
        disk.insert(
            self.server.clone(),
            StoredCredential::Session {
                email,
                access_token: tokens.access_token,
                refresh_token: tokens.refresh_token,
                access_expires_at: tokens.access_expires_at,
                refresh_expires_at: tokens.refresh_expires_at,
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
        auth: Auth,
    ) -> Result<T, Error> {
        let response = self.send_raw(method, path, body, auth).await?;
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
        auth: Auth,
    ) -> Result<reqwest::Response, Error> {
        let mut retried = false;
        loop {
            let token = match auth {
                Auth::None => None,
                Auth::Required => Some(self.current_token().await?),
            };
            let mut builder = self
                .http
                .request(method.clone(), self.api_url(path))
                .header("accept", "application/json");
            if let Some(token) = &token {
                builder = builder.bearer_auth(token);
            }
            if let Some(body) = body {
                builder = builder.json(body);
            }
            let response = builder.send().await?;
            if response.status() == StatusCode::UNAUTHORIZED
                && !retried
                && matches!(auth, Auth::Required)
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
            return Err(Error::Api(ApiError { status, problem }));
        }
    }

    async fn send_empty<B: Serialize + ?Sized>(
        &mut self,
        method: Method,
        path: &str,
        body: Option<&B>,
        auth: Auth,
    ) -> Result<(), Error> {
        let response = self.send_raw(method, path, body, auth).await?;
        let _ = response.bytes().await?;
        Ok(())
    }

    /// GET /health (no authentication).
    pub async fn health(&mut self) -> Result<Health, Error> {
        let response = self
            .http
            .get(self.api_url("/health"))
            .header("accept", "application/json")
            .send()
            .await?;
        if response.status().is_success() {
            return Ok(response.json::<Health>().await?);
        }
        let status = response.status();
        let bytes = response.bytes().await?;
        if status == StatusCode::SERVICE_UNAVAILABLE {
            if let Ok(unhealthy) = serde_json::from_slice::<Unhealthy>(&bytes) {
                return Err(Error::Api(ApiError {
                    status,
                    problem: Problem::new(status, "unhealthy", unhealthy.error),
                }));
            }
        }
        let problem = parse_problem_bytes(status, &bytes)?;
        Err(Error::Api(ApiError { status, problem }))
    }

    // ----- Auth -----------------------------------------------------------

    pub async fn start_login(&mut self, email: Email) -> Result<StartLoginResponse, Error> {
        self.send_json(
            Method::POST,
            "/auth/login",
            Some(&StartLoginRequest { email }),
            Auth::None,
        )
        .await
    }

    pub async fn verify_login(
        &mut self,
        login_id: &LoginId,
        code: &str,
    ) -> Result<NewSession, Error> {
        self.send_json(
            Method::POST,
            &format!("/auth/login/{login_id}/verify"),
            Some(&VerifyLoginRequest {
                code: code.to_owned(),
            }),
            Auth::None,
        )
        .await
    }

    pub async fn logout(&mut self, refresh_token: &str) -> Result<(), Error> {
        self.send_empty(
            Method::POST,
            "/auth/logout",
            Some(&LogoutRequest {
                refresh_token: refresh_token.to_owned(),
            }),
            Auth::None,
        )
        .await
    }

    pub async fn get_session(&mut self) -> Result<SessionInfo, Error> {
        self.send_json::<SessionInfo, ()>(Method::GET, "/auth/session", None, Auth::Required)
            .await
    }

    pub async fn list_tokens(&mut self) -> Result<TokenList, Error> {
        self.send_json::<TokenList, ()>(Method::GET, "/auth/tokens", None, Auth::Required)
            .await
    }

    pub async fn create_token(
        &mut self,
        name: String,
        expires_at: Option<Timestamp>,
    ) -> Result<NewApiToken, Error> {
        self.send_json(
            Method::POST,
            "/auth/tokens",
            Some(&CreateTokenRequest { name, expires_at }),
            Auth::Required,
        )
        .await
    }

    pub async fn delete_token(&mut self, id: &TokenId) -> Result<(), Error> {
        self.send_empty::<()>(
            Method::DELETE,
            &format!("/auth/tokens/{id}"),
            None,
            Auth::Required,
        )
        .await
    }

    // ----- Tenants --------------------------------------------------------

    pub async fn list_tenants(&mut self, include_deleted: bool) -> Result<TenantList, Error> {
        let query = ListTenantsQuery {
            include_deleted: include_deleted.then_some(true),
        };
        let mut path = "/tenants".to_owned();
        if include_deleted {
            path.push_str("?include_deleted=true");
        }
        let _ = query;
        self.send_json::<TenantList, ()>(Method::GET, &path, None, Auth::Required)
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
            Auth::Required,
        )
        .await
    }

    pub async fn get_tenant(&mut self, id: &TenantId) -> Result<Tenant, Error> {
        self.send_json::<Tenant, ()>(
            Method::GET,
            &format!("/tenants/{id}"),
            None,
            Auth::Required,
        )
        .await
    }

    pub async fn delete_tenant(&mut self, id: &TenantId) -> Result<Tenant, Error> {
        self.send_json::<Tenant, ()>(
            Method::DELETE,
            &format!("/tenants/{id}"),
            None,
            Auth::Required,
        )
        .await
    }

    pub async fn restore_tenant(&mut self, id: &TenantId) -> Result<Tenant, Error> {
        self.send_json::<Tenant, ()>(
            Method::POST,
            &format!("/tenants/{id}/restore"),
            None,
            Auth::Required,
        )
        .await
    }

    // ----- Secrets --------------------------------------------------------

    pub async fn list_secrets(&mut self, tenant: &TenantId) -> Result<SecretList, Error> {
        self.send_json::<SecretList, ()>(
            Method::GET,
            &format!("/tenants/{tenant}/secrets"),
            None,
            Auth::Required,
        )
        .await
    }

    pub async fn put_secret(
        &mut self,
        tenant: &TenantId,
        name: &SecretName,
        value: &str,
    ) -> Result<(bool, SecretInfo), Error> {
        let response = self
            .send_raw(
                Method::PUT,
                &format!("/tenants/{tenant}/secrets/{name}"),
                Some(&PutSecretRequest {
                    value: value.to_owned(),
                }),
                Auth::Required,
            )
            .await?;
        let created = response.status() == StatusCode::CREATED;
        let info: SecretInfo = response.json().await?;
        Ok((created, info))
    }

    pub async fn delete_secret(&mut self, tenant: &TenantId, name: &SecretName) -> Result<(), Error> {
        self.send_empty::<()>(
            Method::DELETE,
            &format!("/tenants/{tenant}/secrets/{name}"),
            None,
            Auth::Required,
        )
        .await
    }

    // ----- Deployments ----------------------------------------------------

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
            Auth::Required,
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
        self.send_json::<DeploymentList, ()>(Method::GET, &path, None, Auth::Required)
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
            Auth::Required,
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
            Auth::Required,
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
            Auth::Required,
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
            Auth::Required,
        )
        .await
    }

    pub async fn redeploy_deployment(
        &mut self,
        tenant: &TenantId,
        version: DeploymentVersion,
        message: Option<String>,
    ) -> Result<Deployment, Error> {
        self.send_json(
            Method::POST,
            &format!("/tenants/{tenant}/deployments/{version}/redeploy"),
            Some(&RedeployDeploymentRequest { message }),
            Auth::Required,
        )
        .await
    }

    // ----- Files ----------------------------------------------------------

    pub async fn create_file_uploads(
        &mut self,
        tenant: &TenantId,
        files: Vec<mttx_api::FileUploadSpec>,
    ) -> Result<CreateFileUploadsResponse, Error> {
        self.send_json(
            Method::POST,
            &format!("/tenants/{tenant}/files/uploads"),
            Some(&CreateFileUploadsRequest { files }),
            Auth::Required,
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
            Auth::Required,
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
            Auth::Required,
        )
        .await
    }

    pub async fn abort_file_upload(&mut self, tenant: &TenantId, upload_id: &str) -> Result<(), Error> {
        self.send_empty::<()>(
            Method::DELETE,
            &format!("/tenants/{tenant}/files/uploads/{upload_id}"),
            None,
            Auth::Required,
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
            Auth::Required,
        )
        .await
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
            status.canonical_reason().unwrap_or("request failed").to_owned()
        } else {
            detail
        },
    ))
}

