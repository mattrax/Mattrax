//! The Mattrax HTTP API: endpoint definitions, request/response bodies and errors.
//!
//! Every endpoint constant is shared by the server handlers, the OpenAPI
//! document and the typed CLI client.

// Endpoint declarations spell out their full request, response and middleware types.
#![allow(clippy::type_complexity)]

use std::collections::BTreeMap;

use mttx_config_schema::ResolvedConfig;
use mttx_domain::{
    Actor, Deployment, DeploymentDetail, DeploymentVersion, DownloadTarget, Email, FileInfo,
    PartUpload, SecretInfo, SecretName, SecretVersionInfo, Sha256, Tenant, TenantId, Timestamp,
    UploadTarget,
};
use ruse::{
    Body, Bytes, Endpoint, GroupDef, HttpStatus, Input, Json, Response, StatusCode, Text, With,
    response,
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

/// How this server uses Mattrax Cloud Services.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum ServicesMode {
    /// Not used: tenants are unlinked.
    Off,
    /// Used through a Cloud Services deployment this server does not run as Mattrax Cloud.
    SelfHosted,
    /// This server is Mattrax Cloud.
    Cloud,
}

/// The server's version, the state of its dependencies, and how it uses Cloud Services.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Health {
    pub version: Version,
    pub storage: HealthStatus,
    /// State of the metadata database.
    pub depot: HealthStatus,
    pub services: ServicesMode,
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
        "Reports the server version, whether file storage and the metadata database are reachable, and whether Mattrax Cloud Services is off, self-hosted or Mattrax Cloud. Does not require authentication.",
    ))
    .responses(Response::new().annotate(OpenAPI::Description(
        "The server and its dependencies are healthy.",
    )))
    .errors(Response::new().annotate(OpenAPI::Description(
        "A dependency is unavailable.",
    )));

/// Path addressing one tenant.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TenantPath {
    pub tenant: TenantId,
}

/// Filters for listing tenants.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct ListTenantsQuery {
    /// List soft-deleted tenants that can still be restored, instead of active ones. Defaults to `false`.
    pub deleted: Option<bool>,
}

/// A tenant the caller can reach, with what the caller may do in it.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TenantEntry {
    pub tenant: Tenant,
    /// The permission names the caller holds in this tenant, such as `deployments:approve`.
    pub permissions: Vec<String>,
}

/// The tenants the caller can reach.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TenantList {
    pub items: Vec<TenantEntry>,
}

/// Request to create a tenant. The client chooses the ID, so a retried request is recognised.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateTenantRequest {
    /// The tenant's ID, a ULID the client generated.
    pub tenant_id: TenantId,
    /// Display name for the tenant.
    pub name: String,
    /// Same-origin path to return to after linking. Defaults to `/new?tenant=<id>`. Used only when Cloud Services is on.
    #[serde(default)]
    pub return_to: Option<String>,
}

/// The outcome of creating a tenant.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CreateTenantResponse {
    /// The tenant exists, activated with its genesis deployment.
    Created { tenant: Tenant },
    /// Cloud Services is on. Open `approve_url` to link the tenant, which creates it.
    AwaitingApproval {
        tenant_id: TenantId,
        approve_url: String,
        expires_at: Timestamp,
    },
}

/// A tenant as its administrators see it.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TenantView {
    pub tenant: Tenant,
    /// The identity making the request.
    pub actor: Actor,
    /// The permission names the caller holds in this tenant.
    pub permissions: Vec<String>,
    /// Problems with the tenant's current state.
    pub warnings: Vec<Issue>,
    /// The URL people enroll devices at. Present when the caller has `devices:manage`.
    pub enrollment_url: Option<String>,
}

pub const LIST_TENANTS: OkRoute<
    Input<(), ListTenantsQuery>,
    TenantList,
    With<Tenants, (Session,)>,
> = described(
    Endpoint::get("listTenants", "/tenants"),
    "List tenants",
    "Lists the tenants the signed-in caller has any permission in, with those permissions. Soft-deleted tenants are listed only with `deleted=true`, evaluated under their last active configuration.",
    "The tenants.",
);

pub const CREATE_TENANT: CreatedRoute<
    Input<(), (), (), Json<CreateTenantRequest>>,
    CreateTenantResponse,
    With<Tenants, (TenantCreator,)>,
> = described(
    Endpoint::post("createTenant", "/tenants"),
    "Create a tenant",
    "Creates a tenant with a genesis deployment that grants the caller administrator. Retrying with the same `tenant_id` and requester returns the existing tenant. Only a session through the server's sign-in provider that matches `MATTRAX_LOGIN_CLAIM` may create tenants. With Cloud Services on, the response is `awaiting_approval` until the link is approved.",
    "The tenant, or the approval to open.",
);

pub const GET_TENANT: OkRoute<
    Input<TenantPath>,
    TenantView,
    With<Tenants, (TenantAdmin,)>,
> = described(
    Endpoint::get("getTenant", "/tenants/:tenant"),
    "Get a tenant",
    "Returns the tenant, the caller's identity and permissions in it, its warnings, and the enrollment URL when the caller can manage devices.",
    "The tenant.",
);

pub const DELETE_TENANT: OkRoute<
    Input<TenantPath>,
    Tenant,
    With<Tenants, (TenantPermission<TenantsWrite>,)>,
> = described(
    Endpoint::delete("deleteTenant", "/tenants/:tenant"),
    "Delete a tenant",
    "Soft-deletes a tenant. It can be restored until `restore_by`, after which a purge removes it permanently.",
    "The deleted tenant.",
);

pub const RESTORE_TENANT: OkRoute<
    Input<TenantPath>,
    Tenant,
    With<Tenants, (TenantPermissionIncludingDeleted<TenantsWrite>,)>,
> = described(
    Endpoint::post("restoreTenant", "/tenants/:tenant/restore"),
    "Restore a tenant",
    "Restores a soft-deleted tenant under its last active configuration, before its `restore_by` time.",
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
    With<Files, (TenantPermission<DeploymentsWrite>,)>,
> = described(
    Endpoint::post("createFileUploads", "/tenants/:tenant/files/uploads"),
    "Start file uploads",
    "Checks which of the given files the server already has and returns an upload target for each missing one. Small files get a single presigned URL. Large files get a multipart upload.",
    "Upload targets for the missing files.",
);

pub const CREATE_FILE_UPLOAD_PARTS: OkRoute<
    Input<UploadPath, (), (), Json<CreateFileUploadPartsRequest>>,
    CreateFileUploadPartsResponse,
    With<Files, (TenantPermission<DeploymentsWrite>,)>,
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
    With<Files, (TenantPermission<DeploymentsWrite>,)>,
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
    With<Files, (TenantPermission<DeploymentsWrite>,)>,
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
    With<Files, (TenantPermission<DeploymentsRead>,)>,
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
    With<Deployments, (TenantPermission<DeploymentsWrite>,)>,
> = described(
    Endpoint::post("createDeployment", "/tenants/:tenant/deployments"),
    "Create a deployment",
    "Validates the configuration and stores it as a new pending deployment, together with the tenant's current secrets and the files it references. Problems recorded as warnings need `force` to approve. The deployment reaches devices once it is approved.",
    "The new pending deployment.",
);

pub const LIST_DEPLOYMENTS: OkRoute<
    Input<TenantPath, ListDeploymentsQuery>,
    DeploymentList,
    With<Deployments, (TenantPermission<DeploymentsRead>,)>,
> = described(
    Endpoint::get("listDeployments", "/tenants/:tenant/deployments"),
    "List deployments",
    "Lists the tenant's deployments, newest first, each with its status and activation log.",
    "A page of deployments.",
);

pub const GET_DEPLOYMENT: OkRoute<
    Input<DeploymentPath>,
    DeploymentDetail,
    With<Deployments, (TenantPermission<DeploymentsRead>,)>,
> = described(
    Endpoint::get("getDeployment", "/tenants/:tenant/deployments/:version"),
    "Get a deployment",
    "Returns one deployment, including the names of its secrets and the files it references.",
    "The deployment.",
);

pub const GET_DEPLOYMENT_CONFIG: OkRoute<
    Input<DeploymentPath>,
    ResolvedConfig,
    With<Deployments, (TenantPermission<DeploymentsRead>,)>,
> = described(
    Endpoint::get(
        "getDeploymentConfig",
        "/tenants/:tenant/deployments/:version/config",
    ),
    "Get a deployment's configuration",
    "Returns the resolved configuration stored in a deployment.",
    "The resolved configuration.",
);

pub const GET_DEPLOYMENT_CONFIG_YAML: OkRoute<
    Input<DeploymentPath>,
    Text<String>,
    With<Deployments, (TenantPermission<DeploymentsRead>,)>,
> = described(
    Endpoint::get(
        "getDeploymentConfigYaml",
        "/tenants/:tenant/deployments/:version/config.yaml",
    ),
    "Export a deployment's configuration as YAML",
    "Renders the deployment's configuration as the `mattrax.yaml` a tenant repository holds. Defaults and empty values are left out. The client adds `tenant.id` and `tenant.server`.",
    "The configuration as YAML.",
);

pub const APPROVE_DEPLOYMENT: OkRoute<
    Input<DeploymentPath, (), (), Json<ApproveDeploymentRequest>>,
    Deployment,
    With<Deployments, (TenantPermission<DeploymentsApprove>,)>,
> = described(
    Endpoint::post(
        "approveDeployment",
        "/tenants/:tenant/deployments/:version/approve",
    ),
    "Approve a deployment",
    "Activates the deployment: it becomes the tenant's active version, its access rules and domain take effect, and devices receive it. Approving an earlier deployment is a rollback. Fails with `approver-locked-out` if the caller would lose access or `deployments:approve` under the new configuration, and `force` can't override that. Warnings need `force`.",
    "The activated deployment.",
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
    With<Secrets, (TenantPermission<SecretsRead>,)>,
> = described(
    Endpoint::get("listSecrets", "/tenants/:tenant/secrets"),
    "List secrets",
    "Lists the tenant's secrets and their latest versions. Soft-deleted secrets are left out unless `include_deleted` is set. Values are never returned.",
    "The secrets.",
);

pub const PUT_SECRET: CreatedRoute<
    Input<SecretPath, (), (), Json<PutSecretRequest>>,
    SecretVersionInfo,
    With<Secrets, (TenantPermission<SecretsWrite>,)>,
> = described(
    Endpoint::put("putSecret", "/tenants/:tenant/secrets/:name"),
    "Create a secret version",
    "Appends a new immutable version to a secret. Existing deployments keep using the versions they reference. The response identifies the new version to reference in configuration.",
    "The new secret version.",
);

pub const DELETE_SECRET: NoContentRoute<
    Input<SecretPath>,
    With<Secrets, (TenantPermission<SecretsWrite>,)>,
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
    With<Devices, (TenantPermission<DevicesRead>,)>,
> = described(
    Endpoint::get("listDevices", "/tenants/:tenant/devices"),
    "List devices",
    "Lists the tenant's managed devices, optionally filtered by mode, state or search text.",
    "A page of devices.",
);

pub const GET_DEVICE: OkRoute<
    Input<DevicePath>,
    DeviceDetail,
    With<Devices, (TenantPermission<DevicesRead>,)>,
> = described(
    Endpoint::get("getDevice", "/tenants/:tenant/devices/:device"),
    "Get a device",
    "Returns a device's management state, reported facts, declaration states and certificate.",
    "The device.",
);

pub const CREATE_DEVICE_ACTION: CreatedRoute<
    Input<DevicePath, (), (), Json<DeviceActionType>>,
    DeviceAction,
    With<Devices, (TenantPermission<DevicesManage>,)>,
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
    With<Devices, (TenantPermission<DevicesManage>,)>,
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
    With<Devices, (TenantPermission<DevicesManage>,)>,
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
    With<Devices, (TenantPermission<DevicesManage>,)>,
> = described(
    Endpoint::delete("deleteDevice", "/tenants/:tenant/devices/:device"),
    "Remove a device",
    "Deletes a device record that is no longer managed, along with its actions, certificates and platform data.",
    "The device was removed.",
);

pub const CREATE_ENROLLMENT: CreatedRoute<
    Input<TenantPath, (), (), Json<CreateEnrollmentRequest>>,
    EnrollmentCreated,
    With<Enrollment, (TenantPermission<DevicesManage>,)>,
> = described(
    Endpoint::post("createEnrollment", "/tenants/:tenant/enrollments"),
    "Create an enrollment token or link",
    "Creates a single-use enrollment token or link for the requested platform. The platform's enrollment settings come from the active deployment's configuration. The token is only returned once.",
    "The enrollment token, link and platform-specific details.",
);

public_group!(Auth, "Auth", V1);

/// Which sign-in options a tenant, or the server, offers.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct SignInProvidersQuery {
    /// The tenant whose providers to list. Omit for the server's sign-in provider.
    pub tenant: Option<TenantId>,
}

/// The protocol a sign-in provider speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum SignInProtocol {
    Saml,
    Oidc,
}

/// One way to sign in.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SignInProvider {
    /// `server` for the server's provider, or the tenant provider's `id`. Used in `POST /auth/sso/start`.
    pub id: String,
    /// Name shown on the sign-in screen.
    pub name: String,
    pub protocol: SignInProtocol,
}

/// The sign-in options for the server or a tenant.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SignInProvidersResponse {
    pub providers: Vec<SignInProvider>,
}

/// Which provider the server signs people in with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum ServerProviderKind {
    /// Mattrax SSO, provided by Mattrax Cloud Services.
    MattraxSso,
    /// An OpenID Connect provider set in the server's environment.
    Oidc,
    /// A SAML provider set in the server's environment.
    Saml,
}

/// Starts a sign-in through one provider.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SsoStartRequest {
    /// `server`, or `<tenant_id>/<provider_id>` (the tenant's provider).
    pub provider: String,
    /// The tenant whose start URL the sign-in began at. Required for tenant providers.
    pub tenant: Option<TenantId>,
    /// Path on this server to return to after signing in. Must be on the same origin.
    pub return_to: String,
    /// The approval this sign-in serves, if any.
    pub approval: Option<String>,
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
}

/// The signed-in browser or CLI session.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SessionInfo {
    /// The identity key of the provider the session came through.
    pub provider: String,
    pub subject: String,
    /// The verified email address, if the provider asserted one.
    pub email: Option<Email>,
    /// When the claims were last checked with the provider.
    pub claims_checked_at: Timestamp,
    /// Whether the session came through the server's provider.
    pub via_server: bool,
    /// The server's provider kind, so the web UI knows whether it can refresh silently.
    pub server_provider: ServerProviderKind,
    /// Whether the session may create tenants: it came through the server provider and matches `MATTRAX_LOGIN_CLAIM`.
    pub can_create_tenants: bool,
}

/// The kind of approval.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalKind {
    /// A terminal running `mttx`.
    Cli,
    /// An Android device enrolling.
    Android,
}

/// The tenant an approval is for.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct ApprovalTenant {
    pub id: TenantId,
    pub name: String,
}

/// The identity the approver signed in as, shown before they approve.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct ApprovalIdentity {
    pub provider: String,
    pub subject: String,
    pub email: Option<Email>,
}

/// What an approval page shows.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct ApprovalContext {
    pub kind: ApprovalKind,
    /// The tenant the approval is for. Absent for a tenantless sign-in, such as `mttx init`.
    pub tenant: Option<ApprovalTenant>,
    /// The device's model, for Android.
    pub device_model: Option<String>,
    /// The device's operating system, for Android.
    pub device_os: Option<String>,
    /// Sign-in options for this approval.
    pub providers: Vec<SignInProvider>,
    /// The identity the browser signed in as, after sign-in. Only returned to the browser that started the sign-in.
    pub signed_in: Option<ApprovalIdentity>,
    /// When the approval request started.
    pub started_at: Timestamp,
    /// When the approval stops working.
    pub expires_at: Timestamp,
}

/// What the approver decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalChoice {
    Approve,
    Deny,
}

/// Which people may use an Android device, chosen on approval.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum DeviceUser {
    /// The device belongs to the person who signed in.
    #[serde(rename = "self")]
    SelfOwned,
    /// The device is shared.
    Shared,
}

/// The approver's answer. The approver types the code shown on the terminal or device.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct ApprovalDecision {
    pub decision: ApprovalChoice,
    /// The code shown by the terminal or the device.
    pub user_code: String,
    /// For Android, whether the device is the approver's or shared.
    pub device_user: Option<DeviceUser>,
}

/// The result of an approval decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalState {
    Approved,
    Denied,
}

/// The approval to show or decide.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct ApprovalPath {
    pub approval: String,
}

/// The device authorization request, for `POST /oauth/device_authorization`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct DeviceAuthorizationRequest {
    /// The tenant to sign in to. Omit to sign in to the server only.
    pub tenant: Option<TenantId>,
}

/// The device authorization response (RFC 8628).
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct DeviceAuthorization {
    /// Secret the CLI polls `POST /oauth/token` with.
    pub device_code: String,
    /// Code the terminal shows and the approver types.
    pub user_code: String,
    /// Where the approver goes.
    pub verification_uri_complete: String,
    /// Seconds until the request expires.
    pub expires_in: u64,
    /// Seconds between polls.
    pub interval: u64,
}

pub const GET_AUTH_PROVIDERS: OkRoute<Input<(), SignInProvidersQuery>, SignInProvidersResponse, With<Auth, (Public,)>> =
    described(
        Endpoint::get("getAuthProviders", "/auth/providers"),
        "List sign-in options",
        "Lists the ways to sign in to the server (no tenant) or to a tenant. Tenant token providers aren't listed.",
        "The sign-in options.",
    );

pub const POST_SSO_START: OkRoute<Input<(), (), (), Json<SsoStartRequest>>, Body, With<Auth, (Public,)>> = described(
    Endpoint::post("postSsoStart", "/auth/sso/start"),
    "Start a sign-in",
    "Redirects the browser to the identity provider. Requires a same-origin `Origin` header, so a cross-site page can't start a sign-in.",
    "A redirect to the identity provider.",
);

pub const GET_SSO_CALLBACK: OkRoute<Input<(), SsoCallbackQuery>, Body, With<Auth, (Public,)>> = described(
    Endpoint::get("getSsoCallback", "/auth/sso/callback"),
    "Receive an OpenID Connect response",
    "OpenID Connect redirect URI. Verifies the response and redirects onwards. Creates a session, or records the identity for an approval.",
    "A redirect after signing in.",
);

pub const POST_SSO_ACS: OkRoute<Input<(), (), (), Body>, Body, With<Auth, (Public,)>> = described(
    Endpoint::post("postSsoAcs", "/auth/sso/acs"),
    "Receive a SAML response",
    "SAML assertion consumer service. Verifies the signed response for a sign-in this server started, then redirects onwards.",
    "A redirect after signing in.",
);

pub const GET_SSO_METADATA: OkRoute<Input, Body, With<Auth, (Public,)>> = described(
    Endpoint::get("getSsoMetadata", "/auth/sso/metadata"),
    "Get SAML service provider metadata",
    "The SAML metadata for this server. Its entity ID is this URL. Register it with each identity provider.",
    "The SAML metadata XML.",
);

pub const GET_SESSION: OkRoute<Input, SessionInfo, With<Auth, (Session,)>> = described(
    Endpoint::get("getSession", "/auth/session"),
    "Get the current session",
    "Returns the identity of the session and whether it can create tenants.",
    "The session.",
);

pub const DELETE_SESSION: NoContentRoute<Input, With<Auth, (Session,)>> = described(
    Endpoint::delete("deleteSession", "/auth/session"),
    "Sign out",
    "Revokes the session the request used, whether it came from a cookie or a DPoP token. Doesn't sign out of the identity provider.",
    "The session was revoked.",
);

pub const GET_APPROVAL: OkRoute<Input<ApprovalPath>, ApprovalContext, With<Auth, (Public,)>> = described(
    Endpoint::get("getApproval", "/auth/approvals/:approval"),
    "Get an approval",
    "Returns what the approval page shows. Never returns the code, which the approver types. After signing in, the browser that started the sign-in also sees the identity it signed in as.",
    "The approval.",
);

pub const POST_APPROVAL: OkRoute<Input<ApprovalPath, (), (), Json<ApprovalDecision>>, ApprovalState, With<Auth, (Public,)>> =
    described(
        Endpoint::post("postApproval", "/auth/approvals/:approval"),
        "Approve or deny an approval",
        "Approves or denies a terminal or device sign-in. Needs the approval cookie from the browser that signed in, a same-origin `Origin` header and the code shown by the terminal or device. A wrong code denies the request.",
        "The decision.",
    );

public_group!(OAuth, "OAuth", V1);

pub const POST_OAUTH_DEVICE_AUTHORIZATION: OkRoute<
    Input<(), (), (), Json<DeviceAuthorizationRequest>>,
    DeviceAuthorization,
    With<OAuth, (Public,)>,
> = described(
    Endpoint::post("oauthDeviceAuthorization", "/oauth/device_authorization"),
    "Start device authorization",
    "Starts the device authorization grant (RFC 8628) for `mttx`. Returns a code for the terminal to show and a URL for the approver.",
    "The device code, user code and verification URL.",
);

pub const POST_OAUTH_TOKEN: OkRoute<Input<(), (), (), Body>, Body, With<OAuth, (Public,)>> =
    described(
        Endpoint::post("oauthToken", "/oauth/token"),
        "Poll for a token",
        "Exchanges an approved device code for a DPoP-bound access token (RFC 8628). Takes a form-encoded body with `grant_type=urn:ietf:params:oauth:grant-type:device_code`, and a `DPoP` proof header.",
        "The issued token.",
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
    With<Services, (TenantAdmin,)>,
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
    With<Services, (TenantPermission<TenantsWrite>,)>,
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
    With<Services, (TenantAdmin,)>,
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
    With<Services, (TenantPermission<TenantsWrite>,)>,
> = described(
    Endpoint::post("retryTenantServices", "/tenants/:tenant/services/retry"),
    "Retry Services requests now",
    "Drains due service outbox rows now and makes a signed Services request to refresh the link's billing status and clear stale errors.",
    "The refreshed Services status.",
);

pub const UNLINK_TENANT_SERVICES: OkRoute<
    Input<TenantPath>,
    TenantServices,
    With<Services, (TenantPermission<TenantsWrite>,)>,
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
    With<Services, (TenantPermission<TenantsWrite>,)>,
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
    With<Services, (TenantPermission<TenantsWrite>,)>,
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
    With<Apple, (TenantPermission<ApnsWrite>,)>,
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
    With<Apple, (TenantPermission<ApnsWrite>,)>,
> = described(
    Endpoint::post("importAppleApns", "/tenants/:tenant/apple/apns/import"),
    "Import an Apple APNs certificate",
    "Validates the certificate against the pending signing request's key, or against `private_key`, and makes it the active certificate immediately. Fails with `409 apns-topic-change` when the topic differs from the active certificate unless `force` is set.",
    "The imported certificate.",
);

pub const GET_APPLE_APNS: OkRoute<
    Input<TenantPath>,
    AppleApnsStatus,
    With<Apple, (TenantPermission<ApnsRead>,)>,
> = described(
    Endpoint::get("getAppleApns", "/tenants/:tenant/apple/apns"),
    "Get Apple APNs status",
    "Returns the active APNs certificate, any pending signing request and every imported certificate. Polls the signing service on demand for the pending request and includes its signed plist once available.",
    "The APNs status.",
);
