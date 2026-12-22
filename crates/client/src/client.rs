//! The Mattrax API client for one server.
//!
//! Calls are made through the endpoint constants in `mttx_api`: the constant
//! supplies the method, path, request encoding and response decoding, and the
//! error is decoded into that endpoint's typed error enum. Every request
//! presents one credential, chosen in this order: the OIDC token in
//! `MTTX_OIDC_TOKEN`, then a token GitHub Actions issues for this job, then
//! the session stored for the server. A stored session is sent as
//! `Authorization: DPoP` with a proof made by its key.

use http::header::{ACCEPT, AUTHORIZATION};
use http::{HeaderValue, Method, StatusCode};
use mttx_api::*;
use mttx_config::ResolvedConfig;
use mttx_domain::{
    Deployment, DeploymentDetail, DeploymentVersion, FileInfo, SecretName, SecretVersionInfo,
    Sha256, Tenant, TenantId,
};
use mttx_egress::{Policy, Request, Response};
use ruse::client::{Args, Client as RuseClient, ClientError};
use ruse::one_of::{Three, Two};
use ruse::security::Redacted;
use serde::de::DeserializeOwned;
use url::Url;

use crate::context::{Context, GithubOidc};
use crate::credentials::{Credentials, StoredCredential};
use crate::deployment::ApproveDeploymentError;
use crate::dpop::DpopKey;
use crate::error::{ApiError, ApiFailure, CallError, Error};
use crate::transport::{Auth, RuseTransport};

pub use mttx_api::DeviceAuthorization as DeviceAuthorizationResponse;
pub use mttx_api::SessionInfo as Session;

/// Default server URL used when no server is configured (Mattrax Cloud).
pub const CLOUD_URL: &str = "https://manage.mattrax.app";

/// A Mattrax API client bound to one server.
pub struct Client {
    /// Normalised server base URL, without a trailing slash.
    server: String,
    /// The session stored for this server, if any.
    stored: Option<StoredCredential>,
    context: Context,
}

/// A granted device sign-in. The token is bound to the key that polled for it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct DeviceGrant {
    pub access_token: String,
    #[serde(default)]
    pub token_type: String,
}

/// One poll of the device sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceTokenOutcome {
    Granted(DeviceGrant),
    Pending,
    Denied,
    Expired,
}

macro_rules! platform_ruse_client {
    ($transport:expr, $base:expr) => {{
        use mttx_api::access::{
            ApnsRead, ApnsWrite, DeploymentsApprove, DeploymentsRead, DeploymentsWrite, DevicesManage,
            DevicesRead, DevicesSelfEnroll, SecretsRead, SecretsWrite, Session, TenantAdmin,
            TenantCreator, TenantPermission, TenantPermissionIncludingDeleted, TenantsWrite,
        };
        let empty = || Redacted::new(String::new());
        let session_credentials = || Two::A(empty());
        let tenant_credentials = || Three::A(empty());
        RuseClient::new($transport)
            .base_url($base)
            .authenticate::<Session>(session_credentials())
            .authenticate::<TenantCreator>(session_credentials())
            .authenticate::<TenantAdmin>(tenant_credentials())
            .authenticate::<TenantPermission<ApnsRead>>(tenant_credentials())
            .authenticate::<TenantPermission<ApnsWrite>>(tenant_credentials())
            .authenticate::<TenantPermission<DeploymentsApprove>>(tenant_credentials())
            .authenticate::<TenantPermission<DeploymentsRead>>(tenant_credentials())
            .authenticate::<TenantPermission<DeploymentsWrite>>(tenant_credentials())
            .authenticate::<TenantPermission<DevicesManage>>(tenant_credentials())
            .authenticate::<TenantPermission<DevicesRead>>(tenant_credentials())
            .authenticate::<TenantPermission<DevicesSelfEnroll>>(tenant_credentials())
            .authenticate::<TenantPermission<SecretsRead>>(tenant_credentials())
            .authenticate::<TenantPermission<SecretsWrite>>(tenant_credentials())
            .authenticate::<TenantPermission<TenantsWrite>>(tenant_credentials())
            .authenticate::<TenantPermissionIncludingDeleted<ApnsRead>>(tenant_credentials())
            .authenticate::<TenantPermissionIncludingDeleted<ApnsWrite>>(tenant_credentials())
            .authenticate::<TenantPermissionIncludingDeleted<DeploymentsApprove>>(tenant_credentials())
            .authenticate::<TenantPermissionIncludingDeleted<DeploymentsRead>>(tenant_credentials())
            .authenticate::<TenantPermissionIncludingDeleted<DeploymentsWrite>>(tenant_credentials())
            .authenticate::<TenantPermissionIncludingDeleted<DevicesManage>>(tenant_credentials())
            .authenticate::<TenantPermissionIncludingDeleted<DevicesRead>>(tenant_credentials())
            .authenticate::<TenantPermissionIncludingDeleted<DevicesSelfEnroll>>(tenant_credentials())
            .authenticate::<TenantPermissionIncludingDeleted<SecretsRead>>(tenant_credentials())
            .authenticate::<TenantPermissionIncludingDeleted<SecretsWrite>>(tenant_credentials())
            .authenticate::<TenantPermissionIncludingDeleted<TenantsWrite>>(tenant_credentials())
    }};
}

impl Client {
    /// A client for `server` that presents the session stored for it.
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

    /// A client that presents `stored` (or no session) rather than the record on disk.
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

    fn api_base(&self) -> String {
        format!("{}/api/v1", self.server)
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

    /// The credential the next request presents: `MTTX_OIDC_TOKEN`, then the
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

    /// Builds a Ruse client with placeholder credentials for every access
    /// middleware. The real credential is applied by the transport, which
    /// replaces these placeholder headers.
    fn platform_client(&self, base: String, auth: Auth) -> PlatformClient {
        let transport = RuseTransport {
            context: self.context.clone(),
            auth,
        };
        platform_ruse_client!(transport, base)
    }

    /// Ends the stored session on the server. Always uses the stored key, even
    /// when another credential is in use for other requests.
    pub async fn sign_out_stored(&self) -> Result<(), Error> {
        let auth = self.stored_auth()?;
        let client = self.platform_client(self.server.clone(), auth);
        let endpoint = DELETE_SESSION;
        match endpoint.call(&client, Args::new((), (), (), ruse::NoPayload)).await {
            Ok(_) => Ok(()),
            Err(error) => Err(map_ruse_error::<DeleteSessionError, _>(error).into_error()),
        }
    }

    /// GET /health (no authentication).
    ///
    /// Returns the report for both `200` and `503`. A `503` report means a
    /// dependency is down, and its fields say which.
    pub async fn health(&self) -> Result<Health, CallError<CommonError>> {
        let client = self.platform_client(self.api_base(), Auth::None);
        match GET_HEALTH
            .call(&client, Args::new((), (), (), ruse::NoPayload))
            .await
        {
            Ok(responses) => responses.take::<Health, _>().map_err(|_| {
                CallError::Other(Error::Other(
                    "the server returned an unexpected health report".to_owned(),
                ))
            }),
            Err(ClientError::Declared(errors)) => match errors.take::<HealthUnavailable, _>() {
                Ok(HealthUnavailable(health)) => Ok(health),
                Err(_) => Err(CallError::Other(Error::Other(
                    "the server returned an unexpected health report".to_owned(),
                ))),
            },
            Err(error) => Err(map_ruse_error_other(error)),
        }
    }

    /// Starts a device sign-in. With a tenant, the approval offers that tenant's
    /// sign-in options. Without one, it offers the server's.
    pub async fn device_authorization(
        &self,
        tenant: Option<&TenantId>,
    ) -> Result<DeviceAuthorizationResponse, CallError<PostOAuthDeviceAuthorizationError>> {
        let payload = DeviceAuthorizationRequest {
            tenant: tenant.cloned(),
        };
        let client = self.platform_client(self.server.clone(), Auth::None);
        match POST_OAUTH_DEVICE_AUTHORIZATION
            .call(&client, Args::new((), (), (), payload))
            .await
        {
            Ok(responses) => responses.take::<DeviceAuthorization, _>().map_err(|_| {
                CallError::Other(Error::Other(
                    "the server returned an unexpected device authorization".to_owned(),
                ))
            }),
            Err(error) => Err(map_ruse_error::<PostOAuthDeviceAuthorizationError, _>(error)),
        }
    }

    /// Polls the device sign-in with the key the session will be bound to.
    pub async fn device_token_typed(
        &self,
        key: &DpopKey,
        device_code: &str,
    ) -> Result<DeviceGrant, CallError<PostOAuthTokenError>> {
        let auth = Auth::ProofOnly { key: key.clone() };
        let client = self.platform_client(self.server.clone(), auth);
        let body = ruse::Body::from(
            url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs([
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                    ("device_code", device_code),
                ])
                .finish(),
        );
        let response = match POST_OAUTH_TOKEN
            .call_raw(&client, Args::new((), (), (), body))
            .await
        {
            Ok(response) => response,
            Err(error) => return Err(map_ruse_error::<PostOAuthTokenError, _>(error)),
        };
        let status = response.status();
        let bytes = response
            .into_body()
            .collect()
            .await
            .map_err(|error| CallError::Other(Error::Other(format!("could not read response: {error}"))))?;
        if status.is_success() {
            return serde_json::from_slice::<DeviceGrant>(&bytes)
                .map_err(|error| CallError::Other(Error::Json(error)));
        }
        let problem = parse_problem_bytes(status, &bytes);
        let error = serde_json::from_slice::<PostOAuthTokenError>(&bytes)
            .unwrap_or(PostOAuthTokenError::Unrecognised);
        Err(CallError::Api(Box::new(ApiFailure {
            status,
            problem,
            error,
        })))
    }

    /// Polls the device sign-in.
    pub async fn device_token(
        &self,
        key: &DpopKey,
        device_code: &str,
    ) -> Result<DeviceTokenOutcome, Error> {
        match self.device_token_typed(key, device_code).await {
            Ok(grant) => Ok(DeviceTokenOutcome::Granted(grant)),
            Err(CallError::Api(failure)) => match failure.error {
                PostOAuthTokenError::AuthorizationPending => Ok(DeviceTokenOutcome::Pending),
                PostOAuthTokenError::AccessDenied => Ok(DeviceTokenOutcome::Denied),
                PostOAuthTokenError::ExpiredToken => Ok(DeviceTokenOutcome::Expired),
                PostOAuthTokenError::InvalidGrant => Ok(DeviceTokenOutcome::Denied),
                PostOAuthTokenError::ServerError | PostOAuthTokenError::Unrecognised => {
                    Err(failure.into_error())
                }
            },
            Err(other) => Err(other.into_error()),
        }
    }

    /// The signed-in session, as the stored credential presents it.
    pub async fn session_typed(&self) -> Result<Session, CallError<GetSessionError>> {
        let auth = self.current_auth().await.map_err(CallError::Other)?;
        let client = self.platform_client(self.server.clone(), auth);
        match GET_SESSION
            .call(&client, Args::new((), (), (), ruse::NoPayload))
            .await
        {
            Ok(responses) => responses.take::<SessionInfo, _>().map_err(|_| {
                CallError::Other(Error::Other(
                    "the server returned an unexpected session".to_owned(),
                ))
            }),
            Err(error) => Err(map_ruse_error::<GetSessionError, _>(error)),
        }
    }

    /// The signed-in session, as the stored credential presents it.
    pub async fn session(&self) -> Result<Session, Error> {
        self.session_typed().await.map_err(CallError::into_error)
    }

    /// The session a token and key would present, before it is stored.
    pub async fn session_with_key_typed(
        &self,
        token: &str,
        key: &DpopKey,
    ) -> Result<Session, CallError<GetSessionError>> {
        let auth = Auth::Dpop {
            token: token.to_owned(),
            key: key.clone(),
        };
        let client = self.platform_client(self.server.clone(), auth);
        match GET_SESSION
            .call(&client, Args::new((), (), (), ruse::NoPayload))
            .await
        {
            Ok(responses) => responses.take::<SessionInfo, _>().map_err(|_| {
                CallError::Other(Error::Other(
                    "the server returned an unexpected session".to_owned(),
                ))
            }),
            Err(error) => Err(map_ruse_error::<GetSessionError, _>(error)),
        }
    }

    /// The session a token and key would present, before it is stored.
    pub async fn session_with_key(&self, token: &str, key: &DpopKey) -> Result<Session, Error> {
        self.session_with_key_typed(token, key)
            .await
            .map_err(CallError::into_error)
    }

    pub async fn list_tenants(&self, deleted: bool) -> Result<TenantList, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let query = ListTenantsQuery {
            deleted: deleted.then_some(true),
        };
        match LIST_TENANTS
            .call(&client, Args::new((), query, (), ruse::NoPayload))
            .await
        {
            Ok(responses) => take_into_error::<TenantList, _, _>(responses),
            Err(error) => Err(map_ruse_error::<ListTenantsError, _>(error).into_error()),
        }
    }

    /// Creates a tenant under the client-chosen `tenant_id`. Retrying with the
    /// same ID is recognised by the server.
    pub async fn create_tenant_typed(
        &self,
        tenant_id: &TenantId,
        name: &str,
    ) -> Result<CreateTenantResponse, CallError<CreateTenantError>> {
        let auth = self.current_auth().await.map_err(CallError::Other)?;
        let client = self.platform_client(self.api_base(), auth);
        let payload = CreateTenantRequest {
            tenant_id: tenant_id.clone(),
            name: name.to_owned(),
            return_to: None,
        };
        match CREATE_TENANT
            .call(&client, Args::new((), (), (), payload))
            .await
        {
            Ok(responses) => take::<CreateTenantResponse, CreateTenantError, _, _>(responses),
            Err(error) => Err(map_ruse_error::<CreateTenantError, _>(error)),
        }
    }

    /// Creates a tenant under the client-chosen `tenant_id`.
    pub async fn create_tenant(
        &self,
        tenant_id: &TenantId,
        name: &str,
    ) -> Result<CreateTenantResponse, Error> {
        self.create_tenant_typed(tenant_id, name)
            .await
            .map_err(CallError::into_error)
    }

    pub async fn get_tenant_typed(
        &self,
        id: &TenantId,
    ) -> Result<TenantView, CallError<GetTenantError>> {
        let auth = self.current_auth().await.map_err(CallError::Other)?;
        let client = self.platform_client(self.api_base(), auth);
        let path = TenantPath {
            tenant: id.clone(),
        };
        match GET_TENANT
            .call(&client, Args::new(path, (), (), ruse::NoPayload))
            .await
        {
            Ok(responses) => take::<TenantView, GetTenantError, _, _>(responses),
            Err(error) => Err(map_ruse_error::<GetTenantError, _>(error)),
        }
    }

    pub async fn get_tenant(&self, id: &TenantId) -> Result<TenantView, Error> {
        self.get_tenant_typed(id).await.map_err(CallError::into_error)
    }

    pub async fn delete_tenant(&self, id: &TenantId) -> Result<Tenant, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = TenantPath {
            tenant: id.clone(),
        };
        match DELETE_TENANT
            .call(&client, Args::new(path, (), (), ruse::NoPayload))
            .await
        {
            Ok(responses) => take_into_error::<Tenant, _, _>(responses),
            Err(error) => Err(map_ruse_error::<DeleteTenantError, _>(error).into_error()),
        }
    }

    pub async fn restore_tenant(&self, id: &TenantId) -> Result<Tenant, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = TenantPath {
            tenant: id.clone(),
        };
        match RESTORE_TENANT
            .call(&client, Args::new(path, (), (), ruse::NoPayload))
            .await
        {
            Ok(responses) => take_into_error::<Tenant, _, _>(responses),
            Err(error) => Err(map_ruse_error::<RestoreTenantError, _>(error).into_error()),
        }
    }

    pub async fn list_secrets(
        &self,
        tenant: &TenantId,
        include_deleted: bool,
    ) -> Result<SecretList, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = TenantPath {
            tenant: tenant.clone(),
        };
        let query = ListSecretsQuery {
            include_deleted: include_deleted.then_some(true),
        };
        match LIST_SECRETS
            .call(&client, Args::new(path, query, (), ruse::NoPayload))
            .await
        {
            Ok(responses) => take_into_error::<SecretList, _, _>(responses),
            Err(error) => Err(map_ruse_error::<ListSecretsError, _>(error).into_error()),
        }
    }

    pub async fn put_secret(
        &self,
        tenant: &TenantId,
        name: &SecretName,
        value: &str,
    ) -> Result<SecretVersionInfo, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = SecretPath {
            tenant: tenant.clone(),
            name: name.clone(),
        };
        let payload = PutSecretRequest {
            value: value.to_owned(),
        };
        match PUT_SECRET
            .call(&client, Args::new(path, (), (), payload))
            .await
        {
            Ok(responses) => take_into_error::<SecretVersionInfo, _, _>(responses),
            Err(error) => Err(map_ruse_error::<PutSecretError, _>(error).into_error()),
        }
    }

    pub async fn delete_secret(&self, tenant: &TenantId, name: &SecretName) -> Result<(), Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = SecretPath {
            tenant: tenant.clone(),
            name: name.clone(),
        };
        match DELETE_SECRET
            .call(&client, Args::new(path, (), (), ruse::NoPayload))
            .await
        {
            Ok(_) => Ok(()),
            Err(error) => Err(map_ruse_error::<DeleteSecretError, _>(error).into_error()),
        }
    }

    pub async fn create_deployment(
        &self,
        tenant: &TenantId,
        config: ResolvedConfig,
        message: Option<String>,
    ) -> Result<Deployment, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = TenantPath {
            tenant: tenant.clone(),
        };
        let payload = CreateDeploymentRequest { config, message };
        match CREATE_DEPLOYMENT
            .call(&client, Args::new(path, (), (), payload))
            .await
        {
            Ok(responses) => take_into_error::<Deployment, _, _>(responses),
            Err(error) => Err(map_ruse_error::<CreateDeploymentError, _>(error).into_error()),
        }
    }

    pub async fn list_deployments(
        &self,
        tenant: &TenantId,
        limit: Option<u32>,
        cursor: Option<DeploymentVersion>,
    ) -> Result<DeploymentList, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = TenantPath {
            tenant: tenant.clone(),
        };
        let query = ListDeploymentsQuery { limit, cursor };
        match LIST_DEPLOYMENTS
            .call(&client, Args::new(path, query, (), ruse::NoPayload))
            .await
        {
            Ok(responses) => take_into_error::<DeploymentList, _, _>(responses),
            Err(error) => Err(map_ruse_error::<ListDeploymentsError, _>(error).into_error()),
        }
    }

    pub async fn get_deployment(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<DeploymentDetail, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = DeploymentPath {
            tenant: tenant.clone(),
            version,
        };
        match GET_DEPLOYMENT
            .call(&client, Args::new(path, (), (), ruse::NoPayload))
            .await
        {
            Ok(responses) => take_into_error::<DeploymentDetail, _, _>(responses),
            Err(error) => Err(map_ruse_error::<GetDeploymentError, _>(error).into_error()),
        }
    }

    pub async fn get_deployment_config(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<ResolvedConfig, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = DeploymentPath {
            tenant: tenant.clone(),
            version,
        };
        match GET_DEPLOYMENT_CONFIG
            .call(&client, Args::new(path, (), (), ruse::NoPayload))
            .await
        {
            Ok(responses) => {
                take_into_error::<ResolvedConfig, _, _>(responses)
            }
            Err(error) => Err(map_ruse_error::<GetDeploymentConfigError, _>(error).into_error()),
        }
    }

    /// The deployment's configuration as the YAML a tenant repository holds.
    /// The client adds `tenant.id` and `tenant.server`.
    pub async fn get_deployment_config_yaml_typed(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<String, CallError<GetDeploymentConfigYamlError>> {
        let auth = self.current_auth().await.map_err(CallError::Other)?;
        let client = self.platform_client(self.api_base(), auth);
        let path = DeploymentPath {
            tenant: tenant.clone(),
            version,
        };
        match GET_DEPLOYMENT_CONFIG_YAML
            .call(&client, Args::new(path, (), (), ruse::NoPayload))
            .await
        {
            Ok(responses) => take::<String, GetDeploymentConfigYamlError, _, _>(responses),
            Err(error) => Err(map_ruse_error::<GetDeploymentConfigYamlError, _>(error)),
        }
    }

    /// The deployment's configuration as YAML.
    pub async fn get_deployment_config_yaml(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<String, Error> {
        self.get_deployment_config_yaml_typed(tenant, version)
            .await
            .map_err(CallError::into_error)
    }

    /// Approves a deployment, returning the endpoint's typed error.
    pub async fn approve_deployment_typed(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
        force: bool,
    ) -> Result<Deployment, CallError<mttx_api::ApproveDeploymentError>> {
        let auth = self.current_auth().await.map_err(CallError::Other)?;
        let client = self.platform_client(self.api_base(), auth);
        let path = DeploymentPath {
            tenant: tenant.clone(),
            version,
        };
        let payload = ApproveDeploymentRequest {
            force: force.then_some(true),
        };
        match APPROVE_DEPLOYMENT
            .call(&client, Args::new(path, (), (), payload))
            .await
        {
            Ok(responses) => take::<Deployment, mttx_api::ApproveDeploymentError, _, _>(responses),
            Err(error) => Err(map_ruse_error::<mttx_api::ApproveDeploymentError, _>(error)),
        }
    }

    /// Approves a deployment, which activates it. The failures a caller can act
    /// on are typed; see [`ApproveDeploymentError`].
    pub async fn approve_deployment(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
        force: bool,
    ) -> Result<Deployment, ApproveDeploymentError> {
        match self.approve_deployment_typed(tenant, version, force).await {
            Ok(deployment) => Ok(deployment),
            Err(CallError::Api(failure)) => {
                let failure = *failure;
                let fallback = Error::Api(Box::new(ApiError {
                    status: failure.status,
                    problem: failure.problem,
                }));
                Err(ApproveDeploymentError::from_api(failure.error, fallback))
            }
            Err(CallError::Other(error)) => Err(ApproveDeploymentError::Failed(error)),
        }
    }

    pub async fn create_file_uploads(
        &self,
        tenant: &TenantId,
        files: Vec<FileUploadSpec>,
    ) -> Result<CreateFileUploadsResponse, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = TenantPath {
            tenant: tenant.clone(),
        };
        let payload = CreateFileUploadsRequest { files };
        match CREATE_FILE_UPLOADS
            .call(&client, Args::new(path, (), (), payload))
            .await
        {
            Ok(responses) => {
                take_into_error::<CreateFileUploadsResponse, _, _>(responses)
            }
            Err(error) => Err(map_ruse_error::<CreateFileUploadsError, _>(error).into_error()),
        }
    }

    pub async fn create_file_upload_parts(
        &self,
        tenant: &TenantId,
        upload_id: &str,
        parts: Vec<u32>,
    ) -> Result<CreateFileUploadPartsResponse, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = UploadPath {
            tenant: tenant.clone(),
            upload_id: upload_id.to_owned(),
        };
        let payload = CreateFileUploadPartsRequest { parts };
        match CREATE_FILE_UPLOAD_PARTS
            .call(&client, Args::new(path, (), (), payload))
            .await
        {
            Ok(responses) => take_into_error::<CreateFileUploadPartsResponse, _, _>(responses),
            Err(error) => {
                Err(map_ruse_error::<CreateFileUploadPartsError, _>(error).into_error())
            }
        }
    }

    pub async fn complete_file_upload(
        &self,
        tenant: &TenantId,
        upload_id: &str,
        parts: Vec<UploadedPartInput>,
    ) -> Result<FileInfo, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = UploadPath {
            tenant: tenant.clone(),
            upload_id: upload_id.to_owned(),
        };
        let payload = CompleteFileUploadRequest { parts };
        match COMPLETE_FILE_UPLOAD
            .call(&client, Args::new(path, (), (), payload))
            .await
        {
            Ok(responses) => {
                take_into_error::<FileInfo, _, _>(responses)
            }
            Err(error) => Err(map_ruse_error::<CompleteFileUploadError, _>(error).into_error()),
        }
    }

    pub async fn abort_file_upload(&self, tenant: &TenantId, upload_id: &str) -> Result<(), Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = UploadPath {
            tenant: tenant.clone(),
            upload_id: upload_id.to_owned(),
        };
        match ABORT_FILE_UPLOAD
            .call(&client, Args::new(path, (), (), ruse::NoPayload))
            .await
        {
            Ok(_) => Ok(()),
            Err(error) => Err(map_ruse_error::<AbortFileUploadError, _>(error).into_error()),
        }
    }

    pub async fn create_file_downloads(
        &self,
        tenant: &TenantId,
        hashes: Vec<Sha256>,
    ) -> Result<CreateFileDownloadsResponse, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = TenantPath {
            tenant: tenant.clone(),
        };
        let payload = CreateFileDownloadsRequest { sha256: hashes };
        match CREATE_FILE_DOWNLOADS
            .call(&client, Args::new(path, (), (), payload))
            .await
        {
            Ok(responses) => take_into_error::<CreateFileDownloadsResponse, _, _>(responses),
            Err(error) => Err(map_ruse_error::<CreateFileDownloadsError, _>(error).into_error()),
        }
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
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = TenantPath {
            tenant: tenant.clone(),
        };
        let query = ListDevicesQuery {
            platform,
            mode,
            state,
            search,
            limit,
            cursor,
        };
        match LIST_DEVICES
            .call(&client, Args::new(path, query, (), ruse::NoPayload))
            .await
        {
            Ok(responses) => take_into_error::<DeviceList, _, _>(responses),
            Err(error) => Err(map_ruse_error::<ListDevicesError, _>(error).into_error()),
        }
    }

    pub async fn get_device(&self, tenant: &TenantId, device: &str) -> Result<DeviceDetail, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = DevicePath {
            tenant: tenant.clone(),
            device: device.to_owned(),
        };
        match GET_DEVICE
            .call(&client, Args::new(path, (), (), ruse::NoPayload))
            .await
        {
            Ok(responses) => take_into_error::<DeviceDetail, _, _>(responses),
            Err(error) => Err(map_ruse_error::<GetDeviceError, _>(error).into_error()),
        }
    }

    pub async fn create_device_action(
        &self,
        tenant: &TenantId,
        device: &str,
        action_type: DeviceActionType,
    ) -> Result<DeviceAction, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = DevicePath {
            tenant: tenant.clone(),
            device: device.to_owned(),
        };
        match CREATE_DEVICE_ACTION
            .call(&client, Args::new(path, (), (), action_type))
            .await
        {
            Ok(responses) => {
                take_into_error::<DeviceAction, _, _>(responses)
            }
            Err(error) => Err(map_ruse_error::<CreateDeviceActionError, _>(error).into_error()),
        }
    }

    pub async fn get_device_action(
        &self,
        tenant: &TenantId,
        device: &str,
        action: &str,
    ) -> Result<DeviceAction, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = DeviceActionPath {
            tenant: tenant.clone(),
            device: device.to_owned(),
            action: action.to_owned(),
        };
        match GET_DEVICE_ACTION
            .call(&client, Args::new(path, (), (), ruse::NoPayload))
            .await
        {
            Ok(responses) => {
                take_into_error::<DeviceAction, _, _>(responses)
            }
            Err(error) => Err(map_ruse_error::<GetDeviceActionError, _>(error).into_error()),
        }
    }

    pub async fn cancel_device_action(
        &self,
        tenant: &TenantId,
        device: &str,
        action: &str,
    ) -> Result<DeviceAction, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = DeviceActionPath {
            tenant: tenant.clone(),
            device: device.to_owned(),
            action: action.to_owned(),
        };
        match CANCEL_DEVICE_ACTION
            .call(&client, Args::new(path, (), (), ruse::NoPayload))
            .await
        {
            Ok(responses) => {
                take_into_error::<DeviceAction, _, _>(responses)
            }
            Err(error) => Err(map_ruse_error::<CancelDeviceActionError, _>(error).into_error()),
        }
    }

    pub async fn delete_device(&self, tenant: &TenantId, device: &str) -> Result<(), Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = DevicePath {
            tenant: tenant.clone(),
            device: device.to_owned(),
        };
        match DELETE_DEVICE
            .call(&client, Args::new(path, (), (), ruse::NoPayload))
            .await
        {
            Ok(_) => Ok(()),
            Err(error) => Err(map_ruse_error::<DeleteDeviceError, _>(error).into_error()),
        }
    }

    pub async fn start_apple_apns_request(
        &self,
        tenant: &TenantId,
        apple_id: &str,
    ) -> Result<StartAppleApnsResponse, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = TenantPath {
            tenant: tenant.clone(),
        };
        let payload = StartAppleApnsRequest {
            apple_id: apple_id.to_owned(),
        };
        match START_APPLE_APNS_REQUEST
            .call(&client, Args::new(path, (), (), payload))
            .await
        {
            Ok(responses) => {
                take_into_error::<StartAppleApnsResponse, _, _>(responses)
            }
            Err(error) => Err(map_ruse_error::<StartAppleApnsRequestError, _>(error).into_error()),
        }
    }

    pub async fn import_apple_apns(
        &self,
        tenant: &TenantId,
        request: &ImportAppleApnsRequest,
    ) -> Result<AppleApnsCertificateSummary, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = TenantPath {
            tenant: tenant.clone(),
        };
        match IMPORT_APPLE_APNS
            .call(&client, Args::new(path, (), (), request.clone()))
            .await
        {
            Ok(responses) => {
                take_into_error::<AppleApnsCertificateSummary, _, _>(responses)
            }
            Err(error) => Err(map_ruse_error::<ImportAppleApnsError, _>(error).into_error()),
        }
    }

    pub async fn get_apple_apns(&self, tenant: &TenantId) -> Result<AppleApnsStatus, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = TenantPath {
            tenant: tenant.clone(),
        };
        match GET_APPLE_APNS
            .call(&client, Args::new(path, (), (), ruse::NoPayload))
            .await
        {
            Ok(responses) => take_into_error::<AppleApnsStatus, _, _>(responses),
            Err(error) => Err(map_ruse_error::<GetAppleApnsError, _>(error).into_error()),
        }
    }

    /// Starts linking the tenant to Mattrax Cloud Services.
    pub async fn start_tenant_services_link_typed(
        &self,
        tenant: &TenantId,
    ) -> Result<StartTenantLinkResponse, CallError<StartTenantServicesLinkError>> {
        let auth = self.current_auth().await.map_err(CallError::Other)?;
        let client = self.platform_client(self.api_base(), auth);
        let path = TenantPath {
            tenant: tenant.clone(),
        };
        match START_TENANT_SERVICES_LINK
            .call(&client, Args::new(path, (), (), StartTenantLinkRequest::default()))
            .await
        {
            Ok(responses) => take::<StartTenantLinkResponse, StartTenantServicesLinkError, _, _>(responses),
            Err(error) => Err(map_ruse_error::<StartTenantServicesLinkError, _>(error)),
        }
    }

    /// Starts linking the tenant to Mattrax Cloud Services.
    pub async fn start_tenant_services_link(
        &self,
        tenant: &TenantId,
    ) -> Result<StartTenantLinkResponse, Error> {
        self.start_tenant_services_link_typed(tenant)
            .await
            .map_err(CallError::into_error)
    }

    pub async fn unlink_tenant_services(&self, tenant: &TenantId) -> Result<Tenant, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = TenantPath {
            tenant: tenant.clone(),
        };
        match UNLINK_TENANT_SERVICES
            .call(&client, Args::new(path, (), (), ruse::NoPayload))
            .await
        {
            Ok(responses) => {
                take_into_error::<Tenant, _, _>(responses)
            }
            Err(error) => Err(map_ruse_error::<UnlinkTenantServicesError, _>(error).into_error()),
        }
    }

    pub async fn rotate_enrollment_url(&self, tenant: &TenantId) -> Result<EnrollmentUrl, Error> {
        let auth = self.current_auth().await?;
        let client = self.platform_client(self.api_base(), auth);
        let path = TenantPath {
            tenant: tenant.clone(),
        };
        match ROTATE_ENROLLMENT_TOKEN
            .call(&client, Args::new(path, (), (), ruse::NoPayload))
            .await
        {
            Ok(responses) => {
                take_into_error::<EnrollmentUrl, _, _>(responses)
            }
            Err(error) => Err(map_ruse_error::<RotateEnrollmentTokenError, _>(error).into_error()),
        }
    }
}


type PlatformClient = ruse::client::Client<
    RuseTransport,
    ruse::middleware::list::Cons<
        TenantPermissionIncludingDeleted<TenantsWrite>,
        ruse::middleware::list::Cons<
            TenantPermissionIncludingDeleted<SecretsWrite>,
            ruse::middleware::list::Cons<
                TenantPermissionIncludingDeleted<SecretsRead>,
                ruse::middleware::list::Cons<
                    TenantPermissionIncludingDeleted<
                        DevicesSelfEnroll,
                    >,
                    ruse::middleware::list::Cons<
                        TenantPermissionIncludingDeleted<
                            DevicesRead,
                        >,
                        ruse::middleware::list::Cons<
                            TenantPermissionIncludingDeleted<
                                DevicesManage,
                            >,
                            ruse::middleware::list::Cons<
                                TenantPermissionIncludingDeleted<
                                    DeploymentsWrite,
                                >,
                                ruse::middleware::list::Cons<
                                    TenantPermissionIncludingDeleted<
                                        DeploymentsRead,
                                    >,
                                    ruse::middleware::list::Cons<
                                        TenantPermissionIncludingDeleted<
                                            DeploymentsApprove,
                                        >,
                                        ruse::middleware::list::Cons<
                                            TenantPermissionIncludingDeleted<
                                                ApnsWrite,
                                            >,
                                            ruse::middleware::list::Cons<
                                                TenantPermissionIncludingDeleted<
                                                    ApnsRead,
                                                >,
                                                ruse::middleware::list::Cons<
                                                    TenantPermission<
                                                        TenantsWrite,
                                                    >,
                                                    ruse::middleware::list::Cons<
                                                        TenantPermission<
                                                            SecretsWrite,
                                                        >,
                                                        ruse::middleware::list::Cons<
                                                            TenantPermission<
                                                                SecretsRead,
                                                            >,
                                                            ruse::middleware::list::Cons<
                                                                TenantPermission<
                                                                    DevicesSelfEnroll,
                                                                >,
                                                                ruse::middleware::list::Cons<
                                                                    TenantPermission<
                                                                        DevicesRead,
                                                                    >,
                                                                    ruse::middleware::list::Cons<
                                                                        TenantPermission<
                                                                            DevicesManage,
                                                                        >,
                                                                        ruse::middleware::list::Cons<
                                                                            TenantPermission<
                                                                                DeploymentsWrite,
                                                                            >,
                                                                            ruse::middleware::list::Cons<
                                                                                TenantPermission<
                                                                                    DeploymentsRead,
                                                                                >,
                                                                                ruse::middleware::list::Cons<
                                                                                    TenantPermission<
                                                                                        DeploymentsApprove,
                                                                                    >,
                                                                                    ruse::middleware::list::Cons<
                                                                                        TenantPermission<
                                                                                            ApnsWrite,
                                                                                        >,
                                                                                        ruse::middleware::list::Cons<
                                                                                            TenantPermission<
                                                                                                ApnsRead,
                                                                                            >,
                                                                                            ruse::middleware::list::Cons<
                                                                                                TenantAdmin,
                                                                                                ruse::middleware::list::Cons<
                                                                                                    TenantCreator,
                                                                                                    ruse::middleware::list::Cons<
                                                                                                        access::Session,
                                                                                                        ruse::middleware::list::Nil,
                                                                                                    >,
                                                                                                >,
                                                                                            >,
                                                                                        >,
                                                                                    >,
                                                                                >,
                                                                            >,
                                                                        >,
                                                                    >,
                                                                >,
                                                            >,
                                                        >,
                                                    >,
                                                >,
                                            >,
                                        >,
                                    >,
                                >,
                            >,
                        >,
                    >,
                >,
            >,
        >,
    >,
>;

fn take<T: 'static, E, Out, I>(
    responses: ruse::Responses<Out>,
) -> Result<T, CallError<E>>
where
    E: DeserializeOwned,
    Out: ruse::ResponseSet + ruse::Contains<T, I>,
{
    responses.take::<T, _>().map_err(|_| {
        CallError::Other(Error::Other(
            "the server returned an unexpected response".to_owned(),
        ))
    })
}

fn take_into_error<T: 'static, Out, I>(
    responses: ruse::Responses<Out>,
) -> Result<T, Error>
where
    Out: ruse::ResponseSet + ruse::Contains<T, I>,
{
    responses.take::<T, _>().map_err(|_| {
        Error::Other("the server returned an unexpected response".to_owned())
    })
}

fn map_ruse_error<E: DeserializeOwned, L: ruse::ResponseSet>(
    error: ClientError<ruse::Errors<L>>,
) -> CallError<E> {
    match error {
        ClientError::Unexpected {
            status, body, ..
        } => {
            let problem = parse_problem_bytes(status, &body);
            match serde_json::from_slice::<E>(&body) {
                Ok(error) => CallError::Api(Box::new(ApiFailure {
                    status,
                    problem,
                    error,
                })),
                Err(_) => CallError::Other(Error::Api(Box::new(ApiError { status, problem }))),
            }
        }
        other => map_ruse_error_other(other),
    }
}

fn map_ruse_error_other<L: ruse::ResponseSet, E>(
    error: ClientError<ruse::Errors<L>>,
) -> CallError<E> {
    match error {
        ClientError::Unexpected { status, body, .. } => {
            let problem = parse_problem_bytes(status, &body);
            CallError::Other(Error::Api(Box::new(ApiError { status, problem })))
        }
        ClientError::Transport(error) => match error.downcast::<mttx_egress::Error>() {
            Ok(error) => CallError::Other(Error::Http(*error)),
            Err(error) => CallError::Other(Error::Other(format!("request failed: {error}"))),
        },
        ClientError::Encode(message)
        | ClientError::Decode(message)
        | ClientError::Route(message) => CallError::Other(Error::Other(message)),
        ClientError::DecodeFailed(error) => {
            CallError::Other(Error::Other(format!("request decode failed: {error}")))
        }
        ClientError::TooLarge { limit } => CallError::Other(Error::Other(format!(
            "the response is larger than the {limit} byte limit"
        ))),
        ClientError::Declared(_) => {
            CallError::Other(Error::Other("the server returned an unexpected error".to_owned()))
        }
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

fn parse_json<T: DeserializeOwned>(response: &Response) -> Result<T, Error> {
    serde_json::from_slice(&response.body).map_err(Error::Json)
}

/// Normalises a server address: trims blanks and trailing slashes, and drops a
/// trailing `/api/v1`, so `https://mdm.acme.com/api/v1/` and
/// `https://mdm.acme.com` name the same server.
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
