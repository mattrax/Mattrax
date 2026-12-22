//! The Mattrax API client for one server.
//!
//! Every request presents one credential, chosen in this order: the OIDC token
//! in \`MTTX_OIDC_TOKEN\`, then a token GitHub Actions issues for this job, then
//! the session stored for the server. A stored session is sent as
//! \`Authorization: DPoP\` with a proof made by its key.

use bytes::Bytes;
use http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use http::{HeaderName, HeaderValue, Method, StatusCode};
use mttx_api::{
    AppleApnsCertificateSummary, AppleApnsStatus, ApproveDeploymentRequest, CompleteFileUploadRequest, CreateDeploymentRequest, CreateFileDownloadsRequest,
    CreateFileDownloadsResponse, CreateFileUploadPartsRequest, CreateFileUploadPartsResponse,
    CreateFileUploadsRequest, CreateFileUploadsResponse, CreateTenantRequest, CreateTenantResponse,
    DeploymentList, DeviceAction, DeviceActionType, DeviceAuthorizationRequest,
    DeviceDetail, DeviceList, DeviceMode, DevicePlatform, DeviceStatus, Health,
    ImportAppleApnsRequest, Problem, PutSecretRequest, SecretList,
    ServiceOutboxItem, SessionInfo, StartAppleApnsRequest, StartAppleApnsResponse,
    StartTenantLinkRequest, TenantList, TenantServices, TenantView, UploadedPartInput,
};
use mttx_config::ResolvedConfig;
use mttx_domain::{
    Deployment, DeploymentDetail, DeploymentVersion, FileInfo, SecretName, SecretVersionInfo,
    Sha256, Tenant, TenantId,
};
use mttx_egress::{Policy, Request, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;
use url::Url;

use crate::context::{Context, GithubOidc};
use crate::credentials::{Credentials, StoredCredential};
use crate::deployment::ApproveDeploymentError;
use crate::dpop::{self, DpopKey};
use crate::error::{ApiError, Error};

pub use mttx_api::DeviceAuthorization as DeviceAuthorizationResponse;
pub use mttx_api::SessionInfo as Session;

/// Default server URL used when no server is configured (Mattrax Cloud).
pub const CLOUD_URL: &str = "https://manage.mattrax.app";

const DPOP: HeaderName = HeaderName::from_static("dpop");

/// A Mattrax API client bound to one server.
pub struct Client {
    /// Normalised server base URL, without a trailing slash.
    server: String,
    /// The session stored for this server, if any.
    stored: Option<StoredCredential>,
    context: Context,
}

/// How a request proves who is calling.
enum Auth {
    /// A bearer token: an OIDC token from the environment or CI.
    Bearer(String),
    /// A stored session: the token, presented with a proof made by its key.
    Dpop { token: String, key: DpopKey },
}

/// A granted device sign-in. The token is bound to the key that polled for it.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct DeviceGrant {
    pub access_token: String,
    #[serde(default)]
    pub token_type: String,
}

/// One poll of the device sign-in.
#[derive(Debug)]
pub enum DeviceTokenOutcome {
    Granted(DeviceGrant),
    Pending,
    Denied,
    Expired,
}

impl Client {
    /// A client for \`server\` that presents the session stored for it.
    pub fn new(server: impl Into<String>, context: Context) -> Result<Self, Error> {
        let server = normalise_server(&server.into());
        let credentials = Credentials::load(&context).map_err(Error::Credentials)?;
        let stored = credentials.get(&server).cloned();
        Ok(Self {
            server,
            stored,
            context,
        })
    }

    /// A client that presents \`stored\` (or no session) rather than the record on disk.
    pub fn with_credential(
        server: impl Into<String>,
        context: Context,
        stored: Option<StoredCredential>,
    ) -> Self {
        Self {
            server: normalise_server(&server.into()),
            stored,
            context,
        }
    }

    pub fn server(&self) -> &str {
        &self.server
    }

    /// The host seams this client sends through and stores files with.
    pub fn context(&self) -> &Context {
        &self.context
    }

    /// The session stored for this server.
    pub fn stored(&self) -> Option<&StoredCredential> {
        self.stored.as_ref()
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

    /// The credential the next request presents: \`MTTX_OIDC_TOKEN\`, then the
    /// GitHub Actions token, then the stored session.
    async fn current_auth(&self) -> Result<Auth, Error> {
        if let Some(token) = &self.context.oidc_token {
            return Ok(Auth::Bearer(token.clone()));
        }
        if let Some(github) = &self.context.github_oidc {
            return Ok(Auth::Bearer(self.github_token(github).await?));
        }
        self.stored_auth()
    }

    /// The stored session, as its DPoP proof presents it.
    fn stored_auth(&self) -> Result<Auth, Error> {
        let Some(stored) = &self.stored else {
            return Err(Error::NotSignedIn {
                server: self.server.clone(),
            });
        };
        let key = stored.key.load().map_err(Error::Credentials)?;
        Ok(Auth::Dpop {
            token: stored.token.clone(),
            key,
        })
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

    /// The OIDC token GitHub Actions issues for this job, for this server.
    /// Requested for every command, so it never expires mid-run.
    async fn github_token(&self, oidc: &GithubOidc) -> Result<String, Error> {
        let separator = if oidc.request_url.contains('?') {
            '&'
        } else {
            '?'
        };
        let url = format!(
            "{}{separator}audience={}",
            oidc.request_url,
            url_escape(&self.server)
        );
        let mut request = json_request(Method::GET, &url)?;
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
        value
            .get("value")
            .and_then(|value| value.as_str())
            .map(str::to_owned)
            .ok_or_else(|| Error::Other("GitHub OIDC response has no value".to_owned()))
    }

    async fn send_authorised<B: Serialize + ?Sized>(
        &self,
        auth: &Auth,
        method: Method,
        url: &str,
        body: Option<&B>,
        accept: &'static str,
    ) -> Result<Response, Error> {
        let mut request = Request::new(method.clone(), parse_url(url)?);
        request
            .headers
            .insert(ACCEPT, HeaderValue::from_static(accept));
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
        Err(api_error(response.status, &response.body))
    }

    /// Calls an endpoint that returns JSON, authenticated with the credential in use.
    async fn call<T: DeserializeOwned, B: Serialize + ?Sized>(
        &self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> Result<T, Error> {
        let auth = self.current_auth().await?;
        let response = self
            .send_authorised(&auth, method, &self.api_url(path), body, "application/json")
            .await?;
        decode(&response.body)
    }

    /// Calls an endpoint whose response has no body.
    async fn call_empty<B: Serialize + ?Sized>(
        &self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> Result<(), Error> {
        let auth = self.current_auth().await?;
        self.send_authorised(&auth, method, &self.api_url(path), body, "application/json")
            .await?;
        Ok(())
    }

    /// Ends the stored session on the server. Always uses the stored key, even
    /// when another credential is in use for other requests.
    pub async fn sign_out_stored(&self) -> Result<(), Error> {
        let auth = self.stored_auth()?;
        self.send_authorised::<()>(
            &auth,
            Method::DELETE,
            &self.api_url("/auth/session"),
            None,
            "application/json",
        )
        .await?;
        Ok(())
    }

    /// GET /health (no authentication).
    ///
    /// Returns the report for both \`200\` and \`503\`. A \`503\` report means a
    /// dependency is down, and its fields say which.
    pub async fn health(&self) -> Result<Health, Error> {
        let response = self
            .send(json_request(Method::GET, &self.api_url("/health"))?)
            .await?;
        let status = response.status;
        let unhealthy = status == StatusCode::SERVICE_UNAVAILABLE;
        if status.is_success() || unhealthy {
            return decode(&response.body);
        }
        Err(api_error(status, &response.body))
    }

    /// Starts a device sign-in. With a tenant, the approval offers that tenant's
    /// sign-in options. Without one, it offers the server's.
    pub async fn device_authorization(
        &self,
        tenant: Option<&TenantId>,
    ) -> Result<DeviceAuthorizationResponse, Error> {
        let body = DeviceAuthorizationRequest {
            tenant: tenant.cloned(),
        };
        let mut request = json_request(
            Method::POST,
            &format!("{}/oauth/device_authorization", self.server),
        )?;
        request
            .headers
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        request.body = Bytes::from(serde_json::to_vec(&body)?);
        let response = self.send(request).await?;
        if !response.status.is_success() {
            return Err(api_error(response.status, &response.body));
        }
        decode(&response.body)
    }

    /// Polls the device sign-in. The proof is made with the key the session
    /// will be bound to.
    pub async fn device_token(
        &self,
        key: &DpopKey,
        device_code: &str,
    ) -> Result<DeviceTokenOutcome, Error> {
        let url = format!("{}/oauth/token", self.server);
        let proof = self.proof(key, &Method::POST, &parse_url(&url)?, None)?;
        let mut request = json_request(Method::POST, &url)?;
        request.headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/x-www-form-urlencoded"),
        );
        request.body = Bytes::from(
            url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs([
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                    ("device_code", device_code),
                ])
                .finish(),
        );
        request.headers.insert(DPOP, header_value(&proof)?);
        let response = self.send(request).await?;
        if response.status.is_success() {
            return Ok(DeviceTokenOutcome::Granted(decode(&response.body)?));
        }
        let value: serde_json::Value = serde_json::from_slice(&response.body).unwrap_or_default();
        match value.get("error").and_then(|value| value.as_str()) {
            Some("authorization_pending") => Ok(DeviceTokenOutcome::Pending),
            Some("access_denied") => Ok(DeviceTokenOutcome::Denied),
            Some("expired_token") => Ok(DeviceTokenOutcome::Expired),
            Some(other) => Err(Error::Other(format!(
                "sign-in failed: {other}: {}",
                value
                    .get("error_description")
                    .and_then(|value| value.as_str())
                    .unwrap_or("the server refused the sign-in")
            ))),
            None => Err(Error::Other(format!(
                "sign-in failed: the server answered {} without an error",
                response.status
            ))),
        }
    }

    /// The signed-in session, as the stored credential presents it.
    pub async fn session(&self) -> Result<Session, Error> {
        self.call::<SessionInfo, ()>(Method::GET, "/auth/session", None)
            .await
    }

    /// The session a token and key would present, before it is stored.
    pub async fn session_with_key(&self, token: &str, key: &DpopKey) -> Result<Session, Error> {
        let auth = Auth::Dpop {
            token: token.to_owned(),
            key: key.clone(),
        };
        let response = self
            .send_authorised::<()>(
                &auth,
                Method::GET,
                &self.api_url("/auth/session"),
                None,
                "application/json",
            )
            .await?;
        decode(&response.body)
    }

    pub async fn list_tenants(&self, deleted: bool) -> Result<TenantList, Error> {
        let path = if deleted {
            "/tenants?deleted=true"
        } else {
            "/tenants"
        };
        self.call::<TenantList, ()>(Method::GET, path, None).await
    }

    /// Creates a tenant under the client-chosen \`tenant_id\`. Retrying with the
    /// same ID is recognised by the server.
    pub async fn create_tenant(
        &self,
        tenant_id: &TenantId,
        name: &str,
    ) -> Result<CreateTenantResponse, Error> {
        self.call(
            Method::POST,
            "/tenants",
            Some(&CreateTenantRequest {
                tenant_id: tenant_id.clone(),
                name: name.to_owned(),
                return_to: None,
            }),
        )
        .await
    }

    pub async fn get_tenant(&self, id: &TenantId) -> Result<TenantView, Error> {
        self.call::<TenantView, ()>(Method::GET, &format!("/tenants/{id}"), None)
            .await
    }

    pub async fn delete_tenant(&self, id: &TenantId) -> Result<Tenant, Error> {
        self.call::<Tenant, ()>(Method::DELETE, &format!("/tenants/{id}"), None)
            .await
    }

    pub async fn restore_tenant(&self, id: &TenantId) -> Result<Tenant, Error> {
        self.call::<Tenant, ()>(Method::POST, &format!("/tenants/{id}/restore"), None)
            .await
    }

    pub async fn list_secrets(
        &self,
        tenant: &TenantId,
        include_deleted: bool,
    ) -> Result<SecretList, Error> {
        let path = if include_deleted {
            format!("/tenants/{tenant}/secrets?include_deleted=true")
        } else {
            format!("/tenants/{tenant}/secrets")
        };
        self.call::<SecretList, ()>(Method::GET, &path, None).await
    }

    pub async fn put_secret(
        &self,
        tenant: &TenantId,
        name: &SecretName,
        value: &str,
    ) -> Result<SecretVersionInfo, Error> {
        self.call(
            Method::PUT,
            &format!("/tenants/{tenant}/secrets/{name}"),
            Some(&PutSecretRequest {
                value: value.to_owned(),
            }),
        )
        .await
    }

    pub async fn delete_secret(&self, tenant: &TenantId, name: &SecretName) -> Result<(), Error> {
        self.call_empty::<()>(Method::DELETE, &format!("/tenants/{tenant}/secrets/{name}"), None)
            .await
    }

    pub async fn create_deployment(
        &self,
        tenant: &TenantId,
        config: ResolvedConfig,
        message: Option<String>,
    ) -> Result<Deployment, Error> {
        self.call(
            Method::POST,
            &format!("/tenants/{tenant}/deployments"),
            Some(&CreateDeploymentRequest { config, message }),
        )
        .await
    }

    pub async fn list_deployments(
        &self,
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
        self.call::<DeploymentList, ()>(Method::GET, &path, None)
            .await
    }

    pub async fn get_deployment(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<DeploymentDetail, Error> {
        self.call::<DeploymentDetail, ()>(
            Method::GET,
            &format!("/tenants/{tenant}/deployments/{version}"),
            None,
        )
        .await
    }

    pub async fn get_deployment_config(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<ResolvedConfig, Error> {
        self.call::<ResolvedConfig, ()>(
            Method::GET,
            &format!("/tenants/{tenant}/deployments/{version}/config"),
            None,
        )
        .await
    }

    /// The deployment's configuration as the YAML a tenant repository holds.
    /// The client adds \`tenant.id\` and \`tenant.server\`.
    pub async fn get_deployment_config_yaml(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<String, Error> {
        let auth = self.current_auth().await?;
        let response = self
            .send_authorised::<()>(
                &auth,
                Method::GET,
                &self.api_url(&format!(
                    "/tenants/{tenant}/deployments/{version}/config.yaml"
                )),
                None,
                "application/yaml",
            )
            .await?;
        String::from_utf8(response.body.to_vec())
            .map_err(|error| Error::Other(format!("configuration is not UTF-8: {error}")))
    }

    /// Approves a deployment, which activates it. The failures a caller can act
    /// on are typed; see [\`ApproveDeploymentError\`].
    pub async fn approve_deployment(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
        force: bool,
    ) -> Result<Deployment, ApproveDeploymentError> {
        self.call::<Deployment, _>(
            Method::POST,
            &format!("/tenants/{tenant}/deployments/{version}/approve"),
            Some(&ApproveDeploymentRequest {
                force: force.then_some(true),
            }),
        )
        .await
        .map_err(ApproveDeploymentError::from_error)
    }

    pub async fn create_file_uploads(
        &self,
        tenant: &TenantId,
        files: Vec<mttx_api::FileUploadSpec>,
    ) -> Result<CreateFileUploadsResponse, Error> {
        self.call(
            Method::POST,
            &format!("/tenants/{tenant}/files/uploads"),
            Some(&CreateFileUploadsRequest { files }),
        )
        .await
    }

    pub async fn create_file_upload_parts(
        &self,
        tenant: &TenantId,
        upload_id: &str,
        parts: Vec<u32>,
    ) -> Result<CreateFileUploadPartsResponse, Error> {
        self.call(
            Method::POST,
            &format!("/tenants/{tenant}/files/uploads/{upload_id}/parts"),
            Some(&CreateFileUploadPartsRequest { parts }),
        )
        .await
    }

    pub async fn complete_file_upload(
        &self,
        tenant: &TenantId,
        upload_id: &str,
        parts: Vec<UploadedPartInput>,
    ) -> Result<FileInfo, Error> {
        self.call(
            Method::POST,
            &format!("/tenants/{tenant}/files/uploads/{upload_id}/complete"),
            Some(&CompleteFileUploadRequest { parts }),
        )
        .await
    }

    pub async fn abort_file_upload(&self, tenant: &TenantId, upload_id: &str) -> Result<(), Error> {
        self.call_empty::<()>(
            Method::DELETE,
            &format!("/tenants/{tenant}/files/uploads/{upload_id}"),
            None,
        )
        .await
    }

    pub async fn create_file_downloads(
        &self,
        tenant: &TenantId,
        hashes: Vec<Sha256>,
    ) -> Result<CreateFileDownloadsResponse, Error> {
        self.call(
            Method::POST,
            &format!("/tenants/{tenant}/files/downloads"),
            Some(&CreateFileDownloadsRequest { sha256: hashes }),
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn list_devices(
        &self,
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
        self.call::<DeviceList, ()>(Method::GET, &path, None).await
    }

    pub async fn get_device(&self, tenant: &TenantId, device: &str) -> Result<DeviceDetail, Error> {
        self.call::<DeviceDetail, ()>(
            Method::GET,
            &format!("/tenants/{tenant}/devices/{device}"),
            None,
        )
        .await
    }

    pub async fn create_device_action(
        &self,
        tenant: &TenantId,
        device: &str,
        action_type: DeviceActionType,
    ) -> Result<DeviceAction, Error> {
        self.call(
            Method::POST,
            &format!("/tenants/{tenant}/devices/{device}/actions"),
            Some(&action_type),
        )
        .await
    }

    pub async fn get_device_action(
        &self,
        tenant: &TenantId,
        device: &str,
        action: &str,
    ) -> Result<DeviceAction, Error> {
        self.call::<DeviceAction, ()>(
            Method::GET,
            &format!("/tenants/{tenant}/devices/{device}/actions/{action}"),
            None,
        )
        .await
    }

    pub async fn cancel_device_action(
        &self,
        tenant: &TenantId,
        device: &str,
        action: &str,
    ) -> Result<DeviceAction, Error> {
        self.call::<DeviceAction, ()>(
            Method::DELETE,
            &format!("/tenants/{tenant}/devices/{device}/actions/{action}"),
            None,
        )
        .await
    }

    pub async fn delete_device(&self, tenant: &TenantId, device: &str) -> Result<(), Error> {
        self.call_empty::<()>(
            Method::DELETE,
            &format!("/tenants/{tenant}/devices/{device}"),
            None,
        )
        .await
    }

    pub async fn start_apple_apns_request(
        &self,
        tenant: &TenantId,
        apple_id: &str,
    ) -> Result<StartAppleApnsResponse, Error> {
        self.call(
            Method::POST,
            &format!("/tenants/{tenant}/apple/apns/requests"),
            Some(&StartAppleApnsRequest {
                apple_id: apple_id.to_owned(),
            }),
        )
        .await
    }

    pub async fn import_apple_apns(
        &self,
        tenant: &TenantId,
        request: &ImportAppleApnsRequest,
    ) -> Result<AppleApnsCertificateSummary, Error> {
        self.call(
            Method::POST,
            &format!("/tenants/{tenant}/apple/apns/import"),
            Some(request),
        )
        .await
    }

    pub async fn get_apple_apns(&self, tenant: &TenantId) -> Result<AppleApnsStatus, Error> {
        self.call::<AppleApnsStatus, ()>(Method::GET, &format!("/tenants/{tenant}/apple/apns"), None)
            .await
    }

    /// The tenant's Mattrax Services link and its warnings.
    pub async fn get_tenant_services(&self, tenant: &TenantId) -> Result<TenantServices, Error> {
        self.call::<TenantServices, ()>(Method::GET, &format!("/tenants/{tenant}/services"), None)
            .await
    }

    /// Starts linking the tenant to Mattrax Services. The response carries the
    /// approval link to open, unless the link is already active.
    pub async fn start_tenant_services_link(
        &self,
        tenant: &TenantId,
    ) -> Result<mttx_api::StartTenantLinkResponse, Error> {
        self.call(
            Method::POST,
            &format!("/tenants/{tenant}/services/link"),
            Some(&StartTenantLinkRequest::default()),
        )
        .await
    }

    pub async fn get_tenant_service_outbox(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<ServiceOutboxItem, Error> {
        self.call::<ServiceOutboxItem, ()>(
            Method::GET,
            &format!("/tenants/{tenant}/services/outbox/{}", url_escape(id)),
            None,
        )
        .await
    }

    pub async fn unlink_tenant_services(&self, tenant: &TenantId) -> Result<TenantServices, Error> {
        self.call::<TenantServices, ()>(Method::DELETE, &format!("/tenants/{tenant}/services"), None)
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

/// Decodes a JSON body. An empty body decodes as \`null\`, for endpoints that
/// answer without content.
fn decode<T: DeserializeOwned>(body: &[u8]) -> Result<T, Error> {
    if body.is_empty() {
        return serde_json::from_slice(b"null").map_err(Error::Json);
    }
    serde_json::from_slice(body).map_err(Error::Json)
}

fn parse_json<T: DeserializeOwned>(response: &Response) -> Result<T, Error> {
    serde_json::from_slice(&response.body).map_err(Error::Json)
}

/// The error for a failed response, with the server's problem when it sent one.
fn api_error(status: StatusCode, body: &[u8]) -> Error {
    Error::Api(Box::new(ApiError {
        status,
        problem: parse_problem_bytes(status, body),
    }))
}

/// Normalises a server address: trims blanks and trailing slashes, and drops a
/// trailing \`/api/v1\`, so \`https://mdm.acme.com/api/v1/\` and
/// \`https://mdm.acme.com\` name the same server.
pub fn normalise_server(server: &str) -> String {
    let trimmed = server.trim().trim_end_matches('/');
    let base = trimmed.strip_suffix("/api/v1").unwrap_or(trimmed);
    base.to_owned()
}

fn parse_problem_bytes(status: StatusCode, bytes: &[u8]) -> Problem {
    if let Ok(problem) = serde_json::from_slice::<Problem>(bytes) {
        return problem;
    }
    let detail = String::from_utf8_lossy(bytes).trim().to_owned();
    Problem::new(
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
    )
}