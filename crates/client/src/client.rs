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
use mttx_config_schema::ProviderIdentity;
use mttx_domain::audit::AuditEvent;
use mttx_domain::{
    AuditEventId, Deployment, DeploymentDetail, SecretDetail, SecretVersionInfo, Tenant, TenantId,
};
use mttx_egress::{Policy, Request, Response};
use ruse::client::{Args, ClientError};
use serde::de::DeserializeOwned;
use url::Url;

use crate::audit::AuditStream;
use crate::context::{Context, GithubOidc};
use crate::credentials::StoredCredential;
use crate::dpop::DpopKey;
use crate::error::{ApiFailure, CallError, Error};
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
    /// The stored session this client presents, with the identity of the provider it came through.
    stored: Option<(ProviderIdentity, StoredCredential)>,
    /// The stored session's key, once opened. A hardware key is opened once
    /// per client rather than once per request.
    key: OnceLock<DpopKey>,
    context: Context,
}

/// Calls `endpoint` on `base` presenting `auth`, decoding a failure into the
/// endpoint's typed error.
macro_rules! call {
    ($self:ident, $base:expr, $auth:expr, $endpoint:expr, $error:ty, $path:expr, $query:expr, $payload:expr) => {{
        let transport = RuseTransport {
            context: $self.context.clone(),
            auth: $auth,
        };
        let client = mttx_api::api_client!(transport, $base);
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
        stored: Option<(ProviderIdentity, StoredCredential)>,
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

    /// The stored session this client presents, and the identity of its provider.
    pub fn stored(&self) -> Option<(&ProviderIdentity, &StoredCredential)> {
        self.stored
            .as_ref()
            .map(|(identity, credential)| (identity, credential))
    }

    pub(crate) fn api_base(&self) -> String {
        format!("{}/api/v1", self.server)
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
    pub(crate) async fn current_auth(&self) -> Result<Auth, Error> {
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
        let Some((_, stored)) = &self.stored else {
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
        .map_err(Error::from)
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
        let client = mttx_api::api_client!(transport, self.api_base());
        match GET_HEALTH
            .call(&client, Args::new((), (), (), ruse::NoPayload))
            .await
        {
            Ok(responses) => responses.take::<Health, _>().map_err(|_| unexpected()),
            Err(ClientError::Declared(errors)) => errors
                .take::<HealthUnavailable, _>()
                .map(|HealthUnavailable(health)| health)
                .map_err(|_| unexpected()),
            Err(error) => Err(map_ruse_error(error)),
        }
    }

    /// Starts a device sign-in. With a tenant, the handoff offers that tenant's
    /// sign-in options. Without one, it offers Mattrax SSO when Cloud Services
    /// is on.
    pub async fn device_authorization(
        &self,
        request: DeviceAuthorizationRequest,
    ) -> Result<DeviceAuthorizationResponse, CallError<PostOAuthDeviceAuthorizationError>> {
        call!(
            self,
            self.server.clone(),
            Auth::None,
            POST_OAUTH_DEVICE_AUTHORIZATION,
            PostOAuthDeviceAuthorizationError,
            (),
            (),
            request
        )
        .and_then(take)
    }

    /// Polls the device sign-in with the key the session will be bound to.
    pub async fn device_token(
        &self,
        key: &DpopKey,
        device_code: &str,
    ) -> Result<TokenResponse, CallError<PostOAuthTokenError>> {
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
    ) -> Result<TokenResponse, CallError<PostOAuthTokenError>> {
        let transport = RuseTransport {
            context: self.context.clone(),
            auth: Auth::ProofOnly { key: key.clone() },
        };
        let client = mttx_api::api_client!(transport, self.server.clone());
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
            return serde_json::from_slice::<TokenResponse>(&bytes)
                .map_err(|error| CallError::Other(Error::Json(error)));
        }
        Err(typed_failure(status, &bytes))
    }

    /// The signed-in session, as the stored credential presents it.
    pub async fn session(&self) -> Result<Session, CallError<GetSessionError>> {
        let auth = self.current_auth().await.map_err(CallError::Other)?;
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

    /// The ways to sign in to a tenant, or without one, each with the identity
    /// its sessions report.
    pub async fn auth_providers(
        &self,
        query: SignInProvidersQuery,
    ) -> Result<Vec<SignInProvider>, Error> {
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
        .map_err(Error::from)
    }

    pub async fn list_tenants(&self, query: ListTenantsQuery) -> Result<TenantList, Error> {
        api!(
            self,
            LIST_TENANTS,
            ListTenantsError,
            (),
            query,
            ruse::NoPayload
        )
        .and_then(take)
        .map_err(Error::from)
    }

    /// Creates a tenant under the client-chosen `tenant_id` with a creation
    /// grant. Retrying with the same ID and grant is recognised by the server.
    pub async fn create_tenant(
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

    pub async fn get_tenant(&self, path: TenantPath) -> Result<TenantView, Error> {
        api!(self, GET_TENANT, GetTenantError, path)
            .and_then(take)
            .map_err(Error::from)
    }

    /// The tenant's management URL and the DNS its active configuration's domain needs.
    pub async fn get_domains(&self, path: TenantPath) -> Result<DomainsView, Error> {
        api!(self, GET_DOMAINS, GetDomainsError, path)
            .and_then(take)
            .map_err(Error::from)
    }

    /// The DNS records a domain needs for a tenant, with their live status.
    pub async fn get_domain_status(
        &self,
        path: DomainPath,
        query: DomainStatusQuery,
    ) -> Result<DomainStatus, Error> {
        api!(
            self,
            GET_DOMAIN_STATUS,
            GetDomainStatusError,
            path,
            query,
            ruse::NoPayload
        )
        .and_then(take)
        .map_err(Error::from)
    }

    pub async fn delete_tenant(&self, path: TenantPath) -> Result<Tenant, Error> {
        api!(self, DELETE_TENANT, DeleteTenantError, path)
            .and_then(take)
            .map_err(Error::from)
    }

    pub async fn restore_tenant(&self, path: TenantPath) -> Result<Tenant, Error> {
        api!(self, RESTORE_TENANT, RestoreTenantError, path)
            .and_then(take)
            .map_err(Error::from)
    }

    pub async fn list_secrets(
        &self,
        path: TenantPath,
        query: ListSecretsQuery,
    ) -> Result<SecretList, Error> {
        api!(
            self,
            LIST_SECRETS,
            ListSecretsError,
            path,
            query,
            ruse::NoPayload
        )
        .and_then(take)
        .map_err(Error::from)
    }

    pub async fn get_secret(&self, path: SecretPath) -> Result<SecretDetail, Error> {
        api!(self, GET_SECRET, GetSecretError, path)
            .and_then(take)
            .map_err(Error::from)
    }

    pub async fn create_secret_version(
        &self,
        path: SecretPath,
        payload: CreateSecretVersionRequest,
    ) -> Result<SecretVersionInfo, Error> {
        api!(
            self,
            CREATE_SECRET_VERSION,
            CreateSecretVersionError,
            path,
            (),
            payload
        )
        .and_then(take)
        .map_err(Error::from)
    }

    pub async fn delete_secret(&self, path: SecretPath) -> Result<(), Error> {
        api!(self, DELETE_SECRET, DeleteSecretError, path)
            .map(drop)
            .map_err(Error::from)
    }

    /// Creates a draft of `payload`, with the uploads its files need.
    pub async fn create_deployment(
        &self,
        path: TenantPath,
        payload: CreateDeploymentRequest,
    ) -> Result<DeploymentUploads, Error> {
        api!(
            self,
            CREATE_DEPLOYMENT,
            CreateDeploymentError,
            path,
            (),
            payload
        )
        .and_then(take)
        .map_err(Error::from)
    }

    /// Fresh upload targets for a draft's files that the server does not store.
    pub async fn refresh_deployment_uploads(
        &self,
        path: DeploymentPath,
    ) -> Result<DeploymentUploads, Error> {
        api!(
            self,
            REFRESH_DEPLOYMENT_UPLOADS,
            RefreshDeploymentUploadsError,
            path
        )
        .and_then(take)
        .map_err(Error::from)
    }

    /// Commits a draft. The typed error says whether files are still missing.
    pub async fn commit_deployment(
        &self,
        path: DeploymentPath,
    ) -> Result<Deployment, CallError<CommitDeploymentError>> {
        api!(self, COMMIT_DEPLOYMENT, CommitDeploymentError, path).and_then(take)
    }

    pub async fn list_deployments(
        &self,
        path: TenantPath,
        query: ListDeploymentsQuery,
    ) -> Result<DeploymentList, Error> {
        api!(
            self,
            LIST_DEPLOYMENTS,
            ListDeploymentsError,
            path,
            query,
            ruse::NoPayload
        )
        .and_then(take)
        .map_err(Error::from)
    }

    pub async fn get_deployment(&self, path: DeploymentPath) -> Result<DeploymentDetail, Error> {
        api!(self, GET_DEPLOYMENT, GetDeploymentError, path)
            .and_then(take)
            .map_err(Error::from)
    }

    pub async fn get_deployment_config(
        &self,
        path: DeploymentPath,
    ) -> Result<ResolvedConfig, Error> {
        let auth = self.current_auth().await?;
        let transport = RuseTransport {
            context: self.context.clone(),
            auth,
        };
        let client = mttx_api::api_client!(transport, self.api_base());
        GET_DEPLOYMENT_CONFIG
            .call(
                &client,
                Args::new(path, (), (), ruse::NoPayload).accept::<ruse::codec::Json>(),
            )
            .await
            .map_err(map_ruse_error::<GetDeploymentConfigError, _>)
            .map_err(Error::from)?
            .take_representation::<ruse::codec::Json, _>()
            .map_err(|_| Error::Other("the server returned an unexpected response".to_owned()))
    }

    /// The deployment's configuration as the YAML a tenant repository holds.
    /// The client adds `tenant.id` and `tenant.server`.
    pub async fn get_deployment_config_yaml(
        &self,
        path: DeploymentPath,
    ) -> Result<String, CallError<GetDeploymentConfigError>> {
        let auth = self.current_auth().await.map_err(CallError::Other)?;
        let transport = RuseTransport {
            context: self.context.clone(),
            auth,
        };
        let client = mttx_api::api_client!(transport, self.api_base());
        let value = GET_DEPLOYMENT_CONFIG
            .call(
                &client,
                Args::new(path, (), (), ruse::NoPayload).accept::<ruse::codec::Yaml>(),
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

    /// Approves a deployment, which activates it. The failures a caller can act
    /// on are typed.
    pub async fn approve_deployment(
        &self,
        path: DeploymentPath,
        payload: ApproveDeploymentRequest,
    ) -> Result<Deployment, CallError<ApproveDeploymentError>> {
        api!(
            self,
            APPROVE_DEPLOYMENT,
            ApproveDeploymentError,
            path,
            (),
            payload
        )
        .and_then(take)
    }

    pub async fn create_deployment_downloads(
        &self,
        path: DeploymentPath,
        payload: CreateDeploymentDownloadsRequest,
    ) -> Result<CreateDeploymentDownloadsResponse, Error> {
        api!(
            self,
            CREATE_DEPLOYMENT_DOWNLOADS,
            CreateDeploymentDownloadsError,
            path,
            (),
            payload
        )
        .and_then(take)
        .map_err(Error::from)
    }

    pub async fn list_devices(
        &self,
        path: TenantPath,
        query: ListDevicesQuery,
    ) -> Result<DeviceList, Error> {
        api!(
            self,
            LIST_DEVICES,
            ListDevicesError,
            path,
            query,
            ruse::NoPayload
        )
        .and_then(take)
        .map_err(Error::from)
    }

    pub async fn get_device(&self, path: DevicePath) -> Result<DeviceDetail, Error> {
        api!(self, GET_DEVICE, GetDeviceError, path)
            .and_then(take)
            .map_err(Error::from)
    }

    pub async fn create_device_action(
        &self,
        path: DevicePath,
        action_type: DeviceActionType,
    ) -> Result<DeviceAction, Error> {
        api!(
            self,
            CREATE_DEVICE_ACTION,
            CreateDeviceActionError,
            path,
            (),
            action_type
        )
        .and_then(take)
        .map_err(Error::from)
    }

    pub async fn get_device_action(&self, path: DeviceActionPath) -> Result<DeviceAction, Error> {
        api!(self, GET_DEVICE_ACTION, GetDeviceActionError, path)
            .and_then(take)
            .map_err(Error::from)
    }

    pub async fn list_device_actions(
        &self,
        path: DevicePath,
        query: ListDeviceActionsQuery,
    ) -> Result<DeviceActionList, Error> {
        api!(
            self,
            LIST_DEVICE_ACTIONS,
            ListDeviceActionsError,
            path,
            query,
            ruse::NoPayload
        )
        .and_then(take)
        .map_err(Error::from)
    }

    pub async fn cancel_device_action(
        &self,
        path: DeviceActionPath,
    ) -> Result<DeviceAction, Error> {
        api!(self, CANCEL_DEVICE_ACTION, CancelDeviceActionError, path)
            .and_then(take)
            .map_err(Error::from)
    }

    pub async fn delete_device(&self, path: DevicePath) -> Result<(), Error> {
        api!(self, DELETE_DEVICE, DeleteDeviceError, path)
            .map(drop)
            .map_err(Error::from)
    }

    pub async fn start_apple_apns_request(
        &self,
        path: TenantPath,
        payload: StartAppleApnsRequest,
    ) -> Result<StartAppleApnsResponse, Error> {
        api!(
            self,
            START_APPLE_APNS_REQUEST,
            StartAppleApnsRequestError,
            path,
            (),
            payload
        )
        .and_then(take)
        .map_err(Error::from)
    }

    pub async fn import_apple_apns(
        &self,
        path: TenantPath,
        request: &ImportAppleApnsRequest,
    ) -> Result<AppleApnsCertificateSummary, CallError<ImportAppleApnsCertificateError>> {
        api!(
            self,
            IMPORT_APPLE_APNS_CERTIFICATE,
            ImportAppleApnsCertificateError,
            path,
            (),
            request.clone()
        )
        .and_then(take)
    }

    pub async fn get_apple_apns(&self, path: TenantPath) -> Result<AppleApnsStatus, Error> {
        api!(self, GET_APPLE_APNS, GetAppleApnsError, path)
            .and_then(take)
            .map_err(Error::from)
    }

    /// One page of the tenant's audit events, newest first. `query` filters them in the
    /// audit query syntax; `cursor` is the previous page's `next_cursor`.
    pub async fn audit_list(
        &self,
        tenant: &TenantId,
        query: Option<String>,
        cursor: Option<String>,
        limit: Option<u32>,
    ) -> Result<AuditPage, CallError<ListAuditEventsError>> {
        api!(
            self,
            LIST_AUDIT_EVENTS,
            ListAuditEventsError,
            TenantPath {
                tenant: tenant.clone(),
            },
            ListAuditEventsQuery {
                q: query,
                cursor,
                limit
            },
            ruse::NoPayload
        )
        .and_then(take)
    }

    /// The tenant's audit events as the server commits them: from now on, or after
    /// `last_event_id` when given. `query` filters them as in [`Client::audit_list`].
    /// The stream connects when it is first read and reconnects on its own.
    pub fn audit_stream<'a>(
        &'a self,
        tenant: &TenantId,
        query: Option<String>,
        last_event_id: Option<AuditEventId>,
    ) -> AuditStream<'a> {
        AuditStream::new(
            self,
            tenant.clone(),
            query,
            last_event_id.map(|id| id.to_string()),
        )
    }

    /// One audit event of the tenant.
    pub async fn audit_get(
        &self,
        tenant: &TenantId,
        event: &AuditEventId,
    ) -> Result<AuditEvent, CallError<GetAuditEventError>> {
        api!(
            self,
            GET_AUDIT_EVENT,
            GetAuditEventError,
            AuditEventPath {
                tenant: tenant.clone(),
                event: event.clone(),
            }
        )
        .and_then(take)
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

fn map_ruse_error<E: EndpointError + DeserializeOwned, L: ruse::ResponseSet>(
    error: ClientError<ruse::Errors<L>>,
) -> CallError<E> {
    match error {
        ClientError::Unexpected { status, body, .. } => typed_failure(status, &body),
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

/// A failed response as the endpoint's typed error. A body that isn't one of
/// its errors becomes the endpoint's HTTP error, with the body as its detail.
/// A failed stream request or stream failure, as the stream's typed error. A
/// session that expired is an expired session; a problem the endpoint doesn't
/// declare is reported by its code and detail.
pub(crate) fn stream_failure(status: StatusCode, body: &[u8]) -> CallError<StreamAuditEventsError> {
    if let Ok(error) = serde_json::from_slice::<StreamAuditEventsError>(body) {
        return CallError::Api(Box::new(ApiFailure { status, error }));
    }
    match serde_json::from_slice::<Problem>(body) {
        Ok(problem) if problem.code == "session-expired" => {
            CallError::Other(Error::SessionExpired {
                detail: problem.detail,
            })
        }
        Ok(problem) => CallError::Other(Error::Other(format!(
            "{}: {}",
            problem.code, problem.detail
        ))),
        Err(_) => typed_failure(status, body),
    }
}

fn typed_failure<E: EndpointError + DeserializeOwned>(
    status: StatusCode,
    body: &[u8],
) -> CallError<E> {
    let error = serde_json::from_slice::<E>(body)
        .unwrap_or_else(|_| E::http_error(body_detail(status, body)));
    CallError::Api(Box::new(ApiFailure { status, error }))
}

fn body_detail(status: StatusCode, body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body).trim().to_owned();
    if text.is_empty() {
        status
            .canonical_reason()
            .unwrap_or("request failed")
            .to_owned()
    } else {
        text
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

#[cfg(test)]
mod tests {
    use super::*;
    use mttx_api::CommonError;

    #[tear_pbt::test]
    fn a_failed_body_decodes_to_one_typed_error_and_keeps_its_detail(status: u16, body: Vec<u8>) {
        let status = StatusCode::from_u16(100 + status % 500).expect("a status in range");
        let CallError::Api(failure) = typed_failure::<CommonError>(status, &body) else {
            panic!("a failed response always decodes to a typed error");
        };
        match serde_json::from_slice::<CommonError>(&body) {
            Ok(declared) => assert_eq!(failure.error, declared),
            Err(_) => {
                let detail = match String::from_utf8_lossy(&body).trim() {
                    "" => status
                        .canonical_reason()
                        .unwrap_or("request failed")
                        .to_owned(),
                    text => text.to_owned(),
                };
                assert_eq!(failure.error, CommonError::HttpError { detail });
            }
        }
    }
}
