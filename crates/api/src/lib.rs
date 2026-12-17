//! The Mattrax HTTP API: endpoint definitions, request/response bodies and errors.
//!
//! Every endpoint constant is shared by the server handlers, the OpenAPI
//! document and the typed CLI client.

use std::collections::BTreeMap;

use mttx_config::ResolvedConfig;
use mttx_domain::{
    Account, Actor, Deployment, DeploymentDetail, DeploymentVersion, DownloadTarget, Email,
    FileInfo, LoginId, NewApiToken, NewSession, PartUpload, SecretInfo, SecretName, Sha256, Tenant,
    TenantId, Timestamp, TokenId, TokenInfo, TokenPair, UploadTarget,
};
use ruse::{Body, Bytes, Endpoint, GroupDef, HttpStatus, Json, Path, Query, StatusCode, response};
use ruse_openapi::OpenAPI;
use serde::{Deserialize, Serialize};
use specta::Type;

pub use mttx_config::ResolvedConfig as ResolvedConfigType;

// ---------------------------------------------------------------------------
// Errors and issues
// ---------------------------------------------------------------------------

/// One validation issue in a 422 response.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Issue {
    /// Stable machine-readable issue code, e.g. `missing-secret`.
    pub code: String,
    /// JSON pointer into the request body or resolved configuration.
    pub pointer: String,
    /// Human-readable explanation.
    pub message: String,
}

/// An RFC 9457 problem response.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Problem {
    /// URI identifying the problem type.
    #[serde(rename = "type")]
    pub problem_type: String,
    /// Short human-readable summary.
    pub title: String,
    /// HTTP status code.
    pub status: u16,
    /// Detailed explanation.
    pub detail: String,
    /// Stable per-endpoint error code for clients to match on.
    pub code: String,
    /// Field-level issues, present on 422 responses.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub issues: Option<Vec<Issue>>,
    /// Remaining login attempts for a wrong sign-in code.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub attempts_left: Option<u8>,
}

impl Problem {
    /// Build a problem with the standard type URI from its status and code.
    pub fn new(status: StatusCode, code: impl Into<String>, detail: impl Into<String>) -> Self {
        let code = code.into();
        Self {
            problem_type: format!("about:blank#{}", &code),
            title: status.canonical_reason().unwrap_or("Error").to_owned(),
            status: status.as_u16(),
            detail: detail.into(),
            code,
            issues: None,
            attempts_left: None,
        }
    }

    /// Attach field issues.
    pub fn with_issues(mut self, issues: Vec<Issue>) -> Self {
        self.issues = Some(issues);
        self
    }

    /// Attach the remaining sign-in attempts.
    pub fn with_attempts_left(mut self, attempts_left: u8) -> Self {
        self.attempts_left = Some(attempts_left);
        self
    }
}

impl HttpStatus for Problem {
    const STATUS: StatusCode = StatusCode::BAD_REQUEST;
}

// ---------------------------------------------------------------------------
// Groups (OpenAPI tags)
// ---------------------------------------------------------------------------

/// The `System` tag: health and status endpoints.
#[derive(Debug)]
pub struct System;
impl GroupDef for System {
    const ID: &'static str = "System";
    const TOP_LEVEL: bool = true;
    type Api = ();
    type Middleware = ();
}

/// The `Auth` tag: email sign-in, sessions and personal tokens.
#[derive(Debug)]
pub struct Auth;
impl GroupDef for Auth {
    const ID: &'static str = "Auth";
    const TOP_LEVEL: bool = true;
    type Api = ();
    type Middleware = ();
}

/// The `Tenants` tag: tenant records and lifecycle.
#[derive(Debug)]
pub struct Tenants;
impl GroupDef for Tenants {
    const ID: &'static str = "Tenants";
    const TOP_LEVEL: bool = true;
    type Api = ();
    type Middleware = ();
}

/// The `Files` tag: file upload URLs, downloads and blob routes.
#[derive(Debug)]
pub struct Files;
impl GroupDef for Files {
    const ID: &'static str = "Files";
    const TOP_LEVEL: bool = true;
    type Api = ();
    type Middleware = ();
}

/// The `Deployments` tag: deployment creation, approval and promotion.
#[derive(Debug)]
pub struct Deployments;
impl GroupDef for Deployments {
    const ID: &'static str = "Deployments";
    const TOP_LEVEL: bool = true;
    type Api = ();
    type Middleware = ();
}

/// The `Secrets` tag: encrypted tenant secrets.
#[derive(Debug)]
pub struct Secrets;
impl GroupDef for Secrets {
    const ID: &'static str = "Secrets";
    const TOP_LEVEL: bool = true;
    type Api = ();
    type Middleware = ();
}

// ---------------------------------------------------------------------------
// System types and endpoint
// ---------------------------------------------------------------------------

/// Health status of a server dependency.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum HealthStatus {
    /// The dependency is healthy.
    Ok,
    /// The dependency is unhealthy.
    Unavailable,
}

/// Who may create a tenant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum Registration {
    /// Nobody may create a tenant.
    Disabled,
    /// Only callers with the server admin token.
    Admin,
    /// Any signed-in account.
    Open,
}

/// How people can sign in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum LoginMode {
    /// Email code sign-in is available.
    Email,
    /// Only personal tokens can be used.
    TokenOnly,
}

/// Semantic version of the running server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    /// Parse a major.minor.patch version, ignoring pre-release and build suffixes.
    pub fn parse(value: &str) -> Option<Self> {
        let core = value.split(['-', '+']).next()?;
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        let patch = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl<'de> Deserialize<'de> for Version {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("invalid version '{text}'")))
    }
}

impl Serialize for Version {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl Type for Version {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Primitive(specta::datatype::Primitive::str)
    }
}

/// The body of a healthy `GET /health`.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Health {
    /// Version of the running server.
    pub version: Version,
    /// The file storage's state.
    pub storage: HealthStatus,
    /// The storage depot's state.
    pub depot: HealthStatus,
    /// Who may create tenants.
    pub registration: Registration,
    /// How people can sign in.
    pub login: LoginMode,
}

/// The body of an unhealthy `GET /health`.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Unhealthy {
    pub version: Version,
    pub storage: HealthStatus,
    pub depot: HealthStatus,
    pub registration: Registration,
    pub login: LoginMode,
    pub error: String,
}

impl HttpStatus for Unhealthy {
    const STATUS: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
}

/// `GET /health`: report that the server, its storage and its depot are healthy.
pub const GET_HEALTH: Endpoint<(), response::Ok<Health>, response::Of<Unhealthy>, System> =
    Endpoint::get("getHealth", "/health")
        .annotate(OpenAPI::Summary("Health"))
        .annotate(OpenAPI::Description("Check that the server is alive"));

// ---------------------------------------------------------------------------
// Auth DTOs and endpoints
// ---------------------------------------------------------------------------

/// Request a sign-in code for an email address.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct StartLoginRequest {
    pub email: Email,
}

/// Response to a sign-in request. The same for every email address.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct StartLoginResponse {
    pub login_id: LoginId,
    pub expires_at: Timestamp,
}

/// Path for verifying a login.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct LoginPath {
    pub login_id: LoginId,
}

/// Submit the sign-in code.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct VerifyLoginRequest {
    pub code: String,
}

/// Refresh a session using a refresh token.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct RefreshRequest {
    pub refresh_token: String,
}

/// Log out using a refresh token.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct LogoutRequest {
    pub refresh_token: String,
}

/// The signed-in account and current token metadata.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SessionInfo {
    pub account: Account,
    pub token: TokenInfo,
}

/// A list of API tokens.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TokenList {
    pub items: Vec<TokenInfo>,
}

/// Request a new personal API token.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateTokenRequest {
    pub name: String,
    pub expires_at: Option<Timestamp>,
}

/// Path for deleting a token.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TokenPath {
    pub id: TokenId,
}

/// `POST /auth/login`.
pub const START_LOGIN: Endpoint<
    Json<StartLoginRequest>,
    response::Accepted<StartLoginResponse>,
    (),
    Auth,
> = Endpoint::post("startLogin", "/auth/login").annotate(OpenAPI::Summary("Start email sign-in"));

/// `POST /auth/login/{login_id}/verify`.
pub const VERIFY_LOGIN: Endpoint<
    (Path<LoginPath>, Json<VerifyLoginRequest>),
    response::Created<NewSession>,
    (),
    Auth,
> = Endpoint::post("verifyLogin", "/auth/login/:login_id/verify")
    .annotate(OpenAPI::Summary("Verify a sign-in code"));

/// `POST /auth/refresh`.
pub const REFRESH_SESSION: Endpoint<Json<RefreshRequest>, response::Ok<TokenPair>, (), Auth> =
    Endpoint::post("refreshSession", "/auth/refresh")
        .annotate(OpenAPI::Summary("Refresh a session"));

/// `POST /auth/logout`.
pub const LOGOUT: Endpoint<Json<LogoutRequest>, response::NoContent<()>, (), Auth> =
    Endpoint::post("logout", "/auth/logout").annotate(OpenAPI::Summary("Log out"));

/// `GET /auth/session`.
pub const GET_SESSION: Endpoint<(), response::Ok<SessionInfo>, (), Auth> =
    Endpoint::get("getSession", "/auth/session")
        .annotate(OpenAPI::Summary("Get the current session"));

/// `GET /auth/tokens`.
pub const LIST_TOKENS: Endpoint<(), response::Ok<TokenList>, (), Auth> =
    Endpoint::get("listTokens", "/auth/tokens").annotate(OpenAPI::Summary("List personal tokens"));

/// `POST /auth/tokens`.
pub const CREATE_TOKEN: Endpoint<
    Json<CreateTokenRequest>,
    response::Created<NewApiToken>,
    (),
    Auth,
> = Endpoint::post("createToken", "/auth/tokens")
    .annotate(OpenAPI::Summary("Create a personal token"));

/// `DELETE /auth/tokens/{id}`.
pub const DELETE_TOKEN: Endpoint<Path<TokenPath>, response::NoContent<()>, (), Auth> =
    Endpoint::delete("deleteToken", "/auth/tokens/:id")
        .annotate(OpenAPI::Summary("Delete a personal token"));

// ---------------------------------------------------------------------------
// Tenant DTOs and endpoints
// ---------------------------------------------------------------------------

/// Path addressing one tenant.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TenantPath {
    pub tenant: TenantId,
}

/// Query for listing tenants.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct ListTenantsQuery {
    pub include_deleted: Option<bool>,
}

/// A list of tenants.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TenantList {
    pub items: Vec<Tenant>,
}

/// Request to create a tenant.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateTenantRequest {
    pub name: String,
    pub owner_email: Option<Email>,
}

/// Response to creating a tenant.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateTenantResponse {
    pub tenant: Tenant,
    pub owner_token: Option<NewApiToken>,
}

/// `GET /tenants`.
pub const LIST_TENANTS: Endpoint<Query<ListTenantsQuery>, response::Ok<TenantList>, (), Tenants> =
    Endpoint::get("listTenants", "/tenants").annotate(OpenAPI::Summary("List accessible tenants"));

/// `POST /tenants`.
pub const CREATE_TENANT: Endpoint<
    Json<CreateTenantRequest>,
    response::Created<CreateTenantResponse>,
    (),
    Tenants,
> = Endpoint::post("createTenant", "/tenants").annotate(OpenAPI::Summary("Create a tenant"));

/// `GET /tenants/{tenant}`.
pub const GET_TENANT: Endpoint<Path<TenantPath>, response::Ok<Tenant>, (), Tenants> =
    Endpoint::get("getTenant", "/tenants/:tenant").annotate(OpenAPI::Summary("Get a tenant"));

/// `DELETE /tenants/{tenant}`.
pub const DELETE_TENANT: Endpoint<Path<TenantPath>, response::Ok<Tenant>, (), Tenants> =
    Endpoint::delete("deleteTenant", "/tenants/:tenant")
        .annotate(OpenAPI::Summary("Delete a tenant"));

/// `POST /tenants/{tenant}/restore`.
pub const RESTORE_TENANT: Endpoint<Path<TenantPath>, response::Ok<Tenant>, (), Tenants> =
    Endpoint::post("restoreTenant", "/tenants/:tenant/restore")
        .annotate(OpenAPI::Summary("Restore a deleted tenant"));

// ---------------------------------------------------------------------------
// File DTOs and endpoints
// ---------------------------------------------------------------------------

/// One file the client wants to upload.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct FileUploadSpec {
    pub sha256: Sha256,
    pub size: u64,
}

/// Request upload targets for files the server may not have.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateFileUploadsRequest {
    pub files: Vec<FileUploadSpec>,
}

/// Upload targets for the missing files.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateFileUploadsResponse {
    pub uploads: Vec<UploadTarget>,
}

/// Path for multipart upload operations.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct UploadPath {
    pub tenant: TenantId,
    pub upload_id: String,
}

/// Request fresh part upload URLs.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateFileUploadPartsRequest {
    pub parts: Vec<u32>,
}

/// Presigned part upload requests.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateFileUploadPartsResponse {
    pub parts: Vec<PartUpload>,
}

/// One uploaded part's ETag.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct UploadedPartInput {
    pub part_number: u32,
    pub etag: String,
}

/// Complete a multipart upload.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CompleteFileUploadRequest {
    pub parts: Vec<UploadedPartInput>,
}

/// Request download targets for files.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateFileDownloadsRequest {
    pub sha256: Vec<Sha256>,
}

/// Download targets.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateFileDownloadsResponse {
    pub downloads: Vec<DownloadTarget>,
}

/// Path for signed blob routes.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct BlobPath {
    pub token: String,
}

/// `POST /tenants/{tenant}/files/uploads`.
pub const CREATE_FILE_UPLOADS: Endpoint<
    (Path<TenantPath>, Json<CreateFileUploadsRequest>),
    response::Ok<CreateFileUploadsResponse>,
    (),
    Files,
> = Endpoint::post("createFileUploads", "/tenants/:tenant/files/uploads")
    .annotate(OpenAPI::Summary("Create file upload targets"));

/// `POST /tenants/{tenant}/files/uploads/{upload_id}/parts`.
pub const CREATE_FILE_UPLOAD_PARTS: Endpoint<
    (Path<UploadPath>, Json<CreateFileUploadPartsRequest>),
    response::Ok<CreateFileUploadPartsResponse>,
    (),
    Files,
> = Endpoint::post(
    "createFileUploadParts",
    "/tenants/:tenant/files/uploads/:upload_id/parts",
)
.annotate(OpenAPI::Summary("Create multipart upload part URLs"));

/// `POST /tenants/{tenant}/files/uploads/{upload_id}/complete`.
pub const COMPLETE_FILE_UPLOAD: Endpoint<
    (Path<UploadPath>, Json<CompleteFileUploadRequest>),
    response::Ok<FileInfo>,
    (),
    Files,
> = Endpoint::post(
    "completeFileUpload",
    "/tenants/:tenant/files/uploads/:upload_id/complete",
)
.annotate(OpenAPI::Summary("Complete a multipart upload"));

/// `DELETE /tenants/{tenant}/files/uploads/{upload_id}`.
pub const ABORT_FILE_UPLOAD: Endpoint<Path<UploadPath>, response::NoContent<()>, (), Files> =
    Endpoint::delete(
        "abortFileUpload",
        "/tenants/:tenant/files/uploads/:upload_id",
    )
    .annotate(OpenAPI::Summary("Abort a multipart upload"));

/// `POST /tenants/{tenant}/files/downloads`.
pub const CREATE_FILE_DOWNLOADS: Endpoint<
    (Path<TenantPath>, Json<CreateFileDownloadsRequest>),
    response::Ok<CreateFileDownloadsResponse>,
    (),
    Files,
> = Endpoint::post("createFileDownloads", "/tenants/:tenant/files/downloads")
    .annotate(OpenAPI::Summary("Create file download targets"));

/// `PUT /blobs/{token}` (filesystem storage only).
pub const UPLOAD_BLOB: Endpoint<(Path<BlobPath>, Body), response::NoContent<()>, (), Files> =
    Endpoint::put("uploadBlob", "/blobs/:token").annotate(OpenAPI::Summary("Upload a signed blob"));

/// `GET /blobs/{token}` (filesystem storage only).
pub const DOWNLOAD_BLOB: Endpoint<Path<BlobPath>, response::Ok<Body>, (), Files> =
    Endpoint::get("downloadBlob", "/blobs/:token")
        .annotate(OpenAPI::Summary("Download a signed blob"));

/// Helper to build an ordinary HTTP header map for presigned requests.
pub type Headers = BTreeMap<String, String>;

// ---------------------------------------------------------------------------
// Deployment DTOs and endpoints
// ---------------------------------------------------------------------------

/// Request to stage a new deployment.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateDeploymentRequest {
    pub config: ResolvedConfig,
    pub message: Option<String>,
}

/// Path addressing one deployment.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct DeploymentPath {
    pub tenant: TenantId,
    pub version: DeploymentVersion,
}

/// Query for listing deployments.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct ListDeploymentsQuery {
    pub limit: Option<u32>,
    pub cursor: Option<DeploymentVersion>,
}

/// A page of deployments.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct DeploymentList {
    pub items: Vec<Deployment>,
    pub active: Option<DeploymentVersion>,
    pub next_cursor: Option<DeploymentVersion>,
}

/// Request to approve a deployment.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct ApproveDeploymentRequest {
    pub force: Option<bool>,
}

/// Request to redeploy an existing deployment's configuration.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct RedeployDeploymentRequest {
    pub message: Option<String>,
}

/// `POST /tenants/{tenant}/deployments`.
pub const CREATE_DEPLOYMENT: Endpoint<
    (Path<TenantPath>, Json<CreateDeploymentRequest>),
    response::Created<Deployment>,
    (),
    Deployments,
> = Endpoint::post("createDeployment", "/tenants/:tenant/deployments")
    .annotate(OpenAPI::Summary("Create a deployment"));

/// `GET /tenants/{tenant}/deployments`.
pub const LIST_DEPLOYMENTS: Endpoint<
    (Path<TenantPath>, Query<ListDeploymentsQuery>),
    response::Ok<DeploymentList>,
    (),
    Deployments,
> = Endpoint::get("listDeployments", "/tenants/:tenant/deployments")
    .annotate(OpenAPI::Summary("List deployments"));

/// `GET /tenants/{tenant}/deployments/{version}`.
pub const GET_DEPLOYMENT: Endpoint<
    Path<DeploymentPath>,
    response::Ok<DeploymentDetail>,
    (),
    Deployments,
> = Endpoint::get("getDeployment", "/tenants/:tenant/deployments/:version")
    .annotate(OpenAPI::Summary("Get a deployment"));

/// `GET /tenants/{tenant}/deployments/{version}/config`.
pub const GET_DEPLOYMENT_CONFIG: Endpoint<
    Path<DeploymentPath>,
    response::Ok<ResolvedConfig>,
    (),
    Deployments,
> = Endpoint::get(
    "getDeploymentConfig",
    "/tenants/:tenant/deployments/:version/config",
)
.annotate(OpenAPI::Summary(
    "Get a deployment's resolved configuration",
));

/// `POST /tenants/{tenant}/deployments/{version}/approve`.
pub const APPROVE_DEPLOYMENT: Endpoint<
    (Path<DeploymentPath>, Json<ApproveDeploymentRequest>),
    response::Ok<Deployment>,
    (),
    Deployments,
> = Endpoint::post(
    "approveDeployment",
    "/tenants/:tenant/deployments/:version/approve",
)
.annotate(OpenAPI::Summary("Approve a pending deployment"));

/// `POST /tenants/{tenant}/deployments/{version}/promote`.
pub const PROMOTE_DEPLOYMENT: Endpoint<
    Path<DeploymentPath>,
    response::Ok<Deployment>,
    (),
    Deployments,
> = Endpoint::post(
    "promoteDeployment",
    "/tenants/:tenant/deployments/:version/promote",
)
.annotate(OpenAPI::Summary("Promote an approved deployment"));

/// `POST /tenants/{tenant}/deployments/{version}/redeploy`.
pub const REDEPLOY_DEPLOYMENT: Endpoint<
    (Path<DeploymentPath>, Json<RedeployDeploymentRequest>),
    response::Created<Deployment>,
    (),
    Deployments,
> = Endpoint::post(
    "redeployDeployment",
    "/tenants/:tenant/deployments/:version/redeploy",
)
.annotate(OpenAPI::Summary(
    "Create a new deployment from an existing one",
));

// ---------------------------------------------------------------------------
// Secret DTOs and endpoints
// ---------------------------------------------------------------------------

/// Path addressing one secret.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SecretPath {
    pub tenant: TenantId,
    pub name: SecretName,
}

/// A list of secrets (metadata only).
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SecretList {
    pub items: Vec<SecretInfo>,
}

/// Request to create or replace a secret.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct PutSecretRequest {
    pub value: String,
}

/// `GET /tenants/{tenant}/secrets`.
pub const LIST_SECRETS: Endpoint<Path<TenantPath>, response::Ok<SecretList>, (), Secrets> =
    Endpoint::get("listSecrets", "/tenants/:tenant/secrets")
        .annotate(OpenAPI::Summary("List secrets"));

/// `PUT /tenants/{tenant}/secrets/{name}`.
pub const PUT_SECRET: Endpoint<
    (Path<SecretPath>, Json<PutSecretRequest>),
    response::Ok<SecretInfo>,
    (),
    Secrets,
> = Endpoint::put("putSecret", "/tenants/:tenant/secrets/:name")
    .annotate(OpenAPI::Summary("Create or replace a secret"));

/// `DELETE /tenants/{tenant}/secrets/{name}`.
pub const DELETE_SECRET: Endpoint<Path<SecretPath>, response::NoContent<()>, (), Secrets> =
    Endpoint::delete("deleteSecret", "/tenants/:tenant/secrets/:name")
        .annotate(OpenAPI::Summary("Delete a secret"));

/// Re-export domain types used by the CLI.
pub use mttx_domain as domain;
/// Convenience alias for a path/query-free request body type.
pub use ruse::NoPayload;
/// Keep imports used by downstream crates explicit.
#[allow(unused_imports)]
use {Actor as _Actor, Bytes as _Bytes};
