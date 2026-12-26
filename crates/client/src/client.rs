//! The Mattrax API client for one server.
//!
//! Calls are made through the endpoint constants in `mttx_api`: the constant
//! supplies the method, path, request encoding and response decoding, and the
//! error is decoded into that endpoint's typed error enum. Every request
//! presents one credential, chosen in this order: the OIDC token in
//! `MTTX_OIDC_TOKEN`, then a token GitHub Actions issues for this job, then
//! the stored session the client was made with (see `select`). A stored
//! session is sent as `Authorization: DPoP` with a proof made by its key.

use std::sync::OnceLock;

use http::header::{ACCEPT, AUTHORIZATION};
use http::{HeaderValue, Method, StatusCode};
use mttx_api::*;
use mttx_config::ResolvedConfig;
use mttx_domain::{
    Deployment, DeploymentDetail, DeploymentVersion, FileInfo, SecretDetail, SecretName,
    SecretVersionInfo, Sha256, Tenant, TenantId,
};
use mttx_egress::{Policy, Request, Response};
use ruse::client::{Args, Client as RuseClient, ClientError};
use ruse::one_of::{Three, Two};
use ruse::security::Redacted;
use serde::de::DeserializeOwned;
use url::Url;

use crate::context::{Context, GithubOidc};
use crate::credentials::StoredCredential;
use crate::deployment::ApproveDeploymentError;
use crate::dpop::DpopKey;
use crate::error::{ApiError, ApiFailure, CallError, Error};
use crate::machines::CreationCredential;
use crate::transport::{Auth, RuseTransport};

pub use mttx_api::DeviceAuthorization as DeviceAuthorizationResponse;
pub use mttx_api::SessionInfo as Session;

/// Default server URL used when no server is configured (Mattrax Cloud).
pub const CLOUD_URL: &str = "https://manage.mattrax.app";

/// A Mattrax API client bound to one server.
pub struct Client {
    /// Normalised server base URL, without a trailing slash.
    server: String,
    /// The stored session this client presents, if any.
    stored: Option<StoredCredential>,
    /// The stored session's key, once opened. A hardware key is opened once
    /// per client rather than once per request.
    key: OnceLock<DpopKey>,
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
            TenantPermission, TenantPermissionIncludingDeleted, TenantsWrite,
        };
        let empty = || Redacted::new(String::new());
        let session_credentials = || Two::A(empty());
        let tenant_credentials = || Three::A(empty());
        RuseClient::new($transport)
            .base_url($base)
            .authenticate::<Session>(session_credentials())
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

/// Calls `endpoint` on `base` presenting `auth`, decoding a failure into the
/// endpoint's typed error.
macro_rules! call {
    ($self:ident, $base:expr, $auth:expr, $endpoint:expr, $error:ty, $path:expr, $query:expr, $payload:expr) => {{
        let transport = RuseTransport {
            context: $self.context.clone(),
            auth: $auth,
        };
        let client = platform_ruse_client!(transport, $base);
        $endpoint
            .call(&client, Args::new($path, $query, (), $payload))
            .await
            .map_err(map_ruse_error::<$error, _>)
    }};
}

/// Calls an `/api/v1` endpoint presenting the current credential.
macro_rules! api {
    ($self:ident, $endpoint:expr, $error:ty, $path:expr, $query:expr, $payload:expr) => {
        async {
            let auth = $self.current_auth().await.map_err(CallError::Other)?;
            call!(
                $self,
                $self.api_base(),
                auth,
                $endpoint,
                $error,
                $path,
                $query,
                $payload
            )
        }
        .await
    };
    ($self:ident, $endpoint:expr, $error:ty, $path:expr) => {
        api!($self, $endpoint, $error, $path, (), ruse::NoPayload)
    };
}

impl Client {
    /// A client for `server` that presents no stored session: only a token
    /// from the environment or CI, when there is one.
    pub fn new(server: impl Into<String>, context: Context) -> Self {
        Self::with_credential(server, context, None)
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
            key: OnceLock::new(),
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

    /// The stored session this client presents.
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
        let key = match self.key.get() {
            Some(key) => key.clone(),
            None => {
                let key = stored.key.load().map_err(Error::Credentials)?;
                self.key.get_or_init(|| key).clone()
            }
        };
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

    /// Ends the stored session on the server. Always uses the stored key, even
    /// when another credential is in use for other requests.
    pub async fn sign_out_stored(&self) -> Result<(), Error> {
        let auth = self.stored_auth()?;
        call!(
            self,
            self.api_base(),
            auth,
            DELETE_SESSION,
            DeleteSessionError,
            (),
            (),
            ruse::NoPayload
        )
        .map(drop)
        .map_err(CallError::into_error)
    }

    /// GET /health (no authentication).
    ///
    /// Returns the report for both `200` and `503`. A `503` report means a
    /// dependency is down, and its fields say which.
    pub async fn health(&self) -> Result<Health, CallError<CommonError>> {
        let unexpected = || {
            CallError::Other(Error::Other(
                "the server returned an unexpected health report".to_owned(),
            ))
        };
        let transport = RuseTransport {
            context: self.context.clone(),
            auth: Auth::None,
        };
        let client = platform_ruse_client!(transport, self.api_base());
        match GET_HEALTH
            .call(&client, Args::new((), (), (), ruse::NoPayload))
            .await
        {
            Ok(responses) => responses.take::<Health, _>().map_err(|_| unexpected()),
            Err(ClientError::Declared(errors)) => errors
                .take::<HealthUnavailable, _>()
                .map(|HealthUnavailable(health)| health)
                .map_err(|_| unexpected()),
            Err(error) => Err(map_ruse_error_other(error)),
        }
    }

    /// Starts a device sign-in. With a tenant, the approval offers that tenant's
    /// sign-in options. Without one, it offers Mattrax SSO when Cloud Services
    /// is on.
    pub async fn device_authorization(
        &self,
        tenant: Option<&TenantId>,
    ) -> Result<DeviceAuthorizationResponse, CallError<PostOAuthDeviceAuthorizationError>> {
        let payload = DeviceAuthorizationRequest {
            tenant: tenant.cloned(),
        };
        call!(
            self,
            self.server.clone(),
            Auth::None,
            POST_OAUTH_DEVICE_AUTHORIZATION,
            PostOAuthDeviceAuthorizationError,
            (),
            (),
            payload
        )
        .and_then(take)
    }

    /// Polls the device sign-in with the key the session will be bound to.
    pub async fn device_token_typed(
        &self,
        key: &DpopKey,
        device_code: &str,
    ) -> Result<DeviceGrant, CallError<PostOAuthTokenError>> {
        self.oauth_token(
            key,
            &[
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("device_code", device_code),
            ],
        )
        .await
    }

    async fn oauth_token(
        &self,
        key: &DpopKey,
        form: &[(&str, &str)],
    ) -> Result<DeviceGrant, CallError<PostOAuthTokenError>> {
        let transport = RuseTransport {
            context: self.context.clone(),
            auth: Auth::ProofOnly { key: key.clone() },
        };
        let client = platform_ruse_client!(transport, self.server.clone());
        let body = ruse::Body::from(
            url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(form.iter().copied())
                .finish(),
        );
        let response = POST_OAUTH_TOKEN
            .call_raw(&client, Args::new((), (), (), body))
            .await
            .map_err(map_ruse_error::<PostOAuthTokenError, _>)?;
        let status = response.status();
        let bytes = response.into_body().collect().await.map_err(|error| {
            CallError::Other(Error::Other(format!("could not read response: {error}")))
        })?;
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

    async fn session_as(&self, auth: Auth) -> Result<Session, CallError<GetSessionError>> {
        call!(
            self,
            self.api_base(),
            auth,
            GET_SESSION,
            GetSessionError,
            (),
            (),
            ruse::NoPayload
        )
        .and_then(take)
    }

    /// The signed-in session, as the stored credential presents it.
    pub async fn session_typed(&self) -> Result<Session, CallError<GetSessionError>> {
        let auth = self.current_auth().await.map_err(CallError::Other)?;
        self.session_as(auth).await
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
        self.session_as(Auth::Dpop {
            token: token.to_owned(),
            key: key.clone(),
        })
        .await
    }

    /// The session a token and key would present, before it is stored.
    pub async fn session_with_key(&self, token: &str, key: &DpopKey) -> Result<Session, Error> {
        self.session_with_key_typed(token, key)
            .await
            .map_err(CallError::into_error)
    }

    /// The ways to sign in to `tenant`, or without a tenant, each with the
    /// identity its sessions report.
    pub async fn auth_providers(
        &self,
        tenant: Option<&TenantId>,
    ) -> Result<Vec<SignInProvider>, Error> {
        let query = SignInProvidersQuery {
            tenant: tenant.cloned(),
        };
        call!(
            self,
            self.api_base(),
            Auth::None,
            GET_AUTH_PROVIDERS,
            GetAuthProvidersError,
            (),
            query,
            ruse::NoPayload
        )
        .and_then(take::<SignInProvidersResponse, GetAuthProvidersError, _, _>)
        .map(|response| response.providers)
        .map_err(CallError::into_error)
    }

    pub async fn list_tenants(&self, state: ListState) -> Result<TenantList, Error> {
        let query = ListTenantsQuery { state: Some(state) };
        api!(
            self,
            LIST_TENANTS,
            ListTenantsError,
            (),
            query,
            ruse::NoPayload
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    /// Creates a tenant under the client-chosen `tenant_id` with a creation
    /// grant. Retrying with the same ID and grant is recognised by the server.
    pub async fn create_tenant_typed(
        &self,
        tenant_id: &TenantId,
        name: &str,
        credential: &CreationCredential,
        config: Option<ResolvedConfig>,
    ) -> Result<Tenant, CallError<CreateTenantError>> {
        let (grant, setup_secret) = match credential {
            CreationCredential::Grant(grant) => (Some(grant.clone()), None),
            CreationCredential::Secret(secret) => (None, Some(secret.expose().to_owned())),
        };
        let payload = CreateTenantRequest {
            tenant_id: tenant_id.clone(),
            name: name.to_owned(),
            grant,
            setup_secret,
            config,
        };
        call!(
            self,
            self.api_base(),
            Auth::None,
            CREATE_TENANT,
            CreateTenantError,
            (),
            (),
            payload
        )
        .and_then(take)
    }

    pub async fn get_tenant_typed(
        &self,
        id: &TenantId,
    ) -> Result<TenantView, CallError<GetTenantError>> {
        api!(self, GET_TENANT, GetTenantError, tenant_path(id)).and_then(take)
    }

    pub async fn get_tenant(&self, id: &TenantId) -> Result<TenantView, Error> {
        self.get_tenant_typed(id)
            .await
            .map_err(CallError::into_error)
    }

    /// The tenant's management URL and the DNS its active configuration's domain needs.
    pub async fn get_domains(&self, tenant: &TenantId) -> Result<DomainsView, Error> {
        api!(self, GET_DOMAINS, GetDomainsError, tenant_path(tenant))
            .and_then(take)
            .map_err(CallError::into_error)
    }

    /// The DNS records `domain` needs for `tenant`, with their live status. `management_host`
    /// checks a custom management host instead of the active configuration's.
    pub async fn get_domain_status(
        &self,
        tenant: &TenantId,
        domain: &str,
        management_host: Option<String>,
    ) -> Result<DomainStatus, Error> {
        let path = DomainPath {
            tenant: tenant.clone(),
            domain: domain.to_owned(),
        };
        let query = DomainStatusQuery { management_host };
        api!(
            self,
            GET_DOMAIN_STATUS,
            GetDomainStatusError,
            path,
            query,
            ruse::NoPayload
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    pub async fn delete_tenant(&self, id: &TenantId) -> Result<Tenant, Error> {
        api!(self, DELETE_TENANT, DeleteTenantError, tenant_path(id))
            .and_then(take)
            .map_err(CallError::into_error)
    }

    pub async fn restore_tenant(&self, id: &TenantId) -> Result<Tenant, Error> {
        api!(self, RESTORE_TENANT, RestoreTenantError, tenant_path(id))
            .and_then(take)
            .map_err(CallError::into_error)
    }

    pub async fn list_secrets(
        &self,
        tenant: &TenantId,
        state: ListState,
    ) -> Result<SecretList, Error> {
        let query = ListSecretsQuery { state: Some(state) };
        api!(
            self,
            LIST_SECRETS,
            ListSecretsError,
            tenant_path(tenant),
            query,
            ruse::NoPayload
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    pub async fn get_secret(
        &self,
        tenant: &TenantId,
        name: &SecretName,
    ) -> Result<SecretDetail, Error> {
        let path = SecretPath {
            tenant: tenant.clone(),
            name: name.clone(),
        };
        api!(self, GET_SECRET, GetSecretError, path)
            .and_then(take)
            .map_err(CallError::into_error)
    }

    pub async fn create_secret_version(
        &self,
        tenant: &TenantId,
        name: &SecretName,
        value: &str,
    ) -> Result<SecretVersionInfo, Error> {
        let path = SecretPath {
            tenant: tenant.clone(),
            name: name.clone(),
        };
        let payload = CreateSecretVersionRequest {
            value: value.to_owned(),
        };
        api!(
            self,
            CREATE_SECRET_VERSION,
            CreateSecretVersionError,
            path,
            (),
            payload
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    pub async fn delete_secret(&self, tenant: &TenantId, name: &SecretName) -> Result<(), Error> {
        let path = SecretPath {
            tenant: tenant.clone(),
            name: name.clone(),
        };
        api!(self, DELETE_SECRET, DeleteSecretError, path)
            .map(drop)
            .map_err(CallError::into_error)
    }

    pub async fn create_deployment(
        &self,
        tenant: &TenantId,
        config: ResolvedConfig,
        message: Option<String>,
    ) -> Result<Deployment, Error> {
        let payload = CreateDeploymentRequest { config, message };
        api!(
            self,
            CREATE_DEPLOYMENT,
            CreateDeploymentError,
            tenant_path(tenant),
            (),
            payload
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    pub async fn list_deployments(
        &self,
        tenant: &TenantId,
        limit: Option<u32>,
        cursor: Option<DeploymentVersion>,
    ) -> Result<DeploymentList, Error> {
        let query = ListDeploymentsQuery { limit, cursor };
        api!(
            self,
            LIST_DEPLOYMENTS,
            ListDeploymentsError,
            tenant_path(tenant),
            query,
            ruse::NoPayload
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    pub async fn get_deployment(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<DeploymentDetail, Error> {
        api!(
            self,
            GET_DEPLOYMENT,
            GetDeploymentError,
            deployment_path(tenant, version)
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    pub async fn get_deployment_config(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<ResolvedConfig, Error> {
        let auth = self.current_auth().await?;
        let transport = RuseTransport {
            context: self.context.clone(),
            auth,
        };
        let client = platform_ruse_client!(transport, self.api_base());
        GET_DEPLOYMENT_CONFIG
            .call(
                &client,
                Args::new(deployment_path(tenant, version), (), (), ruse::NoPayload)
                    .accept::<ruse::codec::Json>(),
            )
            .await
            .map_err(map_ruse_error::<GetDeploymentConfigError, _>)
            .map_err(CallError::into_error)?
            .take_representation::<ruse::codec::Json, _>()
            .map_err(|_| Error::Other("the server returned an unexpected response".to_owned()))
    }

    /// The deployment's configuration as the YAML a tenant repository holds.
    /// The client adds `tenant.id` and `tenant.server`.
    pub async fn get_deployment_config_yaml_typed(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<String, CallError<GetDeploymentConfigError>> {
        let auth = self.current_auth().await.map_err(CallError::Other)?;
        let transport = RuseTransport {
            context: self.context.clone(),
            auth,
        };
        let client = platform_ruse_client!(transport, self.api_base());
        let value = GET_DEPLOYMENT_CONFIG
            .call(
                &client,
                Args::new(deployment_path(tenant, version), (), (), ruse::NoPayload)
                    .accept::<ruse::codec::Yaml>(),
            )
            .await
            .map_err(map_ruse_error::<GetDeploymentConfigError, _>)?
            .take_representation::<ruse::codec::Yaml, _>()
            .map_err(|_| {
                CallError::Other(Error::Other(
                    "the server returned an unexpected response".to_owned(),
                ))
            })?;
        let bytes = <ruse::codec::Yaml as ruse::codec::Encoder<serde_json::Value>>::encode(value)
            .map_err(|error| {
            CallError::Other(Error::Other(format!(
                "could not write the configuration as YAML: {error}"
            )))
        })?;
        String::from_utf8(bytes.to_vec()).map_err(|_| {
            CallError::Other(Error::Other(
                "the configuration YAML is not UTF-8".to_owned(),
            ))
        })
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
        let payload = ApproveDeploymentRequest {
            force: force.then_some(true),
        };
        api!(
            self,
            APPROVE_DEPLOYMENT,
            mttx_api::ApproveDeploymentError,
            deployment_path(tenant, version),
            (),
            payload
        )
        .and_then(take)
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
        let payload = CreateFileUploadsRequest { files };
        api!(
            self,
            CREATE_FILE_UPLOADS,
            CreateFileUploadsError,
            tenant_path(tenant),
            (),
            payload
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    pub async fn create_file_upload_parts(
        &self,
        tenant: &TenantId,
        upload_id: &str,
        parts: Vec<u32>,
    ) -> Result<CreateFileUploadPartsResponse, Error> {
        let payload = CreateFileUploadPartsRequest { parts };
        api!(
            self,
            CREATE_FILE_UPLOAD_PARTS,
            CreateFileUploadPartsError,
            upload_path(tenant, upload_id),
            (),
            payload
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    pub async fn complete_file_upload(
        &self,
        tenant: &TenantId,
        upload_id: &str,
        parts: Vec<UploadedPartInput>,
    ) -> Result<FileInfo, Error> {
        let payload = CompleteFileUploadRequest { parts };
        api!(
            self,
            COMPLETE_FILE_UPLOAD,
            CompleteFileUploadError,
            upload_path(tenant, upload_id),
            (),
            payload
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    pub async fn abort_file_upload(&self, tenant: &TenantId, upload_id: &str) -> Result<(), Error> {
        api!(
            self,
            ABORT_FILE_UPLOAD,
            AbortFileUploadError,
            upload_path(tenant, upload_id)
        )
        .map(drop)
        .map_err(CallError::into_error)
    }

    pub async fn create_file_downloads(
        &self,
        tenant: &TenantId,
        hashes: Vec<Sha256>,
    ) -> Result<CreateFileDownloadsResponse, Error> {
        let payload = CreateFileDownloadsRequest { sha256: hashes };
        api!(
            self,
            CREATE_FILE_DOWNLOADS,
            CreateFileDownloadsError,
            tenant_path(tenant),
            (),
            payload
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn list_devices(
        &self,
        tenant: &TenantId,
        platform: Option<DevicePlatform>,
        mode: Option<DeviceMode>,
        state: Option<DeviceState>,
        search: Option<String>,
        limit: Option<u32>,
        cursor: Option<String>,
    ) -> Result<DeviceList, Error> {
        let query = ListDevicesQuery {
            platform,
            mode,
            state,
            search,
            limit,
            cursor,
        };
        api!(
            self,
            LIST_DEVICES,
            ListDevicesError,
            tenant_path(tenant),
            query,
            ruse::NoPayload
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    pub async fn get_device(&self, tenant: &TenantId, device: &str) -> Result<DeviceDetail, Error> {
        api!(
            self,
            GET_DEVICE,
            GetDeviceError,
            device_path(tenant, device)
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    pub async fn create_device_action(
        &self,
        tenant: &TenantId,
        device: &str,
        action_type: DeviceActionType,
    ) -> Result<DeviceAction, Error> {
        api!(
            self,
            CREATE_DEVICE_ACTION,
            CreateDeviceActionError,
            device_path(tenant, device),
            (),
            action_type
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    pub async fn get_device_action(
        &self,
        tenant: &TenantId,
        device: &str,
        action: &str,
    ) -> Result<DeviceAction, Error> {
        api!(
            self,
            GET_DEVICE_ACTION,
            GetDeviceActionError,
            device_action_path(tenant, device, action)
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    pub async fn list_device_actions(
        &self,
        tenant: &TenantId,
        device: &str,
        state: Option<DeviceActionState>,
        limit: Option<u32>,
        cursor: Option<String>,
    ) -> Result<DeviceActionList, Error> {
        let query = ListDeviceActionsQuery {
            state,
            limit,
            cursor,
        };
        api!(
            self,
            LIST_DEVICE_ACTIONS,
            ListDeviceActionsError,
            device_path(tenant, device),
            query,
            ruse::NoPayload
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    pub async fn cancel_device_action(
        &self,
        tenant: &TenantId,
        device: &str,
        action: &str,
    ) -> Result<DeviceAction, Error> {
        api!(
            self,
            CANCEL_DEVICE_ACTION,
            CancelDeviceActionError,
            device_action_path(tenant, device, action)
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    pub async fn delete_device(&self, tenant: &TenantId, device: &str) -> Result<(), Error> {
        api!(
            self,
            DELETE_DEVICE,
            DeleteDeviceError,
            device_path(tenant, device)
        )
        .map(drop)
        .map_err(CallError::into_error)
    }

    pub async fn start_apple_apns_request(
        &self,
        tenant: &TenantId,
        apple_id: &str,
    ) -> Result<StartAppleApnsResponse, Error> {
        let payload = StartAppleApnsRequest {
            apple_id: apple_id.to_owned(),
        };
        api!(
            self,
            START_APPLE_APNS_REQUEST,
            StartAppleApnsRequestError,
            tenant_path(tenant),
            (),
            payload
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    pub async fn import_apple_apns(
        &self,
        tenant: &TenantId,
        request: &ImportAppleApnsRequest,
    ) -> Result<AppleApnsCertificateSummary, Error> {
        api!(
            self,
            IMPORT_APPLE_APNS_CERTIFICATE,
            ImportAppleApnsCertificateError,
            tenant_path(tenant),
            (),
            request.clone()
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    pub async fn get_apple_apns(&self, tenant: &TenantId) -> Result<AppleApnsStatus, Error> {
        api!(self, GET_APPLE_APNS, GetAppleApnsError, tenant_path(tenant))
            .and_then(take)
            .map_err(CallError::into_error)
    }

    pub async fn get_enrollment(&self, tenant: &TenantId) -> Result<Enrollment, Error> {
        api!(
            self,
            GET_ENROLLMENT_SETTINGS,
            GetEnrollmentSettingsError,
            tenant_path(tenant)
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }

    pub async fn rotate_enrollment(&self, tenant: &TenantId) -> Result<Enrollment, Error> {
        api!(
            self,
            ROTATE_ENROLLMENT_TOKEN,
            RotateEnrollmentTokenError,
            tenant_path(tenant)
        )
        .and_then(take)
        .map_err(CallError::into_error)
    }
}

fn tenant_path(tenant: &TenantId) -> TenantPath {
    TenantPath {
        tenant: tenant.clone(),
    }
}

fn deployment_path(tenant: &TenantId, version: DeploymentVersion) -> DeploymentPath {
    DeploymentPath {
        tenant: tenant.clone(),
        version,
    }
}

fn upload_path(tenant: &TenantId, upload_id: &str) -> UploadPath {
    UploadPath {
        tenant: tenant.clone(),
        upload_id: upload_id.to_owned(),
    }
}

fn device_path(tenant: &TenantId, device: &str) -> DevicePath {
    DevicePath {
        tenant: tenant.clone(),
        device: device.to_owned(),
    }
}

fn device_action_path(tenant: &TenantId, device: &str, action: &str) -> DeviceActionPath {
    DeviceActionPath {
        tenant: tenant.clone(),
        device: device.to_owned(),
        action: action.to_owned(),
    }
}

fn take<T: 'static, E, Out, I>(responses: ruse::Responses<Out>) -> Result<T, CallError<E>>
where
    Out: ruse::ResponseSet + ruse::Contains<T, I>,
{
    responses.take::<T, _>().map_err(|_| {
        CallError::Other(Error::Other(
            "the server returned an unexpected response".to_owned(),
        ))
    })
}
fn map_ruse_error<E: DeserializeOwned, L: ruse::ResponseSet>(
    error: ClientError<ruse::Errors<L>>,
) -> CallError<E> {
    match error {
        ClientError::Unexpected { status, body, .. } => typed_failure(status, &body),
        other => map_ruse_error_other(other),
    }
}

/// A failed response's typed error, or the problem alone when the body isn't one of the endpoint's errors.
fn typed_failure<E: DeserializeOwned>(status: StatusCode, body: &[u8]) -> CallError<E> {
    let problem = parse_problem_bytes(status, body);
    match serde_json::from_slice::<E>(body) {
        Ok(error) => CallError::Api(Box::new(ApiFailure {
            status,
            problem,
            error,
        })),
        Err(_) => CallError::Other(Error::Api(Box::new(ApiError { status, problem }))),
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
        ClientError::Layer(error) => {
            CallError::Other(Error::Other(format!("request failed: {error}")))
        }
        ClientError::Encode(message)
        | ClientError::Decode(message)
        | ClientError::Route(message) => CallError::Other(Error::Other(message)),
        ClientError::DecodeFailed(error) => {
            CallError::Other(Error::Other(format!("request decode failed: {error}")))
        }
        ClientError::TooLarge { limit } => CallError::Other(Error::Other(format!(
            "the response is larger than the {limit} byte limit"
        ))),
        ClientError::Declared(_) => CallError::Other(Error::Other(
            "the server returned an unexpected error".to_owned(),
        )),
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

pub(crate) fn json_request(method: Method, url: &str) -> Result<Request, Error> {
    let mut request = Request::new(method, parse_url(url)?);
    request
        .headers
        .insert(ACCEPT, HeaderValue::from_static("application/json"));
    Ok(request)
}

pub(crate) fn parse_url(url: &str) -> Result<Url, Error> {
    Url::parse(url).map_err(|error| Error::Other(format!("invalid URL '{url}': {error}")))
}

pub(crate) fn header_value(value: &str) -> Result<HeaderValue, Error> {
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
