//! The Mattrax HTTP API: endpoint definitions, request/response bodies and errors.
//!
//! Every endpoint constant is shared by the server handlers, the OpenAPI
//! document and the typed CLI client.

// Endpoint declarations spell out their full request, response and middleware types.
#![allow(clippy::type_complexity)]

use std::collections::BTreeMap;

use mttx_config_schema::ResolvedConfig;
use mttx_domain::audit::AuditEvent;
use mttx_domain::{
    Actor, ApnsId, AuditEventId, CertificateId, CommandId, Deployment, DeploymentDetail,
    DeploymentId, DeviceId, DownloadTarget, FileInfo, SecretDetail, SecretInfo, SecretName,
    SecretVersionInfo, Sha256, Tenant, TenantId, Timestamp, UploadTarget,
};
use mttx_machine::StoredState;
use ruse::{
    Accepts, Body, Bytes, Endpoint, GroupDef, HttpStatus, Input, Json, Representations, Response,
    Sse, StatusCode, With, Yaml, codec, response,
};
use ruse_openapi::OpenAPI;
use serde::{Deserialize, Serialize};
use specta::Type;

pub mod access;
pub mod errors;
pub mod openapi;
pub use access::*;
pub use errors::*;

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
        .annotate(OpenAPI::Transform(apply_openapi_errors))
        .annotate(OpenAPI::AdditionalSchemas(ERROR_SCHEMAS))
}

type OkRoute<In, T, G> = Endpoint<In, response::Ok<T>, (), G>;
type CreatedRoute<In, T, G> = Endpoint<In, response::Created<T>, (), G>;
type NoContentRoute<In, G> = Endpoint<In, response::NoContent<()>, (), G>;

pub use mttx_domain::{
    DeviceActionKind, DeviceActionState, DeviceActionType, DevicePlatform, DeviceState, Issue,
};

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
    /// On `400 invalid-audit-query`, where the query stopped parsing. Absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub query: Option<AuditQueryIssue>,
    /// On `401 session-expired`, the tenant to sign in to again. Absent for `mattrax` outside a tenant.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub tenant: Option<TenantId>,
    /// On `401 session-expired`, the provider to sign in through again: `mattrax` or a tenant provider's `id`. Absent when no provider can renew the session.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub provider: Option<String>,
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
            query: None,
            tenant: None,
            provider: None,
        }
    }

    pub fn with_issues(mut self, issues: Vec<Issue>) -> Self {
        self.issues = Some(issues);
        self
    }

    /// Names where an audit query stopped parsing.
    pub fn with_query(mut self, query: AuditQueryIssue) -> Self {
        self.query = Some(query);
        self
    }

    /// Names the tenant and the provider `id` the browser signs in again through.
    pub fn with_sign_in(mut self, tenant: Option<TenantId>, provider: Option<String>) -> Self {
        self.tenant = tenant;
        self.provider = provider;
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

/// Marks an operation as internal: the public API document leaves it out. Not `x-internal`, which Scalar hides from every page.
const INTERNAL_OPERATION: &str = r#"{"x-mattrax-internal": true}"#;

public_group!(Tenants, "Tenants", V1);

public_group!(Internal, "Internal", V1);

public_group!(Protocol, "Protocol", V1);

public_group!(Deployments, "Deployments", V1);

public_group!(Domains, "Domains", V1);

public_group!(Secrets, "Secrets", V1);

public_group!(Audit, "Audit", V1);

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

/// Whether this server's connection to Mattrax Cloud Services is up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ServicesState {
    /// Cloud Services is off on this server (`MATTRAX_SERVICES=off`).
    Off,
    /// This replica's connection to Cloud Services is open.
    Connected,
    /// Cloud Services is on, but this replica's connection isn't open right now.
    Disconnected,
}

/// How this server uses Mattrax Cloud Services.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ServicesHealth {
    pub state: ServicesState,
    /// The server key's ID (`sha256:<hex>`), which identifies this server to Cloud Services. `null` when Cloud Services is off.
    pub key_id: Option<String>,
}

/// A tenant's use of Mattrax Cloud Services.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TenantServices {
    /// The tenant's active devices.
    pub active_devices: u32,
    /// The device allowance Mattrax Cloud Services last answered for a tenant hosted on Mattrax Cloud. `null` when none applies: the server is self-hosted, or Cloud Services hasn't answered yet.
    pub allowance: Option<DeviceAllowance>,
}

/// How many active devices Mattrax Cloud Services allows a hosted tenant. The server admits a new device only while the tenant has fewer than `allowed_devices` and `valid_until` hasn't passed; otherwise it asks Cloud Services again first, and enforces `free_devices` if Cloud Services can't answer after `valid_until`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceAllowance {
    /// The most active devices allowed. `null` while the tenant has a subscription.
    pub allowed_devices: Option<u32>,
    /// The devices a tenant without a subscription may have.
    pub free_devices: u32,
    /// When the server must ask Cloud Services again.
    pub valid_until: Timestamp,
}

/// Who may create tenants on this server, from `MATTRAX_TENANT_CREATORS`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TenantCreation {
    /// Whether this server accepts creation grants from Mattrax Cloud Services. Each one is accepted when `any_account` is true or `MATTRAX_TENANT_CREATORS` names its Mattrax account; otherwise it is refused with `creator-not-allowed`.
    pub services: bool,
    /// Whether every Mattrax account may create tenants (`services` in `MATTRAX_TENANT_CREATORS`).
    pub any_account: bool,
    /// Whether `MATTRAX_TENANT_CREATORS` lists a setup secret (`secret:`), which creates tenants without a Mattrax account.
    pub secret: bool,
}

/// The server's version, the state of its dependencies, and how it uses Cloud Services.
#[derive(Debug, Serialize, Deserialize, Type)]
pub struct Health {
    pub version: Version,
    pub storage: HealthStatus,
    /// State of the metadata database.
    pub depot: HealthStatus,
    pub services: ServicesHealth,
    /// Who may create tenants. Creation is off when `services` and `secret` are both false.
    pub tenant_creation: TenantCreation,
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
    With<(), (Public,)>,
> = Endpoint::get("getHealth", "/health")
    .annotate(OpenAPI::Summary("Check server health"))
    .annotate(OpenAPI::Description(
        "Reports the server version, whether file storage and the metadata database are reachable, the state of the connection to Mattrax Cloud Services with the server key's ID, and who may create tenants. Does not require authentication.",
    ))
    .responses(Response::new().annotate(OpenAPI::Description(
        "The server and its dependencies are healthy.",
    )))
    .errors(Response::new().annotate(OpenAPI::Description(
        "A dependency is unavailable.",
    )))
    .annotate(OpenAPI::Transform(apply_openapi_errors))
    .annotate(OpenAPI::AdditionalSchemas(ERROR_SCHEMAS));

/// Path addressing one tenant.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TenantPath {
    pub tenant: TenantId,
}

/// Which records a list includes, by soft-delete state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ListState {
    /// Records that are not deleted.
    #[default]
    Active,
    /// Soft-deleted records only.
    Deleted,
    /// Active and soft-deleted records.
    All,
}

/// Filters for listing tenants.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct ListTenantsQuery {
    /// Which tenants to list. `deleted` lists soft-deleted tenants that can still be restored. Defaults to `active`.
    pub state: Option<ListState>,
}

/// A tenant the caller can reach, with what the caller may do in it.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TenantEntry {
    #[serde(flatten)]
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
    /// A creation grant from Mattrax Cloud Services: an ES256 JWT with `typ: mattrax-tenant-grant+jwt` for a Mattrax account. Send this or `setup_secret`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant: Option<String>,
    /// The operator's setup secret, whose SHA-256 `MATTRAX_TENANT_CREATORS` lists as `secret:<hex>`. Send this or `grant`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_secret: Option<String>,
    /// The genesis configuration, a resolved configuration with no secrets or files whose `tenant.id` is `tenant_id`. Required with a setup secret. With a services grant it defaults to granting the Mattrax account `administrator` through `provider: mattrax`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<ResolvedConfig>,
}

/// A tenant as its administrators see it.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TenantView {
    #[serde(flatten)]
    pub tenant: Tenant,
    /// The permission names the caller holds in this tenant.
    pub permissions: Vec<String>,
    /// Problems with the tenant's current state.
    pub warnings: Vec<Issue>,
    /// The tenant's use of Mattrax Cloud Services.
    pub services: TenantServices,
}

pub const LIST_TENANTS: OkRoute<
    Input<(), ListTenantsQuery>,
    TenantList,
    With<Tenants, (Session,)>,
> = described(
    Endpoint::get("listTenants", "/tenants"),
    "List tenants",
    "Lists the tenants the signed-in caller has any permission in, with those permissions. Soft-deleted tenants are listed only with `state=deleted` or `state=all`, evaluated under their last active configuration.",
    "The tenants.",
);

pub const CREATE_TENANT: CreatedRoute<
    Input<(), (), (), Json<CreateTenantRequest>>,
    Tenant,
    With<Tenants, (Public,)>,
> = described(
    Endpoint::post("createTenant", "/tenants"),
    "Create a tenant",
    "Creates a tenant with a genesis deployment, authorised by the setup secret or creation grant in the body rather than a session. A setup secret needs `config`; a services grant defaults to granting its Mattrax account administrator. Retrying with the same `tenant_id` and creator returns the existing tenant. Returns `403 tenant-creation-off` when `MATTRAX_TENANT_CREATORS` is `none`, and `403 creator-not-allowed` when it doesn't allow a services grant's Mattrax account.",
    "The created tenant.",
);

pub const GET_TENANT: OkRoute<Input<TenantPath>, TenantView, With<Tenants, (InTenant<Admin>,)>> =
    described(
        Endpoint::get("getTenant", "/tenants/:tenant"),
        "Get a tenant",
        "Returns the tenant, the caller's permissions in it and its warnings.",
        "The tenant.",
    );

pub const GET_TENANT_ENROLLMENT: OkRoute<
    Input<TenantPath>,
    TenantEnrollment,
    With<Tenants, (InTenant<Enroll>,)>,
> = described(
    Endpoint::get("getTenantEnrollment", "/tenants/:tenant/enrollment"),
    "Get enrollment options",
    "Returns the platforms enrollment is enabled on in the tenant's active deployment, and the Android key pin. Needs `devices:self-enroll` or `devices:manage`.",
    "The enrollment options.",
);

pub const DELETE_TENANT: OkRoute<
    Input<TenantPath>,
    Tenant,
    With<Tenants, (InTenant<TenantsWrite>,)>,
> = described(
    Endpoint::delete("deleteTenant", "/tenants/:tenant"),
    "Delete a tenant",
    "Soft-deletes a tenant. It can be restored until `restore_by`, after which a purge removes it permanently.",
    "The deleted tenant.",
);

pub const RESTORE_TENANT: OkRoute<
    Input<TenantPath>,
    Tenant,
    With<Tenants, (InDeletedTenant<TenantsWrite>,)>,
> = described(
    Endpoint::post("restoreTenant", "/tenants/:tenant/restore"),
    "Restore a tenant",
    "Restores a soft-deleted tenant under its last active configuration, before its `restore_by` time.",
    "The restored tenant.",
);

/// Path addressing a signed blob URL.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct BlobPath {
    /// Signed token from an upload or download target.
    pub token: String,
}

pub const UPLOAD_BLOB: NoContentRoute<Input<BlobPath, (), (), Body>, With<Internal, (Public,)>> =
    described(
        Endpoint::put("uploadBlob", "/blobs/:token").annotate(OpenAPI::Exclude(true)),
        "Upload a file to a signed URL",
        "Receives a file or part uploaded to a presigned URL. Only used when the server stores files on its local filesystem. The token in the path authorises the request.",
        "The file was stored.",
    );

pub const DOWNLOAD_BLOB: OkRoute<Input<BlobPath>, Bytes<Vec<u8>>, With<Internal, (Public,)>> =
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
    /// The tenant's resolved configuration. The files it references are uploaded after the deployment is created.
    pub config: ResolvedConfig,
    /// Note describing the change, such as a commit message.
    pub message: Option<String>,
}

/// Path addressing one deployment.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct DeploymentPath {
    pub tenant: TenantId,
    pub deployment: DeploymentId,
}

/// Paging for listing deployments.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct ListDeploymentsQuery {
    /// Maximum number of deployments to return, from 1 to 100. Defaults to 20.
    pub limit: Option<u32>,
    /// The `next_cursor` from the previous page.
    pub cursor: Option<DeploymentId>,
}

/// A page of deployments, newest first.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct DeploymentList {
    pub items: Vec<Deployment>,
    /// Cursor for the next page. Absent on the last page.
    pub next_cursor: Option<DeploymentId>,
}

/// Request to approve a deployment.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct ApproveDeploymentRequest {
    /// Approve even if the deployment has warnings, such as a stale base. Defaults to `false`.
    pub force: Option<bool>,
}

/// A draft deployment and the uploads its files need.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct DeploymentUploads {
    pub id: DeploymentId,
    /// Files the configuration references that the server already stores with the requested size. Nothing to upload.
    pub existing: Vec<FileInfo>,
    /// One target per file the configuration references that the server does not store. Multipart targets carry every part URL.
    pub uploads: Vec<UploadTarget>,
}

/// Files a committed deployment references, to download.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateDeploymentDownloadsRequest {
    pub sha256: Vec<Sha256>,
}

/// Where to download the requested files.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateDeploymentDownloadsResponse {
    /// One presigned URL per file.
    pub downloads: Vec<DownloadTarget>,
}

pub const CREATE_DEPLOYMENT: CreatedRoute<
    Input<TenantPath, (), (), Json<CreateDeploymentRequest>>,
    DeploymentUploads,
    With<Deployments, (InTenant<DeploymentsWrite>,)>,
> = described(
    Endpoint::post("createDeployment", "/tenants/:tenant/deployments"),
    "Create a deployment",
    "Validates the configuration and creates a draft deployment with a new ID. Its secrets are pinned to the versions that are current now. The response lists the files the configuration references that the server doesn't store, with an upload target for each. Upload them, then commit the draft: drafts are never listed, read or approved, and expire 24 hours after they are created if they are not committed.",
    "The draft deployment and the uploads it needs.",
);

pub const REFRESH_DEPLOYMENT_UPLOADS: OkRoute<
    Input<DeploymentPath>,
    DeploymentUploads,
    With<Deployments, (InTenant<DeploymentsWrite>,)>,
> = described(
    Endpoint::post(
        "refreshDeploymentUploads",
        "/tenants/:tenant/deployments/:deployment/uploads",
    ),
    "Refresh a draft's uploads",
    "Returns fresh upload targets for the draft's files that the server does not store, such as when an upload target expired or an upload was discarded. Repeating it is safe. Fails for a committed or expired draft.",
    "The draft's uploads.",
);

pub const COMMIT_DEPLOYMENT: OkRoute<
    Input<DeploymentPath>,
    Deployment,
    With<Deployments, (InTenant<DeploymentsWrite>,)>,
> = described(
    Endpoint::post(
        "commitDeployment",
        "/tenants/:tenant/deployments/:deployment/commit",
    ),
    "Commit a deployment",
    "Checks that every file the draft references is stored with its size and hash, then makes the draft a pending deployment. Fails with `missing-files` and the missing files in `issues` until they are uploaded. The secrets are not checked again: they were pinned when the draft was created.",
    "The committed deployment, pending approval.",
);

pub const CREATE_DEPLOYMENT_DOWNLOADS: OkRoute<
    Input<DeploymentPath, (), (), Json<CreateDeploymentDownloadsRequest>>,
    CreateDeploymentDownloadsResponse,
    With<Deployments, (InTenant<DeploymentsRead>,)>,
> = described(
    Endpoint::post(
        "createDeploymentDownloads",
        "/tenants/:tenant/deployments/:deployment/downloads",
    ),
    "Get a deployment's file download URLs",
    "Returns a presigned download URL for each requested file that the committed deployment references. Files that other deployments reference but this one doesn't are refused.",
    "Download URLs for the files.",
);

pub const LIST_DEPLOYMENTS: OkRoute<
    Input<TenantPath, ListDeploymentsQuery>,
    DeploymentList,
    With<Deployments, (InTenant<DeploymentsRead>,)>,
> = described(
    Endpoint::get("listDeployments", "/tenants/:tenant/deployments"),
    "List deployments",
    "Lists the tenant's deployments, newest first, each with its status and activation log.",
    "A page of deployments.",
);

pub const GET_DEPLOYMENT: OkRoute<
    Input<DeploymentPath>,
    DeploymentDetail,
    With<Deployments, (InTenant<DeploymentsRead>,)>,
> = described(
    Endpoint::get("getDeployment", "/tenants/:tenant/deployments/:deployment"),
    "Get a deployment",
    "Returns one deployment, including the names of its secrets and the files it references.",
    "The deployment.",
);

/// A deployment's configuration as JSON, or as the YAML a tenant repository holds when the request
/// accepts `application/yaml`.
pub type DeploymentConfigBody = Representations<(Json<ResolvedConfig>, Yaml<serde_json::Value>)>;

pub const GET_DEPLOYMENT_CONFIG: OkRoute<
    Input<DeploymentPath>,
    DeploymentConfigBody,
    With<Deployments, (InTenant<DeploymentsRead>,)>,
> = described(
    Endpoint::get(
        "getDeploymentConfig",
        "/tenants/:tenant/deployments/:deployment/config",
    ),
    "Get a deployment's configuration",
    "Returns the resolved configuration stored in a deployment as JSON. With `Accept: application/yaml` it returns the `mattrax.yaml` a tenant repository holds instead: defaults and empty values are left out, and `tenant.id` and `tenant.server` are removed, since the client writes those.",
    "The resolved configuration, as JSON or, with `Accept: application/yaml`, as YAML.",
);

pub const APPROVE_DEPLOYMENT: OkRoute<
    Input<DeploymentPath, (), (), Json<ApproveDeploymentRequest>>,
    Deployment,
    With<Deployments, (InTenant<DeploymentsApprove>,)>,
> = described(
    Endpoint::post(
        "approveDeployment",
        "/tenants/:tenant/deployments/:deployment/approve",
    ),
    "Approve a deployment",
    "Activates the deployment: it becomes the tenant's active version, its access rules and domain take effect, and devices receive it. Approving an earlier deployment is a rollback. Fails with `approver-locked-out` if the caller would lose access or `deployments:approve` under the new configuration, and `force` can't override that. Warnings need `force`.",
    "The activated deployment.",
);

/// Path addressing one domain of a tenant.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct DomainPath {
    pub tenant: TenantId,
    pub domain: String,
}

/// Which management host to check a domain's records for.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct DomainStatusQuery {
    /// A management host to check, instead of the active configuration's when that configuration names the same domain.
    pub management_host: Option<String>,
}

/// The type of a DNS record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "UPPERCASE")]
pub enum DnsRecordType {
    Txt,
    Cname,
}

/// What a DNS record is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum DnsRecordPurpose {
    /// Proves the tenant controls the domain.
    Verification,
    /// Points Windows discovery at the management host.
    WindowsDiscovery,
    /// Points Android work-email discovery at the management host.
    AndroidDiscovery,
    /// Points a custom management host at the domain target.
    Management,
}

/// Whether a DNS record is in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum DnsRecordState {
    /// The record has the expected value.
    Ok,
    /// No record exists.
    Missing,
    /// Records exist, but none has the expected value.
    Mismatch,
    /// The lookup failed.
    Unknown,
}

/// A DNS record a domain needs, and what the resolver answers for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DnsRecordStatus {
    pub name: String,
    pub record_type: DnsRecordType,
    /// The value the record needs: the tenant's verification text, or the host a CNAME points at.
    pub value: String,
    pub purpose: DnsRecordPurpose,
    pub status: DnsRecordState,
    /// The values the resolver returned.
    pub found: Vec<String>,
}

/// A DNS provider's one-click setup for Mattrax.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DomainConnect {
    pub provider_name: String,
    /// Where to send the person to apply Mattrax's records.
    pub apply_url: String,
}

/// A domain's records and their live status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DomainStatus {
    pub domain: String,
    /// Whether the tenant's active configuration claims this domain and it was verified.
    pub verified: bool,
    /// Whether the operator vouches for this domain, so its verification record isn't needed.
    pub trusted: bool,
    pub records: Vec<DnsRecordStatus>,
    pub domain_connect: Option<DomainConnect>,
}

/// A tenant's management URL and the DNS its active configuration's domain needs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DomainsView {
    /// The origin devices reach the tenant on.
    pub management_url: String,
    /// The origin the tenant reaches on when it has no custom management host.
    pub default_management_url: String,
    /// The hostname custom hostnames point at with a CNAME.
    pub target: String,
    pub domain: Option<DomainStatus>,
}

pub const GET_DOMAINS: OkRoute<
    Input<TenantPath>,
    DomainsView,
    With<Domains, (InTenant<DeploymentsRead>,)>,
> = described(
    Endpoint::get("getDomains", "/tenants/:tenant/domains"),
    "Get the tenant's domains",
    "Returns the tenant's management URL and, for the domain of its active configuration, the DNS records that domain needs with their live status and the Domain Connect setup when its DNS provider offers one.",
    "The tenant's management URL and domain.",
);

pub const GET_DOMAIN_STATUS: OkRoute<
    Input<DomainPath, DomainStatusQuery>,
    DomainStatus,
    With<Domains, (InTenant<DeploymentsRead>,)>,
> = described(
    Endpoint::get("getDomainStatus", "/tenants/:tenant/domains/:domain"),
    "Get a domain's DNS status",
    "Returns the DNS records a domain needs for this tenant, with their live status, so the records can be in place before a deployment claims the domain. Pass management_host to check a custom management host, which must be the domain or under it.",
    "The domain's records and their status.",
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
    /// Which secrets to list. `deleted` lists soft-deleted secrets only, `all` lists them with active ones. Defaults to `active`.
    pub state: Option<ListState>,
}

/// The tenant's secrets. Values are never returned.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SecretList {
    pub items: Vec<SecretInfo>,
}

/// The value to store in a new secret version.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct CreateSecretVersionRequest {
    /// The secret value. It is encrypted at rest and cannot be read back.
    pub value: String,
}

pub const LIST_SECRETS: OkRoute<
    Input<TenantPath, ListSecretsQuery>,
    SecretList,
    With<Secrets, (InTenant<SecretsRead>,)>,
> = described(
    Endpoint::get("listSecrets", "/tenants/:tenant/secrets"),
    "List secrets",
    "Lists the tenant's secrets and their latest versions. Soft-deleted secrets are left out unless `state` is `deleted` or `all`. Values are never returned.",
    "The secrets.",
);

pub const GET_SECRET: OkRoute<
    Input<SecretPath>,
    SecretDetail,
    With<Secrets, (InTenant<SecretsRead>,)>,
> = described(
    Endpoint::get("getSecret", "/tenants/:tenant/secrets/:name"),
    "Get a secret",
    "Returns the secret with every version it has, when and by whom each was created and deleted, and the deployments that reference each version. Values are never returned.",
    "The secret.",
);

pub const CREATE_SECRET_VERSION: CreatedRoute<
    Input<SecretPath, (), (), Json<CreateSecretVersionRequest>>,
    SecretVersionInfo,
    With<Secrets, (InTenant<SecretsWrite>,)>,
> = described(
    Endpoint::post(
        "createSecretVersion",
        "/tenants/:tenant/secrets/:name/versions",
    ),
    "Create a secret version",
    "Appends a new immutable version to a secret, creating the secret if it does not exist. Existing deployments keep using the versions they reference. The response identifies the new version to reference in configuration.",
    "The new secret version.",
);

pub const DELETE_SECRET: NoContentRoute<
    Input<SecretPath>,
    With<Secrets, (InTenant<SecretsWrite>,)>,
> = described(
    Endpoint::delete("deleteSecret", "/tenants/:tenant/secrets/:name"),
    "Delete a secret",
    "Soft-deletes a secret so new deployments cannot reference it. Versions that existing deployments reference are kept until no deployment uses them.",
    "The secret was deleted.",
);

public_group!(Devices, "Devices", V1);

/// How an Android device is managed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type, StoredState)]
#[serde(rename_all = "snake_case")]
pub enum DeviceMode {
    /// Mattrax manages the whole device.
    DeviceOwner,
    /// Mattrax manages a work profile on a personal device.
    WorkProfile,
}

/// A server-initiated action on a device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceAction {
    pub id: CommandId,
    #[serde(flatten)]
    pub action_type: DeviceActionType,
    /// Where the action is in its lifecycle. The timestamps below record when each stage happened.
    pub state: DeviceActionState,
    pub requested_at: Timestamp,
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type, StoredState)]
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
    pub id: DeviceId,
    pub platform: DevicePlatform,
    /// Where the device is in its management lifecycle.
    pub state: DeviceState,
    pub enrolled_at: Timestamp,
    pub last_check_in_at: Option<Timestamp>,
    /// Whether the device has applied the active deployment, and why it has not.
    pub compliance: Compliance,
    /// Actions for the device that have not completed, failed or been cancelled.
    pub pending_actions: u32,
    /// The most recent error the device reported.
    pub last_error: Option<String>,
    /// Display name. Absent when the device has not reported a name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Whether a device has applied the active deployment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct Compliance {
    /// True when the device has applied the active deployment. Equivalent to `issues` being empty.
    pub converged: bool,
    /// Why the device has not converged. Empty when `converged` is true.
    pub issues: Vec<Issue>,
}

/// The certificate a device uses to authenticate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceCertificateInfo {
    pub certificate_id: CertificateId,
    pub serial: String,
    pub issued_at: Timestamp,
    pub expires_at: Timestamp,
    pub revoked_at: Option<Timestamp>,
}

/// Everything about one device.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceDetail {
    #[serde(flatten)]
    pub summary: DeviceSummary,
    /// Facts the device reported about itself. Shown for information only and never trusted for authorisation.
    pub facts: DeviceFacts,
    /// Details specific to the device's platform.
    pub platform_details: DevicePlatformDetails,
    pub declarations: Vec<DeclarationReport>,
    pub certificate: Option<DeviceCertificateInfo>,
    /// The person the device is recorded against. Absent for shared devices.
    pub user: Option<Actor>,
    /// Actions this device currently supports.
    pub available_actions: Vec<DeviceActionKind>,
    /// Whether the device is no longer managed, so `DELETE /devices/:id` removes it. A managed device is refused until it unenrolls.
    pub removable: bool,
}

/// Facts a device reported about itself, common to every platform.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceFacts {
    /// The operating system family, such as `android`, `ios` or `macos`.
    #[serde(default)]
    pub os: Option<String>,
    /// The operating system version, such as `15` or `18.1`.
    #[serde(default)]
    pub os_version: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub serial_number: Option<String>,
}

/// Details specific to one platform.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DevicePlatformDetails {
    Android {
        /// How Mattrax manages the device.
        mode: DeviceMode,
        /// The Android API level the device reported.
        sdk_int: Option<u32>,
        /// The management mode the device reported.
        management_mode: Option<String>,
        /// Management features the device supports.
        capabilities: Vec<String>,
        /// Manifest token the device reported on its last sync.
        manifest_token: Option<Sha256>,
        /// Manifest token of the active deployment. Absent when it has no Android policies.
        desired_manifest_token: Option<Sha256>,
    },
    Apple {
        /// Apple device UDID.
        udid: String,
        /// Whether the device is supervised, when reported.
        supervised: Option<bool>,
    },
}

/// Filters and paging for listing devices.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct ListDevicesQuery {
    /// Only return devices on this platform.
    pub platform: Option<DevicePlatform>,
    /// Only return devices managed in this mode.
    pub mode: Option<DeviceMode>,
    /// Only return devices in this state.
    pub state: Option<DeviceState>,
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
    pub device: DeviceId,
}

/// Filters and paging for listing a device's actions.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct ListDeviceActionsQuery {
    /// Only return actions in this state.
    pub state: Option<DeviceActionState>,
    /// Maximum number of actions to return, from 1 to 100. Defaults to 20.
    pub limit: Option<u32>,
    /// The `next_cursor` from the previous page.
    pub cursor: Option<String>,
}

/// A page of a device's actions, newest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceActionList {
    pub items: Vec<DeviceAction>,
    /// Cursor for the next page. Absent on the last page.
    pub next_cursor: Option<String>,
}

/// Path addressing one device action.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DeviceActionPath {
    pub tenant: TenantId,
    pub device: DeviceId,
    pub action: CommandId,
}

pub const LIST_DEVICES: OkRoute<
    Input<TenantPath, ListDevicesQuery>,
    DeviceList,
    With<Devices, (InTenant<DevicesRead>,)>,
> = described(
    Endpoint::get("listDevices", "/tenants/:tenant/devices"),
    "List devices",
    "Lists the tenant's managed devices, optionally filtered by mode, state or search text.",
    "A page of devices.",
);

pub const LIST_DEVICE_ACTIONS: OkRoute<
    Input<DevicePath, ListDeviceActionsQuery>,
    DeviceActionList,
    With<Devices, (InTenant<DevicesRead>,)>,
> = described(
    Endpoint::get(
        "listDeviceActions",
        "/tenants/:tenant/devices/:device/actions",
    ),
    "List device actions",
    "Lists a device's actions, newest first, optionally filtered by state. The macOS PIN is never included; get the action to read it.",
    "A page of device actions.",
);

pub const GET_DEVICE: OkRoute<
    Input<DevicePath>,
    DeviceDetail,
    With<Devices, (InTenant<DevicesRead>,)>,
> = described(
    Endpoint::get("getDevice", "/tenants/:tenant/devices/:device"),
    "Get a device",
    "Returns a device's management state, reported facts, declaration states and certificate.",
    "The device.",
);

pub const CREATE_DEVICE_ACTION: CreatedRoute<
    Input<DevicePath, (), (), Json<DeviceActionType>>,
    DeviceAction,
    With<Devices, (InTenant<DevicesManage>,)>,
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
    With<Devices, (InTenant<DevicesManage>,)>,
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
    With<Devices, (InTenant<DevicesManage>,)>,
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
    With<Devices, (InTenant<DevicesManage>,)>,
> = described(
    Endpoint::delete("deleteDevice", "/tenants/:tenant/devices/:device"),
    "Remove a device",
    "Deletes a device record that is no longer managed, along with its actions, certificates and platform data.",
    "The device was removed.",
);

/// Path addressing one audit event of a tenant.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AuditEventPath {
    pub tenant: TenantId,
    pub event: AuditEventId,
}

/// Filter and paging for listing audit events.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct ListAuditEventsQuery {
    /// The filter, in the audit query syntax, such as `kind:device.* outcome:failure after:-24h`. Terms are ANDed; `OR`, parentheses and a leading `-` group and negate them. Empty matches every event.
    pub q: Option<String>,
    /// The `next_cursor` from the previous page.
    pub cursor: Option<String>,
    /// Maximum number of events to return, from 1 to 500. Defaults to 100; larger values are clamped to 500.
    pub limit: Option<u32>,
}

/// A page of audit events, newest first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AuditPage {
    pub items: Vec<AuditEvent>,
    /// Cursor for the next page. Absent on the last page.
    pub next_cursor: Option<String>,
}

/// The filter for an audit event stream.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct StreamAuditEventsQuery {
    /// The filter, in the same syntax as listing. Empty streams every event.
    pub q: Option<String>,
}

/// Where an audit query stopped parsing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AuditQueryIssue {
    /// The byte offset in the query where the problem starts.
    pub position: u32,
    /// What is wrong with the query.
    pub message: String,
    /// The closest valid spelling, such as `kind` for `knd`.
    pub suggestion: Option<String>,
}

pub const LIST_AUDIT_EVENTS: OkRoute<
    Input<TenantPath, ListAuditEventsQuery>,
    AuditPage,
    With<Audit, (InTenant<AuditRead>,)>,
> = described(
    Endpoint::get("listAuditEvents", "/tenants/:tenant/audit"),
    "List audit events",
    "Lists the tenant's audit events, newest first. `q` filters them: `key:value` terms match fields such as `kind:device.*`, `outcome:failure`, `actor.email:*@acme.com`, `ip:10.0.0.0/8`, `country:AU`, `after:-24h`, `device:<id>` and `deployment:<id>`; a bare word matches the event's summary. Terms are ANDed, `OR` and parentheses group them, and `-` negates a term. An invalid query fails with `invalid-audit-query`, and `query` gives its position. Reads of the audit log are not recorded in it. The syntax and event kinds are at https://mattrax.app/docs/management/audit-log.",
    "A page of audit events.",
);

pub const GET_AUDIT_EVENT: OkRoute<
    Input<AuditEventPath>,
    AuditEvent,
    With<Audit, (InTenant<AuditRead>,)>,
> = described(
    Endpoint::get("getAuditEvent", "/tenants/:tenant/audit/:event"),
    "Get an audit event",
    "Returns one audit event of the tenant, with its actor, origin, outcome and the change it records. An event of another tenant is not found. See https://mattrax.app/docs/management/audit-log for the event kinds.",
    "The audit event.",
);

pub const STREAM_AUDIT_EVENTS: OkRoute<
    Input<TenantPath, StreamAuditEventsQuery>,
    Sse<AuditEvent, Problem>,
    With<Audit, (InTenant<AuditRead>,)>,
> = described(
    Endpoint::get("streamAuditEvents", "/tenants/:tenant/audit/stream"),
    "Stream audit events",
    "Streams the tenant's audit events matching `q` as server-sent events as they're committed. Each event's `id` is the audit event's ID. The stream polls the log about once a second and reads from 10 seconds behind the newest event it has sent, so an event committed late still arrives. A connection sends each event once, and remembers the events it sent only for that window, so an event committed more than 10 seconds after a later event can arrive after it. To resume, reconnect with `Last-Event-ID` set to the last event received: the events that sort after it are sent, from 10 seconds before it. An unknown ID starts the stream from 10 seconds ago. Access is checked on every poll against the tenant's current access rules, so a new activation that removes the caller's access ends the stream. A bearer or Mattrax SSO token ends it at its `exp`. When the caller loses access or its token expires, the stream ends with a `ruse/failure` event carrying the problem, such as `session-revoked`, `session-expired`, `token-expired`, `not-allowed`, `insufficient-permission` or `tenant-not-found`. An invalid `q` is refused with `invalid-audit-query` before the stream starts. Comment lines keep the connection open. The syntax is the same as listing; see https://mattrax.app/docs/management/audit-log.",
    "The audit events as server-sent events.",
);

/// The platforms devices can enroll on in a tenant. Returned only to a signed-in
/// caller who may enroll devices there.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TenantEnrollment {
    /// Whether Android enrollment is enabled in the tenant's active deployment.
    pub android: bool,
    /// Base64url SHA-256 pin of the server's management key, which the Mattrax
    /// app checks before enrolling. Present when Android enrollment is enabled.
    pub android_key_pin: Option<String>,
    /// Whether Apple enrollment is enabled in the tenant's active deployment.
    pub apple: bool,
}

public_group!(Auth, "Auth", V1);

/// Which sign-in options a tenant offers, or the server without a tenant.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct SignInProvidersQuery {
    /// The tenant whose providers to list. Omit for the providers that sign in without a tenant: `mattrax` when Cloud Services is on.
    pub tenant: Option<TenantId>,
    /// An email address whose domain selects the tenant when `tenant` is absent. A verified `tenant.domain` match returns that tenant's providers and branding; without one the tenantless providers are returned. Ignored when `tenant` is set.
    pub email: Option<String>,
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
    /// `mattrax` for Mattrax SSO, or the tenant provider's `id`.
    pub id: String,
    /// Name shown on the sign-in screen.
    pub name: String,
    pub protocol: SignInProtocol,
    /// The provider's identity key, as sessions through it report `provider`: `oidc:{issuer}#{client_id}` or `saml:…`.
    pub identity: String,
}

/// A tenant as its sign-in and enrollment pages show it.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TenantBranding {
    /// The tenant's name.
    pub name: String,
    /// Where to load the tenant's icon from. Absent without an icon. The URL expires after 15 minutes.
    pub icon_url: Option<String>,
    /// Who users contact for help. Absent when the tenant doesn't set it, or its secrets can't be read.
    pub support: Option<TenantSupport>,
}

/// Who users contact for help.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct TenantSupport {
    /// Name shown to users who need help.
    pub name: String,
    /// Address users can write to.
    pub email: String,
}

/// The sign-in options for a tenant, or without one.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SignInProvidersResponse {
    pub providers: Vec<SignInProvider>,
    /// The tenant whose providers these are. Absent when no tenant was named or matched.
    pub tenant_id: Option<TenantId>,
    /// The tenant's branding. Absent without a tenant.
    pub tenant: Option<TenantBranding>,
}

/// Starts a sign-in through one provider.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct SsoStartRequest {
    /// `mattrax`, or a tenant provider's `id` from `GET /api/v1/auth/providers`.
    pub provider: String,
    /// The tenant. Required for a tenant provider. For `mattrax`, the tenant whose login page the sign-in began at, if any.
    pub tenant: Option<TenantId>,
    /// Path on this server to return to after signing in. Must be on the same origin.
    pub return_to: String,
    /// The handoff this sign-in serves, if any.
    pub handoff: Option<String>,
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
    /// The identity the session signed in as.
    pub actor: Actor,
    /// When the claims were last checked with the provider.
    pub claims_checked_at: Timestamp,
}

/// What a handoff is for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum HandoffSubject {
    /// A terminal running `mttx`.
    Cli,
    /// An Android device enrolling.
    Android {
        /// The device's model.
        model: String,
        /// The device's operating system.
        os: String,
    },
}

/// The tenant a handoff is for.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct HandoffTenant {
    pub id: TenantId,
    pub name: String,
}

/// What a handoff page shows.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct HandoffContext {
    pub subject: HandoffSubject,
    /// The tenant the handoff is for. Absent for a tenantless sign-in, such as `mttx init`.
    pub tenant: Option<HandoffTenant>,
    /// Sign-in options for this handoff.
    pub providers: Vec<SignInProvider>,
    /// The identity the browser signed in as, after sign-in. Only returned to the browser that started the sign-in.
    pub signed_in: Option<Actor>,
    /// When the handoff request started.
    pub started_at: Timestamp,
    /// When the handoff stops working.
    pub expires_at: Timestamp,
}

/// Which people may use an Android device, chosen when the sign-in is confirmed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum DeviceOwnership {
    /// The device belongs to the person who signed in.
    #[serde(rename = "self")]
    SelfOwned,
    /// The device is shared.
    Shared,
}

/// The request to confirm a handoff. The person types the code shown on the terminal or device.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct ConfirmHandoffRequest {
    /// The code shown by the terminal or the device.
    pub user_code: String,
    /// For Android, whether the device is the person's or shared.
    pub ownership: Option<DeviceOwnership>,
}

/// The request to deny a handoff. The person types the same code as for confirming it.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct DenyHandoffRequest {
    /// The code shown by the terminal or the device.
    pub user_code: String,
}

/// The result of confirming or denying a handoff.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum HandoffOutcome {
    Confirmed,
    Denied,
}

/// The handoff to show or decide.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct HandoffPath {
    pub handoff: String,
}

/// The device authorization request, for `POST /oauth/device_authorization`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, Type)]
pub struct DeviceAuthorizationRequest {
    /// The tenant to sign in to. Omit to sign in to the server only.
    pub tenant: Option<TenantId>,
}

/// The token response for a granted device sign-in: a DPoP-bound access token
/// and the identity it was issued for, so the caller needs no session lookup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct TokenResponse {
    /// The access token, bound to the DPoP key that polled for it.
    pub access_token: String,
    /// Always `DPoP`.
    pub token_type: String,
    /// The identity the session was issued for.
    pub actor: Actor,
}

/// The device authorization response (RFC 8628).
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct DeviceAuthorization {
    /// Secret the CLI polls `POST /oauth/token` with.
    pub device_code: String,
    /// Code the terminal shows and the person types in the browser.
    pub user_code: String,
    /// Where the person goes to confirm the sign-in.
    pub verification_uri_complete: String,
    /// Seconds until the request expires.
    pub expires_in: u64,
    /// Seconds between polls.
    pub interval: u64,
}

pub const GET_AUTH_PROVIDERS: OkRoute<
    Input<(), SignInProvidersQuery>,
    SignInProvidersResponse,
    With<Auth, (Public,)>,
> = described(
    Endpoint::get("getAuthProviders", "/auth/providers"),
    "List sign-in options",
    "Lists the ways to sign in to a tenant, without a tenant (`mattrax` when Cloud Services is on), or for the tenant whose verified `tenant.domain` matches the `email` address's domain. Tenant token providers aren't listed. Each provider carries its identity key.",
    "The sign-in options.",
);

pub const POST_SSO_START: OkRoute<
    Input<(), (), (), Accepts<SsoStartRequest, (codec::Form, codec::Json)>>,
    Body,
    With<Internal, (Public,)>,
> = described(
    Endpoint::post("postSsoStart", "/auth/sso/start")
        .annotate(OpenAPI::Override(INTERNAL_OPERATION)),
    "Start a sign-in",
    "Redirects the browser to the identity provider. Takes the HTML form the sign-in page posts, or the same fields as JSON. Requires a same-origin `Origin` header, so a cross-site page can't start a sign-in.",
    "A redirect to the identity provider.",
);

pub const GET_SSO_CALLBACK: OkRoute<Input<(), SsoCallbackQuery>, Body, With<Protocol, (Public,)>> =
    described(
        Endpoint::get("getSsoCallback", "/auth/sso/callback"),
        "Receive an OpenID Connect response",
        "OpenID Connect redirect URI. Verifies the response and redirects onwards. Creates a session, or records the identity for a handoff.",
        "A redirect after signing in.",
    );

pub const POST_SSO_ACS: OkRoute<Input<(), (), (), Body>, Body, With<Protocol, (Public,)>> =
    described(
        Endpoint::post("postSsoAcs", "/auth/sso/acs"),
        "Receive a SAML response",
        "SAML assertion consumer service. Verifies the signed response for a sign-in this server started, then redirects onwards.",
        "A redirect after signing in.",
    );

pub const GET_SSO_METADATA: OkRoute<Input, Body, With<Protocol, (Public,)>> = described(
    Endpoint::get("getSsoMetadata", "/auth/sso/metadata"),
    "Get SAML service provider metadata",
    "The SAML metadata for this server. Its entity ID is this URL. Register it with each identity provider.",
    "The SAML metadata XML.",
);

pub const GET_SESSION: OkRoute<Input, SessionInfo, With<Auth, (Session,)>> = described(
    Endpoint::get("getSession", "/auth/session"),
    "Get the current session",
    "Returns the identity the session signed in as, and when its claims were last checked with the provider.",
    "The session.",
);

pub const DELETE_SESSION: NoContentRoute<Input, With<Auth, (Session,)>> = described(
    Endpoint::delete("deleteSession", "/auth/session"),
    "Sign out",
    "Revokes the session the request used, whether it came from a cookie or a DPoP token. Doesn't sign out of the identity provider.",
    "The session was revoked.",
);

pub const GET_HANDOFF: OkRoute<Input<HandoffPath>, HandoffContext, With<Internal, (Public,)>> =
    described(
        Endpoint::get("getHandoff", "/handoffs/:handoff")
            .annotate(OpenAPI::Override(INTERNAL_OPERATION)),
        "Get a handoff",
        "Returns what the handoff page shows. Never returns the code, which the person types. After signing in, the browser that started the sign-in also sees the identity it signed in as.",
        "The handoff.",
    );

pub const CONFIRM_HANDOFF: OkRoute<
    Input<HandoffPath, (), (), Json<ConfirmHandoffRequest>>,
    HandoffOutcome,
    With<Internal, (Public,)>,
> = described(
    Endpoint::post("confirmHandoff", "/handoffs/:handoff/confirm")
        .annotate(OpenAPI::Override(INTERNAL_OPERATION)),
    "Confirm a handoff",
    "Confirms a terminal or device sign-in. Needs the handoff cookie from the browser that signed in, a same-origin `Origin` header and the code shown by the terminal or device. A wrong code denies the handoff.",
    "The outcome. `denied` when the code was wrong.",
);

pub const DENY_HANDOFF: OkRoute<
    Input<HandoffPath, (), (), Json<DenyHandoffRequest>>,
    HandoffOutcome,
    With<Internal, (Public,)>,
> = described(
    Endpoint::post("denyHandoff", "/handoffs/:handoff/deny")
        .annotate(OpenAPI::Override(INTERNAL_OPERATION)),
    "Deny a handoff",
    "Denies a terminal or device sign-in, so it can't be confirmed. Needs the handoff cookie from the browser that signed in, a same-origin `Origin` header and the code shown by the terminal or device.",
    "The outcome, `denied`.",
);

public_group!(OAuth, "OAuth", V1);

pub const POST_OAUTH_DEVICE_AUTHORIZATION: OkRoute<
    Input<(), (), (), Json<DeviceAuthorizationRequest>>,
    DeviceAuthorization,
    With<OAuth, (Public,)>,
> = described(
    Endpoint::post("oauthDeviceAuthorization", "/oauth/device_authorization"),
    "Start device authorization",
    "Starts the device authorization grant (RFC 8628) for `mttx`. Returns a code for the terminal to show and a URL for the person to confirm the sign-in.",
    "The device code, user code and verification URL.",
);

pub const POST_OAUTH_TOKEN: OkRoute<Input<(), (), (), Body>, Body, With<OAuth, (Public,)>> =
    described(
        Endpoint::post("oauthToken", "/oauth/token"),
        "Poll for a token",
        "Exchanges a confirmed device code (RFC 8628, `grant_type=urn:ietf:params:oauth:grant-type:device_code`) for a DPoP-bound access token. Takes a form-encoded body and a `DPoP` proof header.",
        "The issued token and the identity it was issued for.",
    );

public_group!(Apple, "Apple", V1);

/// Request to start an Apple APNs CSR signing request.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct StartAppleApnsRequest {
    /// The Apple ID the certificate will be created with.
    pub apple_id: String,
}

/// A signed APNs signing request. Mattrax Cloud Services signed it before this was returned.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct StartAppleApnsResponse {
    /// Identifier of the signing request, shown with the pending request in the APNs status.
    pub id: ApnsId,
    /// SHA-256 fingerprint of the certificate signing request, shown on the verification page.
    pub csr_fingerprint: String,
    /// The signed plist, base64 encoded. Upload it to Apple's push certificate portal.
    pub plist: String,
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

/// A signed APNs signing request that has not been imported yet.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct AppleApnsRequest {
    /// Identifier of the signing request.
    pub id: ApnsId,
    /// The Apple ID the certificate will be created with.
    pub apple_id: String,
    /// When the request was signed.
    pub created_at: Timestamp,
    /// The signed plist, base64 encoded. Upload it to Apple's push certificate portal.
    pub plist: String,
}

/// A tenant's Apple APNs status.
#[derive(Clone, Debug, Serialize, Deserialize, Type)]
pub struct AppleApnsStatus {
    /// Every imported certificate, newest first. The first is the one the server pushes with.
    pub certificates: Vec<AppleApnsCertificateSummary>,
    /// The latest signed request that has not been imported, if any.
    pub request: Option<AppleApnsRequest>,
    /// Warnings about the active certificate.
    #[serde(default)]
    pub warnings: Vec<Issue>,
}

pub const START_APPLE_APNS_REQUEST: CreatedRoute<
    Input<TenantPath, (), (), Json<StartAppleApnsRequest>>,
    StartAppleApnsResponse,
    With<Apple, (InTenant<ApnsWrite>,)>,
> = described(
    Endpoint::post(
        "startAppleApnsRequest",
        "/tenants/:tenant/apple/apns/requests",
    ),
    "Start an Apple APNs signing request",
    "Generates a tenant RSA key and CSR, has Mattrax Cloud Services sign the CSR over this replica's connection, and returns the signed plist. Nothing is stored unless signing succeeds. Fails with `503 services-unavailable` when the connection isn't open or Cloud Services can't sign.",
    "The signed plist.",
);

pub const IMPORT_APPLE_APNS_CERTIFICATE: CreatedRoute<
    Input<TenantPath, (), (), Json<ImportAppleApnsRequest>>,
    AppleApnsCertificateSummary,
    With<Apple, (InTenant<ApnsWrite>,)>,
> = described(
    Endpoint::post(
        "importAppleApnsCertificate",
        "/tenants/:tenant/apple/apns/certificates",
    ),
    "Import an Apple APNs certificate",
    "Validates the certificate against the pending signing request's key, or against `private_key`, and makes it the active certificate immediately: it becomes the first of `certificates`. Fails with `409 apns-topic-change` when the topic differs from the active certificate unless `force` is set.",
    "The imported certificate.",
);

pub const GET_APPLE_APNS: OkRoute<
    Input<TenantPath>,
    AppleApnsStatus,
    With<Apple, (InTenant<ApnsRead>,)>,
> = described(
    Endpoint::get("getAppleApns", "/tenants/:tenant/apple/apns"),
    "Get Apple APNs status",
    "Returns every imported APNs certificate, newest first (the first is the one in use), the latest signed request that hasn't been imported (with its signed plist) and warnings about the active certificate. Reads stored state only; nothing is sent to Mattrax Cloud Services.",
    "The APNs status.",
);
