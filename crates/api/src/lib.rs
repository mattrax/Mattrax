//! The Mattrax HTTP API: endpoint definitions, request/response bodies and errors.
//!
//! Every endpoint constant is shared by the server handlers, the OpenAPI
//! document and the typed CLI client.

use std::collections::BTreeMap;

use mttx_config::ResolvedConfig;
use mttx_domain::{
    Account, Actor, Deployment, DeploymentDetail, DeploymentVersion, DownloadTarget, Email,
    FileInfo, LoginId, PartUpload, SecretInfo, SecretName, Sha256, Tenant, TenantId, Timestamp,
    TokenInfo, UploadTarget,
};
use ruse::{
    Body, Bytes, Endpoint, GroupDef, HttpStatus, Json, Path, Query, StatusCode, With, response,
};
use ruse_openapi::OpenAPI;
use serde::{Deserialize, Serialize};
use specta::Type;

pub use mttx_config::ResolvedConfig as ResolvedConfigType;

pub mod access;
pub use access::*;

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
    type Api = V1;
    type Middleware = ();
}

/// The `Tenants` tag: tenant records and lifecycle.
#[derive(Debug)]
pub struct Tenants;
impl GroupDef for Tenants {
    const ID: &'static str = "Tenants";
    const TOP_LEVEL: bool = true;
    type Api = V1;
    type Middleware = ();
}

/// The `Files` tag: file upload URLs, downloads and blob routes.
#[derive(Debug)]
pub struct Files;
impl GroupDef for Files {
    const ID: &'static str = "Files";
    const TOP_LEVEL: bool = true;
    type Api = V1;
    type Middleware = ();
}

/// The `Deployments` tag: deployment creation, approval and promotion.
#[derive(Debug)]
pub struct Deployments;
impl GroupDef for Deployments {
    const ID: &'static str = "Deployments";
    const TOP_LEVEL: bool = true;
    type Api = V1;
    type Middleware = ();
}

/// The `Secrets` tag: encrypted tenant secrets.
#[derive(Debug)]
pub struct Secrets;
impl GroupDef for Secrets {
    const ID: &'static str = "Secrets";
    const TOP_LEVEL: bool = true;
    type Api = V1;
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
pub const GET_HEALTH: Endpoint<
    (),
    response::Ok<Health>,
    response::Of<Unhealthy>,
    With<System, (Public,)>,
> = Endpoint::get("getHealth", "/health")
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

/// The `Me` tag: the signed-in account and token information.
#[derive(Debug)]
pub struct Me;
impl GroupDef for Me {
    const ID: &'static str = "Me";
    const TOP_LEVEL: bool = true;
    type Api = V1;
    type Middleware = ();
}

/// The signed-in identity and token metadata returned by `GET /me`.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct MeInfo {
    pub account: Account,
    pub token: TokenInfo,
    pub scopes: Vec<String>,
    pub client_id: Option<String>,
}

/// `GET /me`.
pub const GET_ME: Endpoint<(), response::Ok<MeInfo>, (), With<Me, (AccountScope<AccountRead>,)>> =
    Endpoint::get("getMe", "/me").annotate(OpenAPI::Summary("Get the current account and token"));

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

/// An OAuth token grant returned to a client.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct OAuthTokenGrant {
    pub access_token: String,
    pub token_type: String,
    pub expires_in: u64,
    pub refresh_token: Option<String>,
    pub scope: String,
}

/// Response to creating a tenant.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateTenantResponse {
    pub tenant: Tenant,
    pub owner_grant: Option<OAuthTokenGrant>,
}

/// `GET /tenants`.
pub const LIST_TENANTS: Endpoint<
    Query<ListTenantsQuery>,
    response::Ok<TenantList>,
    (),
    With<Tenants, (AccountScope<TenantsRead>,)>,
> = Endpoint::get("listTenants", "/tenants").annotate(OpenAPI::Summary("List accessible tenants"));

/// `POST /tenants`.
pub const CREATE_TENANT: Endpoint<
    Json<CreateTenantRequest>,
    response::Created<CreateTenantResponse>,
    (),
    With<Tenants, (AdminOrScope<TenantsWrite>,)>,
> = Endpoint::post("createTenant", "/tenants").annotate(OpenAPI::Summary("Create a tenant"));

/// `GET /tenants/{tenant}`.
pub const GET_TENANT: Endpoint<
    Path<TenantPath>,
    response::Ok<Tenant>,
    (),
    With<Tenants, (TenantScope<TenantsRead>,)>,
> = Endpoint::get("getTenant", "/tenants/:tenant").annotate(OpenAPI::Summary("Get a tenant"));

/// `DELETE /tenants/{tenant}`.
pub const DELETE_TENANT: Endpoint<
    Path<TenantPath>,
    response::Ok<Tenant>,
    (),
    With<Tenants, (TenantScope<TenantsWrite>,)>,
> = Endpoint::delete("deleteTenant", "/tenants/:tenant")
    .annotate(OpenAPI::Summary("Delete a tenant"));

/// `POST /tenants/{tenant}/restore`.
pub const RESTORE_TENANT: Endpoint<
    Path<TenantPath>,
    response::Ok<Tenant>,
    (),
    With<Tenants, (AccountScope<TenantsWrite>,)>,
> = Endpoint::post("restoreTenant", "/tenants/:tenant/restore")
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
    With<Files, (TenantScope<FilesWrite>,)>,
> = Endpoint::post("createFileUploads", "/tenants/:tenant/files/uploads")
    .annotate(OpenAPI::Summary("Create file upload targets"));

/// `POST /tenants/{tenant}/files/uploads/{upload_id}/parts`.
pub const CREATE_FILE_UPLOAD_PARTS: Endpoint<
    (Path<UploadPath>, Json<CreateFileUploadPartsRequest>),
    response::Ok<CreateFileUploadPartsResponse>,
    (),
    With<Files, (TenantScope<FilesWrite>,)>,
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
    With<Files, (TenantScope<FilesWrite>,)>,
> = Endpoint::post(
    "completeFileUpload",
    "/tenants/:tenant/files/uploads/:upload_id/complete",
)
.annotate(OpenAPI::Summary("Complete a multipart upload"));

/// `DELETE /tenants/{tenant}/files/uploads/{upload_id}`.
pub const ABORT_FILE_UPLOAD: Endpoint<
    Path<UploadPath>,
    response::NoContent<()>,
    (),
    With<Files, (TenantScope<FilesWrite>,)>,
> = Endpoint::delete(
    "abortFileUpload",
    "/tenants/:tenant/files/uploads/:upload_id",
)
.annotate(OpenAPI::Summary("Abort a multipart upload"));

/// `POST /tenants/{tenant}/files/downloads`.
pub const CREATE_FILE_DOWNLOADS: Endpoint<
    (Path<TenantPath>, Json<CreateFileDownloadsRequest>),
    response::Ok<CreateFileDownloadsResponse>,
    (),
    With<Files, (TenantScope<FilesRead>,)>,
> = Endpoint::post("createFileDownloads", "/tenants/:tenant/files/downloads")
    .annotate(OpenAPI::Summary("Create file download targets"));

/// `PUT /blobs/{token}` (filesystem storage only).
pub const UPLOAD_BLOB: Endpoint<
    (Path<BlobPath>, Body),
    response::NoContent<()>,
    (),
    With<Files, (Public,)>,
> = Endpoint::put("uploadBlob", "/blobs/:token").annotate(OpenAPI::Summary("Upload a signed blob"));

/// `GET /blobs/{token}` (filesystem storage only).
pub const DOWNLOAD_BLOB: Endpoint<Path<BlobPath>, response::Ok<Body>, (), With<Files, (Public,)>> =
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
    With<Deployments, (TenantScope<DeploymentsWrite>,)>,
> = Endpoint::post("createDeployment", "/tenants/:tenant/deployments")
    .annotate(OpenAPI::Summary("Create a deployment"));

/// `GET /tenants/{tenant}/deployments`.
pub const LIST_DEPLOYMENTS: Endpoint<
    (Path<TenantPath>, Query<ListDeploymentsQuery>),
    response::Ok<DeploymentList>,
    (),
    With<Deployments, (TenantScope<DeploymentsRead>,)>,
> = Endpoint::get("listDeployments", "/tenants/:tenant/deployments")
    .annotate(OpenAPI::Summary("List deployments"));

/// `GET /tenants/{tenant}/deployments/{version}`.
pub const GET_DEPLOYMENT: Endpoint<
    Path<DeploymentPath>,
    response::Ok<DeploymentDetail>,
    (),
    With<Deployments, (TenantScope<DeploymentsRead>,)>,
> = Endpoint::get("getDeployment", "/tenants/:tenant/deployments/:version")
    .annotate(OpenAPI::Summary("Get a deployment"));

/// `GET /tenants/{tenant}/deployments/{version}/config`.
pub const GET_DEPLOYMENT_CONFIG: Endpoint<
    Path<DeploymentPath>,
    response::Ok<ResolvedConfig>,
    (),
    With<Deployments, (TenantScope<DeploymentsRead>,)>,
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
    With<Deployments, (TenantScope<DeploymentsApprove>,)>,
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
    With<Deployments, (TenantScope<DeploymentsPromote>,)>,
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
    With<Deployments, (TenantScope<DeploymentsWrite>,)>,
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
pub const LIST_SECRETS: Endpoint<
    Path<TenantPath>,
    response::Ok<SecretList>,
    (),
    With<Secrets, (TenantScope<SecretsRead>,)>,
> = Endpoint::get("listSecrets", "/tenants/:tenant/secrets")
    .annotate(OpenAPI::Summary("List secrets"));

/// `PUT /tenants/{tenant}/secrets/{name}`.
pub const PUT_SECRET: Endpoint<
    (Path<SecretPath>, Json<PutSecretRequest>),
    response::Ok<SecretInfo>,
    (),
    With<Secrets, (TenantScope<SecretsWrite>,)>,
> = Endpoint::put("putSecret", "/tenants/:tenant/secrets/:name")
    .annotate(OpenAPI::Summary("Create or replace a secret"));

/// `DELETE /tenants/{tenant}/secrets/{name}`.
pub const DELETE_SECRET: Endpoint<
    Path<SecretPath>,
    response::NoContent<()>,
    (),
    With<Secrets, (TenantScope<SecretsWrite>,)>,
> = Endpoint::delete("deleteSecret", "/tenants/:tenant/secrets/:name")
    .annotate(OpenAPI::Summary("Delete a secret"));

/// Re-export domain types used by the CLI.
pub use mttx_domain as domain;
/// Convenience alias for a path/query-free request body type.
pub use ruse::NoPayload;
/// Keep imports used by downstream crates explicit.
#[allow(unused_imports)]
use {Actor as _Actor, Bytes as _Bytes};

// ---------------------------------------------------------------------------
// Android device management admin DTOs and endpoints
// ---------------------------------------------------------------------------

/// The `Devices` tag: enrolled devices and device actions.
#[derive(Debug)]
pub struct Devices;
impl GroupDef for Devices {
    const ID: &'static str = "Devices";
    const TOP_LEVEL: bool = true;
    type Api = V1;
    type Middleware = ();
}

/// The `Enrollment` tag: enrollment links and provisioning data.
#[derive(Debug)]
pub struct Enrollment;
impl GroupDef for Enrollment {
    const ID: &'static str = "Enrollment";
    const TOP_LEVEL: bool = true;
    type Api = V1;
    type Middleware = ();
}

/// The device management mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DeviceMode {
    DeviceOwner,
    WorkProfile,
}

/// The lifecycle state of a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DeviceStatus {
    Enrolled,
    Unenrolling,
    Unenrolled,
    UnenrollUnconfirmed,
    Revoked,
}

/// A declaration's reported state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeclarationReport {
    pub id: String,
    pub token: String,
    pub state: String,
    #[serde(default)]
    pub error: Option<String>,
}

/// A device summary in a listing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceSummary {
    pub id: String,
    pub mode: DeviceMode,
    pub state: DeviceStatus,
    pub enrolled_at: Timestamp,
    pub last_check_in_at: Option<Timestamp>,
    /// The manifest token the device reported on its last sync.
    pub manifest_token: Option<Sha256>,
    /// The manifest token of the active deployment, if it has Android policies.
    pub desired_manifest_token: Option<Sha256>,
    /// True when the reported manifest matches the desired manifest and no
    /// declaration is failed or unsupported.
    pub converged: bool,
    pub user_unenroll_allowed: bool,
    pub pending_commands: Vec<String>,
    pub unenroll_requested_at: Option<Timestamp>,
    pub unenroll_factory_reset: bool,
    pub unenroll_delivered_at: Option<Timestamp>,
    pub unenroll_acknowledged_at: Option<Timestamp>,
    pub unenroll_completed_at: Option<Timestamp>,
    pub last_error: Option<String>,
}

/// Certificate metadata for a device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceCertificateInfo {
    pub certificate_id: String,
    pub serial: String,
    pub issued_at: Timestamp,
    pub expires_at: Timestamp,
    pub revoked_at: Option<Timestamp>,
    pub retired_at: Option<Timestamp>,
    pub pending_certificate_id: Option<String>,
}

/// Detailed state of one device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceDetail {
    #[serde(flatten)]
    pub summary: DeviceSummary,
    pub facts: DeviceFactsReport,
    pub declarations: Vec<DeclarationReport>,
    pub certificate: Option<DeviceCertificateInfo>,
    pub approved_by: Option<Email>,
}

/// Device facts reported by the device for previews. Never trusted for
/// authorisation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceFactsReport {
    pub os_version: Option<String>,
    pub sdk_int: Option<u32>,
    pub management_mode: Option<String>,
    pub capabilities: Vec<String>,
}

/// Query for listing devices.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct ListDevicesQuery {
    pub mode: Option<DeviceMode>,
    pub state: Option<DeviceStatus>,
    pub search: Option<String>,
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

/// A page of devices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceList {
    pub items: Vec<DeviceSummary>,
    pub next_cursor: Option<String>,
}

/// Path addressing one device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DevicePath {
    pub tenant: TenantId,
    pub device: String,
}

/// Request to queue device unenroll.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct QueueUnenrollRequest {
    #[serde(default)]
    pub factory_reset: Option<bool>,
}

/// Request to change the per-device user-unenroll permission.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SetUserUnenrollRequest {
    pub allowed: bool,
}

/// Request to create an Android enrollment token.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct CreateEnrollmentRequest {
    pub mode: Option<DeviceMode>,
    pub expires_in_seconds: Option<u32>,
}

/// An enrollment token and the ways to deliver it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EnrollmentTokenCreated {
    /// The one-time token. Shown once; only its hash is stored.
    pub token: String,
    pub expires_at: Timestamp,
    pub mode: Option<DeviceMode>,
    pub server_url: String,
    pub ca_pin: String,
    /// A `mattrax://enroll` link carrying the server, CA pin, token and mode.
    pub enroll_uri: String,
    /// The same provisioning data for QR codes, zero-touch and managed Google
    /// Play extras.
    pub qr_payload: String,
    /// Human-readable provisioning extras.
    pub provisioning_extras: BTreeMap<String, String>,
}

/// `GET /tenants/{tenant}/devices`.
pub const LIST_DEVICES: Endpoint<
    (Path<TenantPath>, Query<ListDevicesQuery>),
    response::Ok<DeviceList>,
    (),
    With<Devices, (TenantScope<DevicesRead>,)>,
> = Endpoint::get("listDevices", "/tenants/:tenant/devices")
    .annotate(OpenAPI::Summary("List managed devices"));

/// `GET /tenants/{tenant}/devices/{device}`.
pub const GET_DEVICE: Endpoint<
    Path<DevicePath>,
    response::Ok<DeviceDetail>,
    (),
    With<Devices, (TenantScope<DevicesRead>,)>,
> = Endpoint::get("getDevice", "/tenants/:tenant/devices/:device")
    .annotate(OpenAPI::Summary("Get one device"));

/// `POST /tenants/{tenant}/devices/{device}/unenroll`.
pub const QUEUE_DEVICE_UNENROLL: Endpoint<
    (Path<DevicePath>, Json<QueueUnenrollRequest>),
    response::Ok<DeviceDetail>,
    (),
    With<Devices, (TenantScope<DevicesManage>,)>,
> = Endpoint::post(
    "queueDeviceUnenroll",
    "/tenants/:tenant/devices/:device/unenroll",
)
.annotate(OpenAPI::Summary("Queue a server-initiated unenroll"));

/// `POST /tenants/{tenant}/devices/{device}/unenroll/cancel`.
pub const CANCEL_DEVICE_UNENROLL: Endpoint<
    Path<DevicePath>,
    response::Ok<DeviceDetail>,
    (),
    With<Devices, (TenantScope<DevicesManage>,)>,
> = Endpoint::post(
    "cancelDeviceUnenroll",
    "/tenants/:tenant/devices/:device/unenroll/cancel",
)
.annotate(OpenAPI::Summary(
    "Cancel a pending unenroll before delivery",
));

/// `PUT /tenants/{tenant}/devices/{device}/user-unenroll`.
pub const SET_DEVICE_USER_UNENROLL: Endpoint<
    (Path<DevicePath>, Json<SetUserUnenrollRequest>),
    response::Ok<DeviceDetail>,
    (),
    With<Devices, (TenantScope<DevicesManage>,)>,
> = Endpoint::put(
    "setDeviceUserUnenroll",
    "/tenants/:tenant/devices/:device/user-unenroll",
)
.annotate(OpenAPI::Summary(
    "Set whether the user may unenroll this device",
));

/// `POST /tenants/{tenant}/enrollments/android`.
pub const CREATE_ANDROID_ENROLLMENT: Endpoint<
    (Path<TenantPath>, Json<CreateEnrollmentRequest>),
    response::Created<EnrollmentTokenCreated>,
    (),
    With<Enrollment, (TenantScope<EnrollmentsCreate>,)>,
> = Endpoint::post(
    "createAndroidEnrollment",
    "/tenants/:tenant/enrollments/android",
)
.annotate(OpenAPI::Summary("Create an Android enrollment token"));

/// Re-export Android policy types for clients.
pub use android_dm_policy::{DeviceFacts, ManagementMode};

// ---------------------------------------------------------------------------
// OAuth 2.1 authorization server protocol
// ---------------------------------------------------------------------------

/// The `OAuth` tag: RFC 8414/9728 metadata and OAuth protocol endpoints.
#[derive(Debug)]
pub struct OAuth;
impl GroupDef for OAuth {
    const ID: &'static str = "OAuth";
    const TOP_LEVEL: bool = true;
    type Api = ();
    type Middleware = ();
}

/// Query parameters for `GET /oauth/authorize`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct OAuthAuthorizeQuery {
    pub response_type: Option<String>,
    pub client_id: Option<String>,
    pub redirect_uri: Option<String>,
    pub scope: Option<String>,
    pub state: Option<String>,
    pub code_challenge: Option<String>,
    pub code_challenge_method: Option<String>,
    pub login_hint: Option<String>,
    pub prompt: Option<String>,
}

/// `GET /.well-known/oauth-authorization-server`.
pub const GET_OAUTH_AUTHORIZATION_SERVER_METADATA: Endpoint<
    (),
    response::Ok<Body>,
    (),
    With<OAuth, (Public,)>,
> = Endpoint::get(
    "getOAuthAuthorizationServerMetadata",
    "/.well-known/oauth-authorization-server",
)
.annotate(OpenAPI::Summary("OAuth authorization server metadata"));

/// `GET /.well-known/oauth-protected-resource`.
pub const GET_OAUTH_PROTECTED_RESOURCE_METADATA: Endpoint<
    (),
    response::Ok<Body>,
    (),
    With<OAuth, (Public,)>,
> = Endpoint::get(
    "getOAuthProtectedResourceMetadata",
    "/.well-known/oauth-protected-resource",
)
.annotate(OpenAPI::Summary("OAuth protected resource metadata"));

/// `GET /oauth/authorize`.
pub const GET_OAUTH_AUTHORIZE: Endpoint<
    Query<OAuthAuthorizeQuery>,
    response::Ok<Body>,
    (),
    With<OAuth, (Public,)>,
> = Endpoint::get("oauthAuthorize", "/oauth/authorize")
    .annotate(OpenAPI::Summary("Start an OAuth authorization request"));

/// `POST /oauth/token`.
pub const POST_OAUTH_TOKEN: Endpoint<Body, response::Ok<Body>, (), With<OAuth, (Public,)>> =
    Endpoint::post("oauthToken", "/oauth/token")
        .annotate(OpenAPI::Summary("Exchange an OAuth grant for tokens"));

/// `POST /oauth/revoke`.
pub const POST_OAUTH_REVOKE: Endpoint<Body, response::Ok<Body>, (), With<OAuth, (Public,)>> =
    Endpoint::post("oauthRevoke", "/oauth/revoke")
        .annotate(OpenAPI::Summary("Revoke an OAuth token"));

/// `POST /oauth/device_authorization`.
pub const POST_OAUTH_DEVICE_AUTHORIZATION: Endpoint<
    Body,
    response::Ok<Body>,
    (),
    With<OAuth, (Public,)>,
> = Endpoint::post("oauthDeviceAuthorization", "/oauth/device_authorization").annotate(
    OpenAPI::Summary("Start the OAuth device authorization grant"),
);

/// `POST /oauth/register`.
pub const POST_OAUTH_REGISTER: Endpoint<Body, response::Ok<Body>, (), With<OAuth, (Public,)>> =
    Endpoint::post("oauthRegister", "/oauth/register")
        .annotate(OpenAPI::Summary("Register a public OAuth client"));

// ---------------------------------------------------------------------------
// Authorization-server UI API (cookie session)
// ---------------------------------------------------------------------------

/// The `AuthUi` tag: cookie-authenticated browser endpoints for the auth SPA.
#[derive(Debug)]
pub struct AuthUi;
impl GroupDef for AuthUi {
    const ID: &'static str = "AuthUi";
    const TOP_LEVEL: bool = true;
    type Api = ();
    type Middleware = ();
}

/// The current browser session and CSRF token.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct BrowserSessionInfo {
    pub account: Option<Account>,
    pub expires_at: Option<Timestamp>,
    pub csrf_token: String,
}

/// Email sign-in code verification.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct EmailVerifyRequest {
    pub login_id: LoginId,
    pub code: String,
}

/// Whether to start a passkey login or registration ceremony.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum PasskeyMode {
    Login,
    Register,
}

/// Passkey ceremony options request.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct PasskeyOptionsRequest {
    pub mode: PasskeyMode,
    pub email: Option<Email>,
}

/// Path for a pending authorization request or device user code.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct AuthRequestPath {
    pub id: String,
}

/// Approve or deny a pending authorization or device request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum AuthDecision {
    Approve,
    Deny,
}

/// Consent decision body.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct AuthRequestDecision {
    pub decision: AuthDecision,
}

/// A scope as shown to the user on the consent screen.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct ScopeInfo {
    pub name: String,
    pub description: String,
}

/// Pending authorization request context for the consent or device screen.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct AuthRequestContext {
    pub id: String,
    /// `consent` for an authorization-code request, `device` for a device grant.
    pub kind: String,
    pub client_id: String,
    pub client_name: String,
    pub logo_uri: Option<String>,
    pub client_source: String,
    pub is_builtin: bool,
    pub redirect_uri: Option<String>,
    pub redirect_origin: Option<String>,
    pub scopes: Vec<ScopeInfo>,
    pub state: Option<String>,
    pub user_code: Option<String>,
    pub expires_at: Timestamp,
    pub signed_in: Option<Account>,
}

/// Result of approving or denying a request.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct AuthRequestDecisionResponse {
    /// Where the browser should navigate next, for authorization-code flows.
    pub redirect_to: Option<String>,
    /// `approved` or `denied`.
    pub status: String,
}

/// `GET /auth/session`.
pub const GET_AUTH_UI_SESSION: Endpoint<(), response::Ok<BrowserSessionInfo>, (), AuthUi> =
    Endpoint::get("getAuthUiSession", "/auth/session")
        .annotate(OpenAPI::Summary("Get the current browser session"));

/// `DELETE /auth/session`.
pub const DELETE_AUTH_UI_SESSION: Endpoint<(), response::NoContent<()>, (), AuthUi> =
    Endpoint::delete("deleteAuthUiSession", "/auth/session")
        .annotate(OpenAPI::Summary("Log out of the browser session"));

/// `POST /auth/email/start`.
pub const START_AUTH_UI_EMAIL: Endpoint<
    Json<StartLoginRequest>,
    response::Accepted<StartLoginResponse>,
    (),
    AuthUi,
> = Endpoint::post("startAuthUiEmail", "/auth/email/start")
    .annotate(OpenAPI::Summary("Send a sign-in code"));

/// `POST /auth/email/verify`.
pub const VERIFY_AUTH_UI_EMAIL: Endpoint<
    Json<EmailVerifyRequest>,
    response::Ok<BrowserSessionInfo>,
    (),
    AuthUi,
> = Endpoint::post("verifyAuthUiEmail", "/auth/email/verify")
    .annotate(OpenAPI::Summary("Verify a sign-in code"));

/// `POST /auth/passkey/options`.
pub const PASSKEY_UI_OPTIONS: Endpoint<
    Json<PasskeyOptionsRequest>,
    response::Ok<Body>,
    (),
    AuthUi,
> = Endpoint::post("passkeyUiOptions", "/auth/passkey/options")
    .annotate(OpenAPI::Summary("Start a passkey ceremony"));

/// `POST /auth/passkey/verify`.
pub const PASSKEY_UI_VERIFY: Endpoint<Body, response::Ok<Body>, (), AuthUi> =
    Endpoint::post("passkeyUiVerify", "/auth/passkey/verify")
        .annotate(OpenAPI::Summary("Finish a passkey ceremony"));

/// `GET /auth/requests/{id}`.
pub const GET_AUTH_UI_REQUEST: Endpoint<
    Path<AuthRequestPath>,
    response::Ok<AuthRequestContext>,
    (),
    AuthUi,
> = Endpoint::get("getAuthUiRequest", "/auth/requests/:id")
    .annotate(OpenAPI::Summary("Get a pending authorization request"));

/// `POST /auth/requests/{id}`.
pub const DECIDE_AUTH_UI_REQUEST: Endpoint<
    (Path<AuthRequestPath>, Json<AuthRequestDecision>),
    response::Ok<AuthRequestDecisionResponse>,
    (),
    AuthUi,
> = Endpoint::post("decideAuthUiRequest", "/auth/requests/:id").annotate(OpenAPI::Summary(
    "Approve or deny a pending authorization request",
));

// ---------------------------------------------------------------------------
// Enrollment authorization screen API
// ---------------------------------------------------------------------------

/// The `Enroll` tag: browser approval of a device enrollment session.
#[derive(Debug)]
pub struct Enroll;
impl GroupDef for Enroll {
    const ID: &'static str = "Enroll";
    const TOP_LEVEL: bool = true;
    type Api = ();
    type Middleware = ();
}

/// Path for an enrollment session.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct EnrollmentSessionPath {
    pub session: String,
}

/// Context shown on the enrollment approval screen.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct EnrollmentContext {
    pub tenant_id: TenantId,
    pub tenant_name: String,
    pub platform: String,
    pub mode: String,
    pub key_fingerprint: String,
    pub expires_at: Timestamp,
    pub signed_in: Account,
    pub assigned_user_email: Option<Email>,
}

/// A user chosen to own an enrolled device.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct AssignedUserInput {
    pub email: Email,
}

/// Approve or deny an enrollment session.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct EnrollmentDecision {
    pub decision: AuthDecision,
    #[serde(default)]
    pub assigned_user: Option<AssignedUserInput>,
}

/// Result of approving or denying enrollment.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct EnrollmentDecisionResponse {
    /// Callback URL to open so the device can finish enrollment.
    pub redirect_to: String,
    pub status: String,
}

/// `GET /enroll/{session}/context`.
pub const GET_ENROLL_CONTEXT: Endpoint<
    Path<EnrollmentSessionPath>,
    response::Ok<EnrollmentContext>,
    (),
    Enroll,
> = Endpoint::get("getEnrollContext", "/enroll/:session/context").annotate(OpenAPI::Summary(
    "Get the enrollment approval screen context",
));

/// `POST /enroll/{session}`.
pub const DECIDE_ENROLL: Endpoint<
    (Path<EnrollmentSessionPath>, Json<EnrollmentDecision>),
    response::Ok<EnrollmentDecisionResponse>,
    (),
    Enroll,
> = Endpoint::post("decideEnroll", "/enroll/:session")
    .annotate(OpenAPI::Summary("Approve or deny a device enrollment"));

// ---------------------------------------------------------------------------
// SSO discovery and protocol endpoints
// ---------------------------------------------------------------------------

/// The `Sso` tag: tenant identity provider sign-in.
#[derive(Debug)]
pub struct Sso;
impl GroupDef for Sso {
    const ID: &'static str = "Sso";
    const TOP_LEVEL: bool = true;
    type Api = ();
    type Middleware = ();
}

/// Query for provider discovery by email.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct SsoProvidersQuery {
    pub email: Option<String>,
}

/// One configured identity provider discovered for an email address.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SsoProviderInfo {
    /// Opaque provider key used in SSO URLs.
    pub key: String,
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub tenant_id: Option<TenantId>,
    pub tenant_name: Option<String>,
}

/// Providers offered for an email address.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SsoProvidersResponse {
    pub providers: Vec<SsoProviderInfo>,
}

/// Path for a provider-scoped SSO request.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SsoProviderPath {
    pub provider: String,
}

/// Query for starting SSO.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct SsoStartQuery {
    pub next: Option<String>,
    pub enrollment: Option<String>,
}

/// Query on the OIDC callback.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct SsoCallbackQuery {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}

/// `GET /auth/sso/providers`.
pub const GET_SSO_PROVIDERS: Endpoint<
    Query<SsoProvidersQuery>,
    response::Ok<SsoProvidersResponse>,
    (),
    Sso,
> = Endpoint::get("getSsoProviders", "/auth/sso/providers")
    .annotate(OpenAPI::Summary("Discover SSO providers for an email"));

/// `GET /auth/sso/{provider}/start`.
pub const GET_SSO_START: Endpoint<
    (Path<SsoProviderPath>, Query<SsoStartQuery>),
    response::Ok<Body>,
    (),
    Sso,
> = Endpoint::get("getSsoStart", "/auth/sso/:provider/start")
    .annotate(OpenAPI::Summary("Start SSO sign-in"));

/// `POST /auth/sso/{provider}/acs`.
pub const POST_SSO_ACS: Endpoint<(Path<SsoProviderPath>, Body), response::Ok<Body>, (), Sso> =
    Endpoint::post("postSsoAcs", "/auth/sso/:provider/acs")
        .annotate(OpenAPI::Summary("SAML assertion consumer service"));

/// `GET /auth/sso/{provider}/callback`.
pub const GET_SSO_CALLBACK: Endpoint<
    (Path<SsoProviderPath>, Query<SsoCallbackQuery>),
    response::Ok<Body>,
    (),
    Sso,
> = Endpoint::get("getSsoCallback", "/auth/sso/:provider/callback")
    .annotate(OpenAPI::Summary("OIDC authorization callback"));
