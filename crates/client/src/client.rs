//! Typed-ish HTTP client for the Mattrax API with credential handling.

use bytes::Bytes;
use http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use http::{HeaderName, HeaderValue, Method, StatusCode};
use mttx_api::{
    AppleApnsCertificateSummary, AppleApnsStatus, ApproveDeploymentRequest, CloudRedirectResponse,
    CompleteFileUploadRequest, CreateDeploymentRequest, CreateEnrollmentRequest,
    CreateFileDownloadsRequest, CreateFileDownloadsResponse, CreateFileUploadPartsRequest,
    CreateFileUploadPartsResponse, CreateFileUploadsRequest, CreateFileUploadsResponse,
    CreateTenantRequest, CreateTenantResponse, DeploymentList, DeviceAction, DeviceActionType,
    DeviceDetail, DeviceList, DeviceMode, DevicePlatform, DeviceStatus, EnrollmentCreated, Health,
    ImportAppleApnsRequest, ListDeploymentsQuery, ListTenantsQuery, Problem, PutSecretRequest,
    SecretList, ServiceOutboxItem, StartAppleApnsRequest, StartAppleApnsResponse,
    StartTenantLinkRequest, StartTenantLinkResponse, TenantList, TenantServices, UploadedPartInput,
};
use mttx_config::ResolvedConfig;
use mttx_domain::{
    Deployment, DeploymentDetail, DeploymentVersion, Email, FileInfo, SecretName,
    SecretVersionInfo, Sha256, Tenant, TenantId, Timestamp,
};
use mttx_egress::{Policy, Request, Response};
use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;
use url::Url;

use crate::context::Context;
use crate::credentials::Credentials;
use crate::dpop::{self, DpopKey};
use crate::error::{ApiError, Error};

/// Default server URL used when no server is configured (Mattrax Cloud).
pub const CLOUD_URL: &str = "https://manage.mattrax.app";

const DPOP: HeaderName = HeaderName::from_static("dpop");

/// A Mattrax API client bound to one server.
pub struct Client {
    /// Normalised server base URL, without a trailing slash.
    server: String,
    credentials: Credentials,
    oidc_token: Option<(String, Timestamp)>,
    context: Context,
}

/// How a request proves who is calling.
enum Auth {
    /// A bearer token from `MTTX_TOKEN` or a CI provider.
    Bearer(String),
    /// A stored session: the token, presented with a proof made by its key.
    Dpop { token: String, key: DpopKey },
}

impl Client {
    pub fn new(server: impl Into<String>, context: Context) -> Result<Self, Error> {
        let server = normalise_server(&server.into());
        let credentials = Credentials::load(&context).map_err(Error::Credentials)?;
        Ok(Self {
            server,
            credentials,
            oidc_token: None,
            context,
        })
    }

    pub fn server(&self) -> &str {
        &self.server
    }

    /// The host seams this client sends through and stores files with.
    pub fn context(&self) -> &Context {
        &self.context
    }

    pub fn api_url(&self, path: &str) -> String {
        format!("{}/api/v1{path}", self.server)
    }

    async fn send(&self, request: Request) -> Result<Response, Error> {
        self.context
            .egress
            .send(Policy::Trusted, request)
            .await
            .map_err(Error::Http)
    }

    /// Who the next request is sent as: `MTTX_TOKEN`, else the stored session,
    /// else the GitHub Actions identity.
    async fn current_auth(&mut self) -> Result<Auth, Error> {
        if let Some(token) = &self.context.env_token {
            return Ok(Auth::Bearer(token.clone()));
        }
        if let Some(credential) = self.credentials.get(&self.server) {
            let key = credential.key.load().map_err(Error::Credentials)?;
            return Ok(Auth::Dpop {
                token: credential.token.clone(),
                key,
            });
        }
        if self.context.github_oidc.is_some() {
            return Ok(Auth::Bearer(self.github_oidc_token().await?));
        }
        Err(Error::NotLoggedIn(format!(
            "not signed in to {}; run `mttx auth login`",
            self.server
        )))
    }

    fn authorise(
        &self,
        request: &mut Request,
        auth: &Auth,
        method: &Method,
        url: &str,
    ) -> Result<(), Error> {
        match auth {
            Auth::Bearer(token) => {
                request
                    .headers
                    .insert(AUTHORIZATION, header_value(&format!("Bearer {token}"))?);
            }
            Auth::Dpop { token, key } => {
                let proof = self.proof(key, method, &parse_url(url)?, Some(token.as_str()))?;
                request
                    .headers
                    .insert(AUTHORIZATION, header_value(&format!("DPoP {token}"))?);
                request.headers.insert(DPOP, header_value(&proof)?);
            }
        }
        Ok(())
    }

    fn proof(
        &self,
        key: &DpopKey,
        method: &Method,
        url: &Url,
        access_token: Option<&str>,
    ) -> Result<String, Error> {
        dpop::proof(
            key,
            self.context.entropy.as_ref(),
            self.context.clock.now().unix_millis(),
            method.as_str(),
            url,
            access_token,
        )
        .map_err(Error::Other)
    }

    async fn github_oidc_token(&mut self) -> Result<String, Error> {
        let now = self.context.clock.now();
        if let Some((token, expires_at)) = &self.oidc_token
            && *expires_at > now.add_seconds(30)
        {
            return Ok(token.clone());
        }
        let Some(oidc) = self.context.github_oidc.clone() else {
            return Err(Error::Other(
                "GitHub Actions OIDC is not configured".to_owned(),
            ));
        };
        let separator = if oidc.request_url.contains('?') {
            '&'
        } else {
            '?'
        };
        let mut request = json_request(
            Method::GET,
            &format!("{}{}audience={}", oidc.request_url, separator, self.server),
        )?;
        request.headers.insert(
            AUTHORIZATION,
            header_value(&format!("Bearer {}", oidc.request_token))?,
        );
        let response = self.send(request).await?;
        if !response.status.is_success() {
            return Err(Error::Other(format!(
                "GitHub Actions OIDC request failed with {}",
                response.status
            )));
        }
        let value: serde_json::Value = parse_json(&response)?;
        let token = value
            .get("value")
            .and_then(|value| value.as_str())
            .ok_or_else(|| Error::Other("GitHub OIDC response has no value".to_owned()))?
            .to_owned();
        self.oidc_token = Some((token.clone(), now.add_minutes(5)));
        Ok(token)
    }

    async fn send_json<T: DeserializeOwned, B: Serialize + ?Sized>(
        &mut self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> Result<T, Error> {
        let response = self.send_raw(method, path, body).await?;
        if response.body.is_empty() {
            return serde_json::from_slice(b"null").map_err(Error::Json);
        }
        serde_json::from_slice(&response.body).map_err(Error::Json)
    }

    async fn send_raw<B: Serialize + ?Sized>(
        &mut self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> Result<Response, Error> {
        let auth = self.current_auth().await?;
        let url = self.api_url(path);
        self.send_authorised(&auth, method, &url, body).await
    }

    async fn send_authorised<B: Serialize + ?Sized>(
        &self,
        auth: &Auth,
        method: Method,
        url: &str,
        body: Option<&B>,
    ) -> Result<Response, Error> {
        let mut request = json_request(method.clone(), url)?;
        self.authorise(&mut request, auth, &method, url)?;
        if let Some(body) = body {
            request
                .headers
                .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            request.body = Bytes::from(serde_json::to_vec(body)?);
        }
        let response = self.send(request).await?;
        if response.status.is_success() {
            return Ok(response);
        }
        let status = response.status;
        let problem = parse_problem_bytes(status, &response.body)?;
        Err(Error::Api(Box::new(ApiError { status, problem })))
    }

    async fn send_empty<B: Serialize + ?Sized>(
        &mut self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> Result<(), Error> {
        self.send_raw(method, path, body).await?;
        Ok(())
    }

    /// GET /health (no authentication).
    ///
    /// Returns the report for both `200` and `503`. When `error` is set the
    /// server is unhealthy.
    pub async fn health(&mut self) -> Result<Health, Error> {
        let response = self
            .send(json_request(Method::GET, &self.api_url("/health"))?)
            .await?;
        let status = response.status;
        if status.is_success() {
            return serde_json::from_slice::<Health>(&response.body).map_err(Error::Json);
        }
        if status == StatusCode::SERVICE_UNAVAILABLE
            && let Ok(health) = serde_json::from_slice::<Health>(&response.body)
        {
            return Ok(health);
        }
        let problem = parse_problem_bytes(status, &response.body)?;
        Err(Error::Api(Box::new(ApiError { status, problem })))
    }

    async fn oauth_post(
        &self,
        path: &str,
        form: &[(&str, &str)],
        proof: Option<String>,
    ) -> Result<Response, Error> {
        let mut request = json_request(Method::POST, &format!("{}{path}", self.server))?;
        request.headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/x-www-form-urlencoded"),
        );
        request.body = Bytes::from(
            url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(form.iter().copied())
                .finish(),
        );
        if let Some(proof) = proof {
            request.headers.insert(DPOP, header_value(&proof)?);
        }
        self.send(request).await
    }

    /// Start a device sign-in. The approval page is opened with `user_code`.
    pub async fn device_authorize(&self) -> Result<DeviceAuthorization, Error> {
        let response = self
            .oauth_post("/oauth/device_authorization", &[], None)
            .await?;
        if !response.status.is_success() {
            return Err(Error::Other(parse_oauth_error(&response)));
        }
        parse_json(&response)
    }

    /// Poll for the device sign-in. The proof is made with the key the session
    /// will be bound to.
    pub async fn device_token(
        &self,
        key: &DpopKey,
        device_code: &str,
    ) -> Result<DeviceTokenOutcome, Error> {
        let url = format!("{}/oauth/token", self.server);
        let proof = self.proof(key, &Method::POST, &parse_url(&url)?, None)?;
        let response = self
            .oauth_post(
                "/oauth/token",
                &[
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                    ("device_code", device_code),
                ],
                Some(proof),
            )
            .await?;
        if response.status.is_success() {
            return Ok(DeviceTokenOutcome::Granted(parse_json(&response)?));
        }
        let value: serde_json::Value = serde_json::from_slice(&response.body).unwrap_or_default();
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

    /// The signed-in session, as the stored credential presents it.
    pub async fn session(&mut self) -> Result<SessionInfo, Error> {
        self.send_json::<SessionInfo, ()>(Method::GET, "/auth/session", None)
            .await
    }

    /// The session a token and key would present, before it is stored.
    pub async fn session_with_key(&self, token: &str, key: &DpopKey) -> Result<SessionInfo, Error> {
        let auth = Auth::Dpop {
            token: token.to_owned(),
            key: key.clone(),
        };
        let url = self.api_url("/auth/session");
        let response = self
            .send_authorised::<()>(&auth, Method::GET, &url, None)
            .await?;
        parse_json(&response)
    }

    /// End the stored session on the server.
    pub async fn delete_session(&mut self) -> Result<(), Error> {
        self.send_empty::<()>(Method::DELETE, "/auth/session", None)
            .await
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
    #[serde(default)]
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

/// The token a granted device sign-in returns. It is bound to the proof's key.
#[derive(Clone, Debug, Deserialize)]
pub struct DeviceGrant {
    pub access_token: String,
    #[serde(default)]
    pub token_type: String,
}

#[derive(Debug)]
pub enum DeviceTokenOutcome {
    Granted(DeviceGrant),
    Pending,
    SlowDown,
    Denied,
    Expired,
}

/// The signed-in identity, from `GET /auth/session`.
#[derive(Clone, Debug, Deserialize)]
pub struct SessionInfo {
    pub subject: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub provider_name: Option<String>,
}

fn json_request(method: Method, url: &str) -> Result<Request, Error> {
    let mut request = Request::new(method, parse_url(url)?);
    request
        .headers
        .insert(ACCEPT, HeaderValue::from_static("application/json"));
    Ok(request)
}

pub(crate) fn parse_url(url: &str) -> Result<Url, Error> {
    Url::parse(url).map_err(|error| Error::Other(format!("invalid URL '{url}': {error}")))
}

fn header_value(value: &str) -> Result<HeaderValue, Error> {
    HeaderValue::from_str(value).map_err(|error| Error::Other(format!("invalid header: {error}")))
}

fn parse_json<T: DeserializeOwned>(response: &Response) -> Result<T, Error> {
    serde_json::from_slice(&response.body).map_err(Error::Json)
}

fn parse_oauth_error(response: &Response) -> String {
    let status = response.status;
    match serde_json::from_slice::<serde_json::Value>(&response.body) {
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
