//! The Mattrax HTTP API: endpoint definitions, request/response bodies and errors.
//!
//! Every endpoint constant is shared by the server handlers, the OpenAPI
//! document and the typed CLI client.

// Endpoint declarations spell out their full request, response and middleware types.
#![allow(clippy::type_complexity)]

use std::collections::BTreeMap;

use mttx_config_schema::{ResolvedConfig, SsoProtocol};
use mttx_domain::{
    Account, Actor, Deployment, DeploymentDetail, DeploymentVersion, DownloadTarget, Email,
    FileInfo, LoginId, OAuthClientSource, PartUpload, SecretInfo, SecretName, SecretVersionInfo,
    Sha256, Tenant, TenantId, Timestamp, TokenInfo, UploadTarget,
};
use ruse::{
    Body, Bytes, Endpoint, GroupDef, HttpStatus, Input, Json, Response, StatusCode, With, response,
};
use ruse_openapi::OpenAPI;
use serde::{Deserialize, Serialize};
use specta::Type;

pub mod access;
pub use access::*;

/// Build an endpoint with its OpenAPI summary, description and success response description.
const fn described<In, S, B, H, Err, G>(
    endpoint: Endpoint<In, Response<S, B, H>, Err, G>,
    summary: &'static str,
    description: &'static str,
    response: &'static str,
) -> Endpoint<In, Response<S, B, H>, Err, G>
where
    In: ruse::InputType,
    Response<S, B, H>: ruse::ResponseSet,
    Err: ruse::ResponseSet,
    G: ruse::Stack,
{
    endpoint
        .annotate(OpenAPI::Summary(summary))
        .annotate(OpenAPI::Description(description))
        .responses(Response::new().annotate(OpenAPI::Description(response)))
}

type OkRoute<In, T, G> = Endpoint<In, response::Ok<T>, (), G>;
type CreatedRoute<In, T, G> = Endpoint<In, response::Created<T>, (), G>;
type AcceptedRoute<In, T, G> = Endpoint<In, response::Accepted<T>, (), G>;
type NoContentRoute<In, G> = Endpoint<In, response::NoContent<()>, (), G>;

pub use mttx_domain::Issue;

/// An error response in the RFC 9457 problem details format.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Problem {
    /// URI that identifies the problem type.
    #[serde(rename = "type")]
    pub problem_type: String,
    /// Short human-readable summary of the HTTP status.
    pub title: String,
    pub status: u16,
    /// Human-readable explanation of this occurrence.
    pub detail: String,
    /// Stable machine-readable error code for clients to match on.
    pub code: String,
    /// Problems with individual fields, or warnings that must be acknowledged. Present on `422` responses and on approval conflicts.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub issues: Option<Vec<Issue>>,
    /// Attempts left after a wrong sign-in code.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub attempts_left: Option<u8>,
}

impl Problem {
    /// Build a problem with the standard type URI from its status and code.
    pub fn new(status: StatusCode, code: impl Into<String>, detail: impl Into<String>) -> Self {
        let code = code.into();
        Self {
            problem_type: format!("about:blank#{}", code),
            title: status.canonical_reason().unwrap_or("Error").to_owned(),
            status: status.as_u16(),
            detail: detail.into(),
            code,
            issues: None,
            attempts_left: None,
        }
    }

    pub fn with_issues(mut self, issues: Vec<Issue>) -> Self {
        self.issues = Some(issues);
        self
    }

    pub fn with_attempts_left(mut self, attempts_left: u8) -> Self {
        self.attempts_left = Some(attempts_left);
        self
    }
}

impl HttpStatus for Problem {
    const STATUS: StatusCode = StatusCode::BAD_REQUEST;
}

macro_rules! public_group {
    ($(#[$meta:meta])* $name:ident, $id:literal, $api:ty) => {
        $(#[$meta])*
        #[derive(Debug)]
        pub struct $name;
        impl GroupDef for $name {
            const ID: &'static str = $id;
            const TOP_LEVEL: bool = true;
            type Api = $api;
            type Middleware = ();
        }
    };
}

public_group!(System, "System", V1);

public_group!(Tenants, "Tenants", V1);

public_group!(Files, "Files", V1);

public_group!(Deployments, "Deployments", V1);

public_group!(Secrets, "Secrets", V1);

/// The state of one server dependency.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum HealthStatus {
    /// The dependency is reachable.
    Ok,
    /// The dependency could not be reached.
    Unavailable,
}

/// Who may create tenants on this server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum Registration {
    /// Nobody may create tenants.
    Disabled,
    /// Only callers with the server admin token may create tenants.
    Admin,
    /// Any signed-in account may create tenants.
    Open,
}

/// Whether accounts can sign in with an emailed code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum LoginMode {
    /// Accounts can sign in with a code sent by email.
    Email,
    /// The server cannot send email, so emailed sign-in codes are unavailable.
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

/// The server's version and the state of its dependencies.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Health {
    pub version: Version,
    pub storage: HealthStatus,
    /// State of the metadata database.
    pub depot: HealthStatus,
    /// Who may create tenants.
    pub registration: Registration,
    /// Whether emailed sign-in codes are available.
    pub login: LoginMode,
    /// Why the server is unhealthy. Absent when healthy.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub error: Option<String>,
}

/// An unhealthy [`Health`] report, sent with `503 Service Unavailable`.
///
/// Ruse identifies a response by its body type, so this transparent wrapper
/// lets the endpoint declare the same JSON body for both `200` and `503`.
#[derive(Debug, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct HealthUnavailable(pub Health);

impl HttpStatus for HealthUnavailable {
    const STATUS: StatusCode = StatusCode::SERVICE_UNAVAILABLE;
}

pub const GET_HEALTH: Endpoint<
    Input,
    response::Ok<Health>,
    response::Of<HealthUnavailable>,
    With<System, (Public,)>,
> = Endpoint::get("getHealth", "/health")
    .annotate(OpenAPI::Summary("Check server health"))
    .annotate(OpenAPI::Description(
        "Reports the server version, whether file storage and the metadata database are reachable, and how tenants are created and accounts sign in. Does not require authentication.",
    ))
    .responses(Response::new().annotate(OpenAPI::Description(
        "The server and its dependencies are healthy.",
    )))
    .errors(Response::new().annotate(OpenAPI::Description(
        "A dependency is unavailable.",
    )));

/// Request for a sign-in code.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct StartLoginRequest {
    /// Email address to send the code to.
    pub email: Email,
}

/// A started sign-in. The response is the same whether or not the email address has an account.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct StartLoginResponse {
    /// Identifier to send back with the code.
    pub login_id: LoginId,
    /// When the code stops working.
    pub expires_at: Timestamp,
}

public_group!(Me, "Account", V1);

/// The signed-in account and the token used for the request.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct MeInfo {
    pub account: Account,
    pub token: TokenInfo,
    pub scopes: Vec<String>,
    /// OAuth client the token was issued to, if any.
    pub client_id: Option<String>,
}

pub const GET_ME: OkRoute<Input, MeInfo, With<Me, (AccountScope<AccountRead>,)>> = described(
    Endpoint::get("getMe", "/me"),
    "Get the current account",
    "Returns the signed-in account, the access token used for the request and the scopes it grants.",
    "The signed-in account and token.",
);

/// Path addressing one tenant.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TenantPath {
    pub tenant: TenantId,
}

/// Filters for listing tenants.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct ListTenantsQuery {
    /// Include deleted tenants that can still be restored. Defaults to `false`.
    pub include_deleted: Option<bool>,
}

/// The tenants the caller can access.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TenantList {
    pub items: Vec<Tenant>,
}

/// Request to create a tenant.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateTenantRequest {
    /// Display name for the tenant.
    pub name: String,
    /// Email of the tenant's first account. Required when using the server admin token. Otherwise the caller becomes the owner.
    pub owner_email: Option<Email>,
}

/// OAuth tokens issued to a tenant's owner.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct OAuthTokenGrant {
    /// Short-lived access token for the API.
    pub access_token: String,
    /// Always `Bearer`.
    pub token_type: String,
    /// Seconds until the access token expires.
    pub expires_in: u64,
    /// Token for getting a new access token when this one expires.
    pub refresh_token: Option<String>,
    /// Space-separated OAuth scopes granted to the access token.
    pub scope: String,
}

/// A newly created tenant.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateTenantResponse {
    pub tenant: Tenant,
    /// Tokens for the owner. Only returned when the tenant was created with the server admin token.
    pub owner_grant: Option<OAuthTokenGrant>,
}

pub const LIST_TENANTS: OkRoute<
    Input<(), ListTenantsQuery>,
    TenantList,
    With<Tenants, (AccountScope<TenantsRead>,)>,
> = described(
    Endpoint::get("listTenants", "/tenants"),
    "List tenants",
    "Lists the tenants the signed-in account can administer. Deleted tenants are left out unless `include_deleted` is set.",
    "The tenants.",
);

pub const CREATE_TENANT: CreatedRoute<
    Input<(), (), (), Json<CreateTenantRequest>>,
    CreateTenantResponse,
    With<Tenants, (AdminOrScope<TenantsWrite>,)>,
> = described(
    Endpoint::post("createTenant", "/tenants"),
    "Create a tenant",
    "Creates an empty tenant. With the server admin token, `owner_email` is required and the response includes OAuth tokens for the owner. With an account token, the caller becomes the owner. Which callers may create tenants depends on the server's registration setting.",
    "The new tenant.",
);

pub const GET_TENANT: OkRoute<
    Input<TenantPath>,
    Tenant,
    With<Tenants, (TenantScope<TenantsRead>,)>,
> = described(
    Endpoint::get("getTenant", "/tenants/:tenant"),
    "Get a tenant",
    "Returns one tenant.",
    "The tenant.",
);

pub const DELETE_TENANT: OkRoute<
    Input<TenantPath>,
    Tenant,
    With<Tenants, (TenantScope<TenantsWrite>,)>,
> = described(
    Endpoint::delete("deleteTenant", "/tenants/:tenant"),
    "Delete a tenant",
    "Marks a tenant as deleted. It can be restored until `restore_by`, after which it is removed permanently.",
    "The deleted tenant.",
);

pub const RESTORE_TENANT: OkRoute<
    Input<TenantPath>,
    Tenant,
    With<Tenants, (AccountScope<TenantsWrite>,)>,
> = described(
    Endpoint::post("restoreTenant", "/tenants/:tenant/restore"),
    "Restore a tenant",
    "Restores a deleted tenant before its `restore_by` time.",
    "The restored tenant.",
);

/// A file the client wants to upload.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct FileUploadSpec {
    pub sha256: Sha256,
    /// Size of the file in bytes.
    pub size: u64,
}

/// Files the client wants to upload.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateFileUploadsRequest {
    /// The files, identified by content hash.
    pub files: Vec<FileUploadSpec>,
}

/// Where to upload the files the server does not have yet.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateFileUploadsResponse {
    /// One target per missing file. Files the server already has are left out.
    pub uploads: Vec<UploadTarget>,
}

/// Path addressing one multipart upload.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct UploadPath {
    pub tenant: TenantId,
    pub upload_id: String,
}

/// Parts of a multipart upload that need upload URLs.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateFileUploadPartsRequest {
    /// Part numbers, starting at 1.
    pub parts: Vec<u32>,
}

/// Upload URLs for parts of a multipart upload.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateFileUploadPartsResponse {
    /// One presigned request per part.
    pub parts: Vec<PartUpload>,
}

/// A part that finished uploading.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct UploadedPartInput {
    /// The part number, starting at 1.
    pub part_number: u32,
    /// The `ETag` header returned when the part was uploaded.
    pub etag: String,
}

/// The uploaded parts of a multipart upload.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CompleteFileUploadRequest {
    /// Every part, in any order.
    pub parts: Vec<UploadedPartInput>,
}

/// Files the client wants to download.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateFileDownloadsRequest {
    pub sha256: Vec<Sha256>,
}

/// Where to download the requested files.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateFileDownloadsResponse {
    /// One presigned URL per file.
    pub downloads: Vec<DownloadTarget>,
}

/// Path addressing a signed blob URL.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct BlobPath {
    /// Signed token from an upload or download target.
    pub token: String,
}

pub const CREATE_FILE_UPLOADS: OkRoute<
    Input<TenantPath, (), (), Json<CreateFileUploadsRequest>>,
    CreateFileUploadsResponse,
    With<Files, (TenantScope<DeploymentsWrite>,)>,
> = described(
    Endpoint::post("createFileUploads", "/tenants/:tenant/files/uploads"),
    "Start file uploads",
    "Checks which of the given files the server already has and returns an upload target for each missing one. Small files get a single presigned URL. Large files get a multipart upload.",
    "Upload targets for the missing files.",
);

pub const CREATE_FILE_UPLOAD_PARTS: OkRoute<
    Input<UploadPath, (), (), Json<CreateFileUploadPartsRequest>>,
    CreateFileUploadPartsResponse,
    With<Files, (TenantScope<DeploymentsWrite>,)>,
> = described(
    Endpoint::post(
        "createFileUploadParts",
        "/tenants/:tenant/files/uploads/:upload_id/parts",
    ),
    "Get multipart upload URLs",
    "Returns presigned URLs for parts of a multipart upload. Call again to replace URLs that have expired.",
    "Upload URLs for the parts.",
);

pub const COMPLETE_FILE_UPLOAD: OkRoute<
    Input<UploadPath, (), (), Json<CompleteFileUploadRequest>>,
    FileInfo,
    With<Files, (TenantScope<DeploymentsWrite>,)>,
> = described(
    Endpoint::post(
        "completeFileUpload",
        "/tenants/:tenant/files/uploads/:upload_id/complete",
    ),
    "Complete a multipart upload",
    "Assembles the uploaded parts into the file and checks its hash and size.",
    "The stored file.",
);

pub const ABORT_FILE_UPLOAD: NoContentRoute<
    Input<UploadPath>,
    With<Files, (TenantScope<DeploymentsWrite>,)>,
> = described(
    Endpoint::delete(
        "abortFileUpload",
        "/tenants/:tenant/files/uploads/:upload_id",
    ),
    "Abort a multipart upload",
    "Cancels a multipart upload and discards any parts already uploaded.",
    "The upload was aborted.",
);

pub const CREATE_FILE_DOWNLOADS: OkRoute<
    Input<TenantPath, (), (), Json<CreateFileDownloadsRequest>>,
    CreateFileDownloadsResponse,
    With<Files, (TenantScope<DeploymentsRead>,)>,
> = described(
    Endpoint::post("createFileDownloads", "/tenants/:tenant/files/downloads"),
    "Get file download URLs",
    "Returns a presigned download URL for each requested file.",
    "Download URLs for the files.",
);

pub const UPLOAD_BLOB: NoContentRoute<Input<BlobPath, (), (), Body>, With<Files, (Public,)>> =
    described(
        Endpoint::put("uploadBlob", "/blobs/:token").annotate(OpenAPI::Exclude(true)),
        "Upload a file to a signed URL",
        "Receives a file or part uploaded to a presigned URL. Only used when the server stores files on its local filesystem. The token in the path authorises the request.",
        "The file was stored.",
    );

pub const DOWNLOAD_BLOB: OkRoute<Input<BlobPath>, Bytes<Vec<u8>>, With<Files, (Public,)>> =
    described(
        Endpoint::get("downloadBlob", "/blobs/:token").annotate(OpenAPI::Exclude(true)),
        "Download a file from a signed URL",
        "Serves a file from a presigned URL. Only used when the server stores files on its local filesystem. The token in the path authorises the request.",
        "The file's contents.",
    );

/// HTTP headers to send with a presigned request.
pub type Headers = BTreeMap<String, String>;

/// Request to create a deployment.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateDeploymentRequest {
    /// The tenant's resolved configuration. Every file it references must already be uploaded.
    pub config: ResolvedConfig,
    /// Note describing the change, such as a commit message.
    pub message: Option<String>,
}

/// Path addressing one deployment.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct DeploymentPath {
    pub tenant: TenantId,
    pub version: DeploymentVersion,
}

/// Paging for listing deployments.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct ListDeploymentsQuery {
    /// Maximum number of deployments to return, from 1 to 100. Defaults to 20.
    pub limit: Option<u32>,
    /// The `next_cursor` from the previous page.
    pub cursor: Option<DeploymentVersion>,
}

/// A page of deployments, newest first.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct DeploymentList {
    pub items: Vec<Deployment>,
    /// Version of the deployment currently rolled out to devices.
    pub active: Option<DeploymentVersion>,
    /// Cursor for the next page. Absent on the last page.
    pub next_cursor: Option<DeploymentVersion>,
}

/// Request to approve a deployment.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct ApproveDeploymentRequest {
    /// Approve even if the deployment has warnings, such as a stale base. Defaults to `false`.
    pub force: Option<bool>,
}

pub const CREATE_DEPLOYMENT: CreatedRoute<
    Input<TenantPath, (), (), Json<CreateDeploymentRequest>>,
    Deployment,
    With<Deployments, (TenantScope<DeploymentsWrite>,)>,
> = described(
    Endpoint::post("createDeployment", "/tenants/:tenant/deployments"),
    "Create a deployment",
    "Validates the configuration and stores it as a new pending deployment, together with the tenant's current secrets and the files it references. Risky changes are recorded as warnings on the deployment rather than rejected. The deployment must be approved and promoted before it reaches devices.",
    "The new pending deployment.",
);

pub const LIST_DEPLOYMENTS: OkRoute<
    Input<TenantPath, ListDeploymentsQuery>,
    DeploymentList,
    With<Deployments, (TenantScope<DeploymentsRead>,)>,
> = described(
    Endpoint::get("listDeployments", "/tenants/:tenant/deployments"),
    "List deployments",
    "Lists the tenant's deployments, newest first.",
    "A page of deployments.",
);

pub const GET_DEPLOYMENT: OkRoute<
    Input<DeploymentPath>,
    DeploymentDetail,
    With<Deployments, (TenantScope<DeploymentsRead>,)>,
> = described(
    Endpoint::get("getDeployment", "/tenants/:tenant/deployments/:version"),
    "Get a deployment",
    "Returns one deployment, including the names of its secrets and the files it references.",
    "The deployment.",
);

pub const GET_DEPLOYMENT_CONFIG: OkRoute<
    Input<DeploymentPath>,
    ResolvedConfig,
    With<Deployments, (TenantScope<DeploymentsRead>,)>,
> = described(
    Endpoint::get(
        "getDeploymentConfig",
        "/tenants/:tenant/deployments/:version/config",
    ),
    "Get a deployment's configuration",
    "Returns the resolved configuration stored in a deployment.",
    "The resolved configuration.",
);

pub const APPROVE_DEPLOYMENT: OkRoute<
    Input<DeploymentPath, (), (), Json<ApproveDeploymentRequest>>,
    Deployment,
    With<Deployments, (TenantScope<DeploymentsApprove>,)>,
> = described(
    Endpoint::post(
        "approveDeployment",
        "/tenants/:tenant/deployments/:version/approve",
    ),
    "Approve a deployment",
    "Approves a pending deployment so it can be promoted. Fails if the deployment has warnings, such as a stale base, unless `force` is set to acknowledge them.",
    "The approved deployment.",
);

pub const PROMOTE_DEPLOYMENT: OkRoute<
    Input<DeploymentPath>,
    Deployment,
    With<Deployments, (TenantScope<DeploymentsPromote>,)>,
> = described(
    Endpoint::post(
        "promoteDeployment",
        "/tenants/:tenant/deployments/:version/promote",
    ),
    "Promote a deployment",
    "Makes an approved deployment the active one, so it rolls out to devices. Promoting an earlier deployment rolls back to it.",
    "The promoted deployment.",
);

/// Path addressing one secret.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SecretPath {
    pub tenant: TenantId,
    pub name: SecretName,
}

/// Filters for listing secrets.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct ListSecretsQuery {
    /// Include soft-deleted secrets. Defaults to `false`.
    pub include_deleted: Option<bool>,
}

/// The tenant's secrets. Values are never returned.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SecretList {
    pub items: Vec<SecretInfo>,
}

/// The value to store in a secret.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct PutSecretRequest {
    /// The secret value. It is encrypted at rest and cannot be read back.
    pub value: String,
}

pub const LIST_SECRETS: OkRoute<
    Input<TenantPath, ListSecretsQuery>,
    SecretList,
    With<Secrets, (TenantScope<SecretsRead>,)>,
> = described(
    Endpoint::get("listSecrets", "/tenants/:tenant/secrets"),
    "List secrets",
    "Lists the tenant's secrets and their latest versions. Soft-deleted secrets are left out unless `include_deleted` is set. Values are never returned.",
    "The secrets.",
);

pub const PUT_SECRET: CreatedRoute<
    Input<SecretPath, (), (), Json<PutSecretRequest>>,
    SecretVersionInfo,
    With<Secrets, (TenantScope<SecretsWrite>,)>,
> = described(
    Endpoint::put("putSecret", "/tenants/:tenant/secrets/:name"),
    "Create a secret version",
    "Appends a new immutable version to a secret. Existing deployments keep using the versions they reference. The response identifies the new version to reference in configuration.",
    "The new secret version.",
);

pub const DELETE_SECRET: NoContentRoute<
    Input<SecretPath>,
    With<Secrets, (TenantScope<SecretsWrite>,)>,
> = described(
    Endpoint::delete("deleteSecret", "/tenants/:tenant/secrets/:name"),
    "Delete a secret",
    "Soft-deletes a secret so new deployments cannot reference it. Versions that existing deployments reference are kept until no deployment uses them.",
    "The secret was deleted.",
);

public_group!(Devices, "Devices", V1);

public_group!(Enrollment, "Enrollment", V1);

/// The platform a device runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DevicePlatform {
    Android,
    Apple,
}

/// How an Android device is managed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DeviceMode {
    /// Mattrax manages the whole device.
    DeviceOwner,
    /// Mattrax manages a work profile on a personal device.
    WorkProfile,
}

/// Where a device is in its management lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DeviceStatus {
    /// The device is still enrolling.
    Enrolling,
    /// The device is managed.
    Enrolled,
    /// An unenroll has been requested and the device has not finished it.
    Unenrolling,
    /// The device confirmed it is no longer managed.
    Unenrolled,
    /// The device stopped being managed, but never confirmed the unenroll.
    UnenrollUnconfirmed,
    /// The device's access was revoked.
    Revoked,
}

/// The kind of action requested on a device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DeviceActionType {
    /// Ask the device to check in now.
    Sync,
    /// Restart the device.
    Restart,
    /// Shut the device down.
    Shutdown,
    /// Lock the device.
    Lock {
        /// Message shown on the lock screen.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        /// Phone number shown on the lock screen.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        phone_number: Option<String>,
    },
    /// Factory reset the device.
    Wipe,
    /// Unenroll the device from management.
    Unenroll,
    /// Clear the device passcode.
    ClearPasscode,
    /// Enable lost mode on a supervised iOS or iPadOS device.
    EnableLostMode {
        /// Message shown on the device.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
        /// Phone number shown on the device.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        phone_number: Option<String>,
        /// Footnote shown on the device.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        footnote: Option<String>,
    },
    /// Disable lost mode.
    DisableLostMode,
    /// Play a sound on a device in lost mode.
    PlayLostModeSound,
}

/// The name of a device action, without parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DeviceActionKind {
    Sync,
    Restart,
    Shutdown,
    Lock,
    Wipe,
    Unenroll,
    ClearPasscode,
    EnableLostMode,
    DisableLostMode,
    PlayLostModeSound,
}

impl DeviceActionType {
    /// The action's name without its parameters.
    pub fn kind(&self) -> DeviceActionKind {
        match self {
            Self::Sync => DeviceActionKind::Sync,
            Self::Restart => DeviceActionKind::Restart,
            Self::Shutdown => DeviceActionKind::Shutdown,
            Self::Lock { .. } => DeviceActionKind::Lock,
            Self::Wipe => DeviceActionKind::Wipe,
            Self::Unenroll => DeviceActionKind::Unenroll,
            Self::ClearPasscode => DeviceActionKind::ClearPasscode,
            Self::EnableLostMode { .. } => DeviceActionKind::EnableLostMode,
            Self::DisableLostMode => DeviceActionKind::DisableLostMode,
            Self::PlayLostModeSound => DeviceActionKind::PlayLostModeSound,
        }
    }
}

impl DeviceActionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sync => "sync",
            Self::Restart => "restart",
            Self::Shutdown => "shutdown",
            Self::Lock => "lock",
            Self::Wipe => "wipe",
            Self::Unenroll => "unenroll",
            Self::ClearPasscode => "clear_passcode",
            Self::EnableLostMode => "enable_lost_mode",
            Self::DisableLostMode => "disable_lost_mode",
            Self::PlayLostModeSound => "play_lost_mode_sound",
        }
    }
}

/// A server-initiated action on a device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceAction {
    pub id: String,
    #[serde(flatten)]
    pub action_type: DeviceActionType,
    pub requested_at: Option<Timestamp>,
    pub requested_by: Actor,
    pub delivered_at: Option<Timestamp>,
    pub acknowledged_at: Option<Timestamp>,
    pub completed_at: Option<Timestamp>,
    pub cancelled_at: Option<Timestamp>,
    pub failed_at: Option<Timestamp>,
    pub error: Option<String>,
    /// Device PIN for macOS lock and wipe actions. Only returned when creating or fetching an action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
}

/// The state of one declaration on a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DeclarationState {
    /// The declaration exists on the device but is not active.
    Inactive,
    /// The declaration is active on the device.
    Active,
    /// The device applied the declaration.
    Applied,
    /// The device failed to apply the declaration.
    Failed,
    /// The device does not support the declaration.
    Unsupported,
    /// The declaration was released by the device.
    Released,
}

/// The state of one declaration on a device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeclarationReport {
    pub id: String,
    /// Hash of the declaration's content that the device reported against.
    pub token: String,
    pub state: DeclarationState,
    /// Why the declaration failed or is unsupported.
    #[serde(default)]
    pub error: Option<String>,
}

/// A device's management state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceSummary {
    pub id: String,
    pub platform: DevicePlatform,
    /// How an Android device is managed. Absent for Apple devices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<DeviceMode>,
    /// Where the device is in its management lifecycle.
    pub state: DeviceStatus,
    pub enrolled_at: Timestamp,
    pub last_check_in_at: Option<Timestamp>,
    /// Manifest token the device reported on its last sync.
    pub manifest_token: Option<Sha256>,
    /// Manifest token of the active deployment. Absent when it has no Android policies.
    pub desired_manifest_token: Option<Sha256>,
    /// Whether the device has applied the active deployment. True when its manifest token matches and no declaration failed or is unsupported.
    pub converged: bool,
    /// Actions requested for the device, including completed and cancelled ones.
    pub actions: Vec<DeviceAction>,
    /// The most recent error the device reported.
    pub last_error: Option<String>,
    /// Display name. Absent when the device has not reported a name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// The certificate a device uses to authenticate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceCertificateInfo {
    pub certificate_id: String,
    pub serial: String,
    pub issued_at: Timestamp,
    pub expires_at: Timestamp,
    pub revoked_at: Option<Timestamp>,
    /// When the certificate was replaced by a renewed one.
    pub retired_at: Option<Timestamp>,
    /// Identifier of a renewed certificate the device has not started using yet.
    pub pending_certificate_id: Option<String>,
}

/// Everything about one device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceDetail {
    #[serde(flatten)]
    pub summary: DeviceSummary,
    /// Facts the device reported about itself.
    pub facts: DeviceFactsReport,
    pub declarations: Vec<DeclarationReport>,
    pub certificate: Option<DeviceCertificateInfo>,
    /// Account that approved the enrollment.
    pub approved_by: Option<Email>,
    /// Actions this device currently supports.
    pub available_actions: Vec<DeviceActionKind>,
}

/// Facts a device reported about itself. Shown for information only and never trusted for authorisation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceFactsReport {
    /// The device name, when reported.
    #[serde(default)]
    pub name: Option<String>,
    /// The operating system family, such as `android`, `ios` or `macos`.
    #[serde(default)]
    pub os: Option<String>,
    /// The operating system version, such as `15` or `18.1`.
    #[serde(default)]
    pub os_version: Option<String>,
    /// The Android API level.
    #[serde(default)]
    pub sdk_int: Option<u32>,
    /// The management mode the device reported.
    #[serde(default)]
    pub management_mode: Option<String>,
    /// Management features the device supports.
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub serial_number: Option<String>,
    /// Apple device UDID.
    #[serde(default)]
    pub udid: Option<String>,
    /// Whether an Apple device is supervised, when reported.
    #[serde(default)]
    pub supervised: Option<bool>,
}

/// Filters and paging for listing devices.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct ListDevicesQuery {
    /// Only return devices on this platform.
    pub platform: Option<DevicePlatform>,
    /// Only return devices managed in this mode.
    pub mode: Option<DeviceMode>,
    /// Only return devices in this state.
    pub state: Option<DeviceStatus>,
    /// Only return devices whose identifier or reported facts contain this text, ignoring case.
    pub search: Option<String>,
    /// Maximum number of devices to return, from 1 to 100. Defaults to 20.
    pub limit: Option<u32>,
    /// The `next_cursor` from the previous page.
    pub cursor: Option<String>,
}

/// A page of devices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceList {
    pub items: Vec<DeviceSummary>,
    /// Cursor for the next page. Absent on the last page.
    pub next_cursor: Option<String>,
}

/// Path addressing one device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DevicePath {
    pub tenant: TenantId,
    pub device: String,
}

/// Path addressing one device action.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceActionPath {
    pub tenant: TenantId,
    pub device: String,
    pub action: String,
}

/// Request to create an enrollment token or link.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateEnrollmentRequest {
    pub platform: DevicePlatform,
    /// How long the token or link is valid, rounded down to whole minutes and limited to 1 minute to 24 hours. Defaults to the platform's setting.
    #[serde(default)]
    pub expires_in_seconds: Option<u32>,
}

/// A new enrollment token or link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct EnrollmentCreated {
    pub platform: DevicePlatform,
    /// The enrollment token. It is only returned once.
    pub token: String,
    /// When the token stops working.
    pub expires_at: Timestamp,
    /// The enrollment link to give to the device or person.
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub android: Option<AndroidEnrollmentDetails>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apple: Option<AppleEnrollmentDetails>,
}

/// Android enrollment details beyond the common response fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AndroidEnrollmentDetails {
    pub mode: DeviceMode,
    /// URL of the server the device enrolls with.
    pub server_url: String,
    /// SPKI pin of the server's management encryption key.
    pub key_pin: String,
    /// The server URL, key pin, token and mode as key-value pairs, for zero-touch and managed Google Play provisioning.
    pub provisioning_extras: BTreeMap<String, String>,
}

/// Apple enrollment details beyond the common response fields.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AppleEnrollmentDetails {
    /// URL that serves the enrollment profile.
    pub profile_url: String,
    pub code_required: bool,
    /// Maximum number of enrolled devices. Unlimited when absent.
    pub max_devices: Option<u32>,
}

pub const LIST_DEVICES: OkRoute<
    Input<TenantPath, ListDevicesQuery>,
    DeviceList,
    With<Devices, (TenantScope<DevicesRead>,)>,
> = described(
    Endpoint::get("listDevices", "/tenants/:tenant/devices"),
    "List devices",
    "Lists the tenant's managed devices, optionally filtered by mode, state or search text.",
    "A page of devices.",
);

pub const GET_DEVICE: OkRoute<
    Input<DevicePath>,
    DeviceDetail,
    With<Devices, (TenantScope<DevicesRead>,)>,
> = described(
    Endpoint::get("getDevice", "/tenants/:tenant/devices/:device"),
    "Get a device",
    "Returns a device's management state, reported facts, declaration states and certificate.",
    "The device.",
);

pub const CREATE_DEVICE_ACTION: CreatedRoute<
    Input<DevicePath, (), (), Json<DeviceActionType>>,
    DeviceAction,
    With<Devices, (TenantScope<DevicesManage>,)>,
> = described(
    Endpoint::post(
        "createDeviceAction",
        "/tenants/:tenant/devices/:device/actions",
    ),
    "Create a device action",
    "Queues an action for the device's next check-in. The device must support the action and have no other pending action of the same type.",
    "The created action.",
);

pub const GET_DEVICE_ACTION: OkRoute<
    Input<DeviceActionPath>,
    DeviceAction,
    With<Devices, (TenantScope<DevicesManage>,)>,
> = described(
    Endpoint::get(
        "getDeviceAction",
        "/tenants/:tenant/devices/:device/actions/:action",
    ),
    "Get a device action",
    "Returns one device action. For macOS lock and wipe actions the response includes the device's PIN.",
    "The device action.",
);

pub const CANCEL_DEVICE_ACTION: OkRoute<
    Input<DeviceActionPath>,
    DeviceAction,
    With<Devices, (TenantScope<DevicesManage>,)>,
> = described(
    Endpoint::delete(
        "cancelDeviceAction",
        "/tenants/:tenant/devices/:device/actions/:action",
    ),
    "Cancel a device action",
    "Cancels a queued action before it is delivered to the device.",
    "The cancelled action.",
);

pub const DELETE_DEVICE: NoContentRoute<
    Input<DevicePath>,
    With<Devices, (TenantScope<DevicesManage>,)>,
> = described(
    Endpoint::delete("deleteDevice", "/tenants/:tenant/devices/:device"),
    "Remove a device",
    "Deletes a device record that is no longer managed, along with its actions, certificates and platform data.",
    "The device was removed.",
);

pub const CREATE_ENROLLMENT: CreatedRoute<
    Input<TenantPath, (), (), Json<CreateEnrollmentRequest>>,
    EnrollmentCreated,
    With<Enrollment, (TenantScope<EnrollmentsCreate>,)>,
> = described(
    Endpoint::post("createEnrollment", "/tenants/:tenant/enrollments"),
    "Create an enrollment token or link",
    "Creates a single-use enrollment token or link for the requested platform. The platform's enrollment settings come from the active deployment's configuration. The token is only returned once.",
    "The enrollment token, link and platform-specific details.",
);

public_group!(OAuth, "OAuth", ());

/// Parameters of an OAuth authorization request.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct OAuthAuthorizeQuery {
    /// Must be `code`.
    pub response_type: Option<String>,
    /// The client's identifier.
    pub client_id: Option<String>,
    /// Where to send the browser after the request is approved or denied. Must match one of the client's registered redirect URIs.
    pub redirect_uri: Option<String>,
    /// Space-separated scopes the client is asking for.
    pub scope: Option<String>,
    /// Opaque value returned unchanged to the redirect URI.
    pub state: Option<String>,
    /// PKCE code challenge.
    pub code_challenge: Option<String>,
    /// Must be `S256`.
    pub code_challenge_method: Option<String>,
    /// Email address to suggest on the sign-in screen.
    pub login_hint: Option<String>,
    /// OpenID Connect `prompt` value: `none`, `login`, `consent` or `select_account`.
    pub prompt: Option<String>,
}

pub const GET_OAUTH_AUTHORIZATION_SERVER_METADATA: OkRoute<Input, Body, With<OAuth, (Public,)>> =
    described(
        Endpoint::get(
            "getOAuthAuthorizationServerMetadata",
            "/.well-known/oauth-authorization-server",
        ),
        "Get authorization server metadata",
        "Returns the OAuth 2.0 authorization server metadata defined by RFC 8414.",
        "The authorization server metadata.",
    );

pub const GET_OAUTH_PROTECTED_RESOURCE_METADATA: OkRoute<Input, Body, With<OAuth, (Public,)>> =
    described(
        Endpoint::get(
            "getOAuthProtectedResourceMetadata",
            "/.well-known/oauth-protected-resource",
        ),
        "Get protected resource metadata",
        "Returns the OAuth 2.0 protected resource metadata defined by RFC 9728, which points clients at the authorization server.",
        "The protected resource metadata.",
    );

pub const GET_OAUTH_AUTHORIZE: OkRoute<
    Input<(), OAuthAuthorizeQuery>,
    Body,
    With<OAuth, (Public,)>,
> = described(
    Endpoint::get("oauthAuthorize", "/oauth/authorize"),
    "Start authorization",
    "Starts an OAuth authorization code request with PKCE. The browser is sent to the sign-in and consent screens, then back to the client's redirect URI.",
    "The sign-in or consent screen, or a redirect.",
);

pub const POST_OAUTH_TOKEN: OkRoute<Input<(), (), (), Body>, Body, With<OAuth, (Public,)>> =
    described(
        Endpoint::post("oauthToken", "/oauth/token"),
        "Get tokens",
        "Exchanges an authorization code, device code or refresh token for an access token. Takes a form-encoded body as defined by RFC 6749.",
        "The issued tokens.",
    );

pub const POST_OAUTH_REVOKE: OkRoute<Input<(), (), (), Body>, Body, With<OAuth, (Public,)>> =
    described(
        Endpoint::post("oauthRevoke", "/oauth/revoke"),
        "Revoke a token",
        "Revokes an access or refresh token, as defined by RFC 7009.",
        "The token was revoked, or was not valid.",
    );

pub const POST_OAUTH_DEVICE_AUTHORIZATION: OkRoute<
    Input<(), (), (), Body>,
    Body,
    With<OAuth, (Public,)>,
> = described(
    Endpoint::post("oauthDeviceAuthorization", "/oauth/device_authorization"),
    "Start device authorization",
    "Starts the OAuth device authorization grant defined by RFC 8628, for clients such as the CLI that cannot open a browser themselves. Returns a code for the person to enter in a browser.",
    "The device code, user code and verification URL.",
);

pub const POST_OAUTH_REGISTER: OkRoute<Input<(), (), (), Body>, Body, With<OAuth, (Public,)>> =
    described(
        Endpoint::post("oauthRegister", "/oauth/register"),
        "Register a client",
        "Registers a public OAuth client using dynamic client registration, as defined by RFC 7591.",
        "The registered client.",
    );

public_group!(AuthUi, "Sign-in", ());

/// The browser's sign-in session.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct BrowserSessionInfo {
    /// The signed-in account. Absent when signed out.
    pub account: Option<Account>,
    /// When the session expires. Absent when signed out.
    pub expires_at: Option<Timestamp>,
    /// Token to send in the `X-CSRF-Token` header on requests that change state.
    pub csrf_token: String,
}

/// A sign-in code to verify.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct EmailVerifyRequest {
    /// The `login_id` returned when the code was sent.
    pub login_id: LoginId,
    /// The code from the email.
    pub code: String,
}

/// What a passkey ceremony is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum PasskeyMode {
    /// Sign in with an existing passkey.
    Login,
    /// Add a passkey to the signed-in account.
    Register,
}

/// Request to start a passkey ceremony.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct PasskeyOptionsRequest {
    /// Whether to sign in or add a passkey.
    pub mode: PasskeyMode,
    /// Email address to sign in as. Lets the browser offer that account's passkeys.
    pub email: Option<Email>,
}

/// Path addressing one authorization request.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct AuthRequestPath {
    pub id: String,
}

/// Whether to approve or deny a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum AuthDecision {
    /// Approve the request.
    Approve,
    /// Deny the request.
    Deny,
}

/// A decision on an authorization request.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct AuthRequestDecision {
    pub decision: AuthDecision,
}

/// The kind of authorization request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum AuthRequestKind {
    /// A browser authorization request.
    Consent,
    /// A device authorization request.
    Device,
}

/// The outcome of a decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum DecisionStatus {
    Approved,
    Denied,
}

/// An OAuth scope and what it allows.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct ScopeInfo {
    /// The scope's name, such as `tenants:read`.
    pub name: String,
    /// What the scope allows, for showing on the consent screen.
    pub description: String,
}

/// What the consent screen shows for a pending authorization request.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct AuthRequestContext {
    pub id: String,
    /// Whether this is a browser or device authorization request.
    pub kind: AuthRequestKind,
    pub client_id: String,
    /// The requesting client's display name.
    pub client_name: String,
    /// URL of the client's logo.
    pub logo_uri: Option<String>,
    /// How the client is known to the server.
    pub client_source: OAuthClientSource,
    /// Where the browser is sent after the decision.
    pub redirect_uri: Option<String>,
    /// The scopes the client is asking for.
    pub scopes: Vec<ScopeInfo>,
    /// The client's `state` parameter.
    pub state: Option<String>,
    /// The code shown by the device, for device authorization requests.
    pub user_code: Option<String>,
    pub expires_at: Timestamp,
    /// The account signed in to this browser. Absent when signed out.
    pub signed_in: Option<Account>,
}

/// The result of deciding an authorization request.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct AuthRequestDecisionResponse {
    /// Where to send the browser next. Absent for device authorization requests.
    pub redirect_to: Option<String>,
    /// Whether the request was approved or denied.
    pub status: DecisionStatus,
}

pub const GET_AUTH_UI_SESSION: OkRoute<Input, BrowserSessionInfo, AuthUi> = described(
    Endpoint::get("getAuthUiSession", "/auth/session"),
    "Get the browser session",
    "Returns the account signed in to this browser, if any, and a CSRF token for later requests. Used by the sign-in screens.",
    "The browser session.",
);

pub const DELETE_AUTH_UI_SESSION: NoContentRoute<Input, AuthUi> = described(
    Endpoint::delete("deleteAuthUiSession", "/auth/session"),
    "Sign out",
    "Ends the browser's sign-in session.",
    "The session has ended.",
);

pub const START_AUTH_UI_EMAIL: AcceptedRoute<
    Input<(), (), (), Json<StartLoginRequest>>,
    StartLoginResponse,
    AuthUi,
> = described(
    Endpoint::post("startAuthUiEmail", "/auth/email/start"),
    "Send a sign-in code",
    "Emails a sign-in code to the address. The response is the same whether or not the address has an account.",
    "The code was sent if the address has an account.",
);

pub const VERIFY_AUTH_UI_EMAIL: OkRoute<
    Input<(), (), (), Json<EmailVerifyRequest>>,
    BrowserSessionInfo,
    AuthUi,
> = described(
    Endpoint::post("verifyAuthUiEmail", "/auth/email/verify"),
    "Verify a sign-in code",
    "Checks the emailed code and starts a browser session. A wrong code returns the number of attempts left.",
    "The new browser session.",
);

pub const PASSKEY_UI_OPTIONS: OkRoute<
    Input<(), (), (), Json<PasskeyOptionsRequest>>,
    Body,
    AuthUi,
> = described(
    Endpoint::post("passkeyUiOptions", "/auth/passkey/options"),
    "Start passkey sign-in or registration",
    "Returns WebAuthn options for signing in with a passkey or adding one to the signed-in account.",
    "WebAuthn options to pass to the browser.",
);

pub const PASSKEY_UI_VERIFY: OkRoute<Input<(), (), (), Body>, Body, AuthUi> = described(
    Endpoint::post("passkeyUiVerify", "/auth/passkey/verify"),
    "Finish passkey sign-in or registration",
    "Verifies the browser's WebAuthn response. Signing in starts a browser session.",
    "The result of the ceremony.",
);

pub const GET_AUTH_UI_REQUEST: OkRoute<Input<AuthRequestPath>, AuthRequestContext, AuthUi> =
    described(
        Endpoint::get("getAuthUiRequest", "/auth/requests/:id"),
        "Get an authorization request",
        "Returns what the consent screen shows for a pending OAuth authorization request: the client, the scopes it wants and the signed-in account.",
        "The authorization request.",
    );

pub const DECIDE_AUTH_UI_REQUEST: OkRoute<
    Input<AuthRequestPath, (), (), Json<AuthRequestDecision>>,
    AuthRequestDecisionResponse,
    AuthUi,
> = described(
    Endpoint::post("decideAuthUiRequest", "/auth/requests/:id"),
    "Decide an authorization request",
    "Approves or denies a pending OAuth authorization request as the signed-in account.",
    "Where to send the browser next.",
);

// Shares the `Enrollment` tag with the tenant enrollment endpoints, but has no
// API access policy because the screen authenticates with a browser session.
public_group!(Enroll, "Enrollment", ());

/// Path addressing one enrollment session.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct EnrollmentSessionPath {
    pub session: String,
}

/// What the enrollment approval screen shows.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct EnrollmentContext {
    /// The tenant the device is enrolling into.
    pub tenant_id: TenantId,
    pub tenant_name: String,
    pub platform: DevicePlatform,
    /// How the device will be managed.
    pub mode: DeviceMode,
    /// SHA-256 fingerprint of the device's key, for comparing with the one shown on the device.
    pub key_fingerprint: String,
    /// When the enrollment session expires.
    pub expires_at: Timestamp,
    /// The person signed in to approve the enrollment.
    pub signed_in: Account,
    /// The user the device will be assigned to: the signed-in user. Empty when an account approves on a user's behalf.
    pub assigned_user_email: Option<Email>,
    /// The email address entered on the device. It is only a sign-in hint and is never used to assign the device.
    pub requested_email: Option<Email>,
}

/// The user to assign a device to.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct AssignedUserInput {
    pub email: Email,
}

/// A decision on a device enrollment.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct EnrollmentDecision {
    pub decision: AuthDecision,
    /// The user to assign the device to.
    #[serde(default)]
    pub assigned_user: Option<AssignedUserInput>,
}

/// The result of deciding a device enrollment.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct EnrollmentDecisionResponse {
    /// Where to send the browser next.
    pub redirect_to: String,
    /// Whether the enrollment was approved or denied.
    pub status: DecisionStatus,
}

pub const GET_ENROLL_CONTEXT: OkRoute<Input<EnrollmentSessionPath>, EnrollmentContext, Enroll> =
    described(
        Endpoint::get("getEnrollContext", "/enroll/:session/context"),
        "Get an enrollment session",
        "Returns what the enrollment approval screen shows: the tenant, the device's platform and mode, and its key fingerprint. Requires a browser session.",
        "The enrollment session.",
    );

pub const DECIDE_ENROLL: OkRoute<
    Input<EnrollmentSessionPath, (), (), Json<EnrollmentDecision>>,
    EnrollmentDecisionResponse,
    Enroll,
> = described(
    Endpoint::post("decideEnroll", "/enroll/:session"),
    "Decide an enrollment",
    "Approves or denies a device enrollment as the signed-in account, optionally assigning the device to a user.",
    "Where to send the browser next.",
);

public_group!(Sso, "SSO", ());

/// Filter for finding SSO providers.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct SsoProvidersQuery {
    /// Only return providers that accept this email address.
    pub email: Option<String>,
}

/// An identity provider that can sign people in.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SsoProviderInfo {
    /// Server-wide key for the provider, used in SSO URLs.
    pub key: String,
    /// The provider's identifier within its tenant's configuration.
    pub id: String,
    pub name: String,
    pub protocol: SsoProtocol,
}

/// SSO providers that can sign people in.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SsoProvidersResponse {
    pub providers: Vec<SsoProviderInfo>,
}

/// Path addressing one SSO provider.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SsoProviderPath {
    /// The provider's `key`.
    pub provider: String,
}

/// Where to go after SSO sign-in.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct SsoStartQuery {
    /// Path on this server to return to after signing in. Defaults to `/`.
    pub next: Option<String>,
    /// Enrollment session to continue after signing in.
    pub enrollment: Option<String>,
    /// Email address to suggest to the identity provider.
    pub login_hint: Option<String>,
}

/// The OpenID Connect authorization response.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct SsoCallbackQuery {
    /// Authorization code from the identity provider.
    pub code: Option<String>,
    /// The `state` value sent with the authorization request.
    pub state: Option<String>,
    /// Error code from the identity provider.
    pub error: Option<String>,
    /// Human-readable error from the identity provider.
    pub error_description: Option<String>,
}

pub const GET_SSO_PROVIDERS: OkRoute<Input<(), SsoProvidersQuery>, SsoProvidersResponse, Sso> =
    described(
        Endpoint::get("getSsoProviders", "/auth/sso/providers"),
        "List SSO providers",
        "Lists the identity providers that can sign in the given email address, based on each provider's allowed domains.",
        "The matching providers.",
    );

pub const GET_SSO_START: OkRoute<Input<SsoProviderPath, SsoStartQuery>, Body, Sso> = described(
    Endpoint::get("getSsoStart", "/auth/sso/:provider/start"),
    "Start SSO sign-in",
    "Redirects the browser to the identity provider to sign in.",
    "A redirect to the identity provider.",
);

pub const POST_SSO_ACS: OkRoute<Input<SsoProviderPath, (), (), Body>, Body, Sso> = described(
    Endpoint::post("postSsoAcs", "/auth/sso/:provider/acs"),
    "Receive a SAML response",
    "SAML assertion consumer service. Receives the identity provider's signed response, starts a browser session and redirects onwards.",
    "A redirect after signing in.",
);

pub const GET_SSO_CALLBACK: OkRoute<Input<SsoProviderPath, SsoCallbackQuery>, Body, Sso> =
    described(
        Endpoint::get("getSsoCallback", "/auth/sso/:provider/callback"),
        "Receive an OpenID Connect response",
        "OpenID Connect redirect URI. Exchanges the authorization code, starts a browser session and redirects onwards.",
        "A redirect after signing in.",
    );

public_group!(Services, "Services", V1);

/// Where a tenant's link to Mattrax Services is in its lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TenantLinkStatus {
    /// Waiting for an account to approve the link and start billing.
    Pending,
    /// The link can call Services.
    Active,
    /// The link was revoked. Unlink and link again to use Services.
    Revoked,
    /// Another server re-keyed the link and now holds it.
    Replaced,
}

/// A tenant's link to Mattrax Services.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TenantLinkInfo {
    /// The link's identifier, starting with `tl_`.
    pub id: String,
    pub status: TenantLinkStatus,
    /// The last `Mattrax-Billing-Status` reported by Services, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billing_status: Option<String>,
    /// When the last signed Services call succeeded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_success_at: Option<Timestamp>,
    /// The last error from Services, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<TenantLinkError>,
    /// Services writes waiting to be sent.
    pub outbox_pending: u32,
}

/// The last error recorded on a tenant's link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TenantLinkError {
    /// Stable error code from Services, or a local transport error code.
    pub code: String,
    pub message: String,
    pub at: Timestamp,
}

/// A problem with a tenant that an administrator should fix.
///
/// Fields other than `code` and `message` are set only by the warnings they
/// describe, so clients can show any warning by its message alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TenantWarning {
    /// Machine-readable warning code, for example `apns_certificate_expiring`. New codes can be
    /// added at any time, so clients must accept codes they do not recognise.
    pub code: String,
    /// Human-readable description of the problem and how to fix it.
    pub message: String,
    /// When the certificate the warning is about expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_after: Option<Timestamp>,
    /// Whole days until the certificate expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub days_remaining: Option<i64>,
}

impl TenantWarning {
    /// The tenant's APNs push certificate expires within 30 days.
    pub const APNS_CERTIFICATE_EXPIRING: &'static str = "apns_certificate_expiring";
    /// The tenant's APNs push certificate has expired.
    pub const APNS_CERTIFICATE_EXPIRED: &'static str = "apns_certificate_expired";
    /// Mattrax Services refused a call because the subscription needs attention.
    pub const SERVICES_BILLING_REQUIRED: &'static str = "services_billing_required";
    /// Queued Services requests are failing or have failed.
    pub const SERVICES_OUTBOX_STUCK: &'static str = "services_outbox_stuck";
    /// Mattrax Services revoked the tenant link.
    pub const SERVICES_LINK_REVOKED: &'static str = "services_link_revoked";
    /// Another server re-keyed the tenant link and now holds it.
    pub const SERVICES_LINK_REPLACED: &'static str = "services_link_replaced";
    /// Services rejected this server's request signature.
    pub const SERVICES_SIGNATURE_INVALID: &'static str = "services_signature_invalid";
    /// Mattrax Services could not be reached when unlinking.
    pub const SERVICES_UNLINK_FAILED: &'static str = "services_unlink_failed";
    /// Another Mattrax Services call failed and needs attention.
    pub const SERVICES_LINK_ERROR: &'static str = "services_link_error";
    /// A Mattrax Cloud tenant has more active devices than the free tier covers.
    pub const CLOUD_DEVICE_LIMIT: &'static str = "cloud_device_limit";
}

/// A tenant's Mattrax Services status and warnings.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TenantServices {
    /// The tenant's link to Mattrax Services. `null` when the tenant is not linked.
    pub link: Option<TenantLinkInfo>,
    /// Problems with the tenant that an administrator should fix.
    pub warnings: Vec<TenantWarning>,
}

pub const GET_TENANT_SERVICES: OkRoute<
    Input<TenantPath>,
    TenantServices,
    With<Services, (TenantScope<TenantsRead>,)>,
> = described(
    Endpoint::get("getTenantServices", "/tenants/:tenant/services"),
    "Get a tenant's Services status",
    "Returns the tenant's link to Mattrax Services and any warnings an administrator should act on, such as an APNs certificate that is about to expire.",
    "The tenant's Services status.",
);

/// Request to start linking a tenant or re-key an existing link.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct StartTenantLinkRequest {
    /// The link to re-key instead of creating a new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rekey_of: Option<String>,
    /// The one-time re-key code from mattrax.app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// The result of starting a link or re-keying it.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct StartTenantLinkResponse {
    /// The link's identifier, starting with `tl_`.
    pub link_id: String,
    pub status: TenantLinkStatus,
    /// The fingerprint of the key this server holds (`sha256:...`).
    pub fingerprint: String,
    /// Where the person approves the link in a browser.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authorize_url: Option<String>,
    /// The code the person types into the authorize page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_code: Option<String>,
    /// When the pending link expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<Timestamp>,
}

pub const START_TENANT_SERVICES_LINK: OkRoute<
    Input<TenantPath, (), (), Json<StartTenantLinkRequest>>,
    StartTenantLinkResponse,
    With<Services, (TenantScope<TenantsWrite>,)>,
> = described(
    Endpoint::post("startTenantServicesLink", "/tenants/:tenant/services/link"),
    "Link or re-key a tenant's Mattrax Services connection",
    "Starts linking the tenant to Mattrax Services and returns the authorize link, user code and key fingerprint. With `rekey_of` and `code` it re-keys an existing link instead and returns once the link is active.",
    "The link or re-key result.",
);

/// Path addressing one service outbox row.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct ServiceOutboxPath {
    pub tenant: TenantId,
    pub id: String,
}

/// Where a service outbox row is in its lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ServiceOutboxState {
    Pending,
    Done,
    Failed,
}

/// One queued Services request.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct ServiceOutboxItem {
    /// The row identifier, also sent as `X-Mattrax-Request-Id`.
    pub id: String,
    /// Where the row is in its lifecycle.
    pub state: ServiceOutboxState,
    pub attempts: u32,
    /// When the row was queued.
    pub created_at: Timestamp,
    /// When the row stops being retried.
    pub expires_at: Timestamp,
    /// The worker's outcome, such as a message ID or signed plist (base64).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    /// The last error, if the row is failing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

pub const GET_TENANT_SERVICES_OUTBOX: OkRoute<
    Input<ServiceOutboxPath>,
    ServiceOutboxItem,
    With<Services, (TenantScope<TenantsRead>,)>,
> = described(
    Endpoint::get(
        "getTenantServicesOutbox",
        "/tenants/:tenant/services/outbox/:id",
    ),
    "Get a queued Services request",
    "Returns one service outbox row's state and result.",
    "The outbox row.",
);

pub const RETRY_TENANT_SERVICES: OkRoute<
    Input<TenantPath>,
    TenantServices,
    With<Services, (TenantScope<TenantsWrite>,)>,
> = described(
    Endpoint::post("retryTenantServices", "/tenants/:tenant/services/retry"),
    "Retry Services requests now",
    "Drains due service outbox rows now and makes a signed Services request to refresh the link's billing status and clear stale errors.",
    "The refreshed Services status.",
);

pub const UNLINK_TENANT_SERVICES: OkRoute<
    Input<TenantPath>,
    TenantServices,
    With<Services, (TenantScope<TenantsWrite>,)>,
> = described(
    Endpoint::delete("unlinkTenantServices", "/tenants/:tenant/services"),
    "Unlink a tenant from Mattrax Services",
    "Revokes the tenant link on Mattrax Services and marks the local link revoked. If Services cannot be reached the local unlink still happens and a warning is returned.",
    "The Services status after unlinking.",
);

/// A redirect URL for a hosted Mattrax Cloud tenant's Stripe flow.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CloudRedirectResponse {
    /// Stripe Checkout or Customer Portal URL to send the admin to.
    pub url: String,
}

pub const START_TENANT_CLOUD_CHECKOUT: OkRoute<
    Input<TenantPath>,
    CloudRedirectResponse,
    With<Services, (TenantScope<TenantsWrite>,)>,
> = described(
    Endpoint::post(
        "startTenantCloudCheckout",
        "/tenants/:tenant/services/cloud/checkout",
    ),
    "Start a Mattrax Cloud billing Checkout",
    "Returns a Stripe Checkout URL for adding billing to a hosted Mattrax Cloud tenant. Requires the server's cloud feature.",
    "The Stripe Checkout URL.",
);

pub const START_TENANT_CLOUD_PORTAL: OkRoute<
    Input<TenantPath>,
    CloudRedirectResponse,
    With<Services, (TenantScope<TenantsWrite>,)>,
> = described(
    Endpoint::post(
        "startTenantCloudPortal",
        "/tenants/:tenant/services/cloud/portal",
    ),
    "Open the Mattrax Cloud billing portal",
    "Returns a Stripe Customer Portal URL for managing a hosted Mattrax Cloud tenant's billing. Requires the server's cloud feature.",
    "The Stripe Customer Portal URL.",
);
public_group!(Apple, "Apple", V1);

/// Request to start an Apple APNs CSR signing request.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct StartAppleApnsRequest {
    /// The Apple ID the certificate will be created with.
    pub apple_id: String,
}

/// A newly started APNs signing request.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct StartAppleApnsResponse {
    /// Identifier of the signing request, shown with the pending request in the APNs status.
    pub id: String,
    /// Verification URL to open in a browser to approve the request. Empty when signed through Mattrax Services.
    pub verification_url: String,
    /// SHA-256 fingerprint of the certificate signing request, shown on the verification page.
    pub csr_fingerprint: String,
    /// The service outbox row carrying the signing request when signed through Mattrax Services.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outbox_id: Option<String>,
}

/// Where an Apple APNs signing request is in its lifecycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AppleApnsRequestState {
    /// Waiting for email verification and approval on the signing service.
    Pending,
    /// The signing service signed the request and its plist is ready.
    Signed,
    /// The request expired before it was signed.
    Expired,
    /// The request was denied on the verification page.
    Denied,
    /// The certificate was imported and the request was moved into the history.
    Imported,
}

impl AppleApnsRequestState {
    /// The wire name of the state.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Signed => "signed",
            Self::Expired => "expired",
            Self::Denied => "denied",
            Self::Imported => "imported",
        }
    }

    /// Parse a wire state name.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "signed" => Some(Self::Signed),
            "expired" => Some(Self::Expired),
            "denied" => Some(Self::Denied),
            "imported" => Some(Self::Imported),
            _ => None,
        }
    }
}

/// Request to import an Apple APNs certificate.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct ImportAppleApnsRequest {
    /// The certificate in PEM format.
    pub certificate: String,
    /// The certificate's private key in PEM format. Omit to use the key of the pending signing
    /// request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_key: Option<String>,
    /// The Apple ID the certificate was created with. Required with `private_key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apple_id: Option<String>,
    /// Replace the active certificate even though its topic differs. Every enrolled Apple device
    /// stops receiving pushes and must re-enroll. Defaults to `false`.
    #[serde(default)]
    pub force: bool,
}

/// An imported APNs certificate.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct AppleApnsCertificateSummary {
    /// APNs topic encoded in the certificate, starting with `com.apple.mgmt.`.
    pub topic: String,
    /// SHA-256 fingerprint of the certificate.
    pub fingerprint: String,
    /// When the certificate became valid.
    pub not_before: Timestamp,
    /// When the certificate expires.
    pub not_after: Timestamp,
    /// The Apple ID the certificate was created with. Renew with the same Apple ID.
    pub apple_id: String,
    pub imported_by: Actor,
    pub imported_at: Timestamp,
}

/// A pending APNs signing request shown in status.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct AppleApnsPending {
    /// Identifier of the signing request.
    pub id: String,
    /// The Apple ID the certificate will be created with.
    pub apple_id: String,
    /// Verification URL to open in a browser to approve the request.
    pub verification_url: String,
    /// Where the request is in its lifecycle.
    pub state: AppleApnsRequestState,
    /// When the request was started.
    pub created_at: Timestamp,
    /// Signed plist, base64 encoded, once the signing service has signed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plist: Option<String>,
    /// Why the request failed, if it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A tenant's Apple APNs status.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct AppleApnsStatus {
    /// The certificate the server pushes with: the most recently imported one.
    pub active: Option<AppleApnsCertificateSummary>,
    /// Latest pending signing request, if any. Polled with the signing service on demand.
    pub pending: Option<AppleApnsPending>,
    /// Every imported certificate, newest first.
    pub history: Vec<AppleApnsCertificateSummary>,
    /// Warnings about the active certificate.
    #[serde(default)]
    pub warnings: Vec<String>,
}

pub const START_APPLE_APNS_REQUEST: CreatedRoute<
    Input<TenantPath, (), (), Json<StartAppleApnsRequest>>,
    StartAppleApnsResponse,
    With<Apple, (TenantScope<ApnsWrite>,)>,
> = described(
    Endpoint::post(
        "startAppleApnsRequest",
        "/tenants/:tenant/apple/apns/requests",
    ),
    "Start an Apple APNs signing request",
    "Generates a tenant RSA key and CSR and starts a verification link with the Mattrax hosted services.",
    "The signing request.",
);

pub const IMPORT_APPLE_APNS: OkRoute<
    Input<TenantPath, (), (), Json<ImportAppleApnsRequest>>,
    AppleApnsCertificateSummary,
    With<Apple, (TenantScope<ApnsWrite>,)>,
> = described(
    Endpoint::post("importAppleApns", "/tenants/:tenant/apple/apns/import"),
    "Import an Apple APNs certificate",
    "Validates the certificate against the pending signing request's key, or against `private_key`, and makes it the active certificate immediately. Fails with `409 apns-topic-change` when the topic differs from the active certificate unless `force` is set.",
    "The imported certificate.",
);

pub const GET_APPLE_APNS: OkRoute<
    Input<TenantPath>,
    AppleApnsStatus,
    With<Apple, (TenantScope<ApnsRead>,)>,
> = described(
    Endpoint::get("getAppleApns", "/tenants/:tenant/apple/apns"),
    "Get Apple APNs status",
    "Returns the active APNs certificate, any pending signing request and every imported certificate. Polls the signing service on demand for the pending request and includes its signed plist once available.",
    "The APNs status.",
);
