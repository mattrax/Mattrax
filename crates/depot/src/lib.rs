//! The typed metadata depot: Mattrax's metadata in SQLite or MySQL.
//!
//! [`Depot`] runs each domain operation as one transaction. The SQL lives in
//! the `engine` module; `sql` holds the shared row and value helpers.

use std::error::Error as StdError;
use std::fmt;

use android_dm_declarations::PolicyId;
use mttx_domain::{
    Actor, Deployment, DeploymentVersion, Issue, SecretRef, SecretVersion, Sha256, Tenant,
    TenantId, Timestamp,
};

pub mod actions;
mod admission;
pub mod android;
pub mod apple;
pub mod device;
pub mod lifecycle;
pub mod machines;
pub use lifecycle::CommandState;
pub mod sql;

pub use engine::Depot;
mod engine;

pub use actions::{
    AppleStatus, DeviceActionCancelOutcome, DeviceActionCreateOutcome, DeviceActionCursor,
    DeviceActionListFilter, DeviceActionPage, DeviceActionRecord, DeviceDeleteOutcome,
    DevicePlatform, NewDeviceAction,
};
pub use admission::admit;
pub use android::{
    DeviceEnrollOutcome, DeviceListFilter, DeviceListPage, DeviceSyncOutcome, DeviceSyncUpdate,
    DeviceWake, NewDeviceEnrollment,
};
pub use apple::{
    ApnsCertificate, ApnsImportSource, ApnsState, AppleApnsRecord, AppleAuthenticateInput,
    AppleAuthenticateOutcome, AppleCaRecord, AppleCertificateBinding, AppleIssuedCertificateRecord,
    AppleTokenUpdateInput, AppleUserChannelRecord, NewAppleApnsRequest, NewAppleCa,
    NewAppleIssuedCertificate, NewAppleUserChannel,
};
pub use device::{
    Android, Apple, AppleFacts, Device, DeviceChange, DeviceState, EnrolledUser, Platform, Resume,
};

/// What an ephemeral write requires of the live value it replaces.
#[derive(Clone, Copy, Debug)]
pub enum Expect<'a> {
    /// No live value exists.
    Absent,
    /// The live value is exactly these bytes.
    Unchanged(&'a [u8]),
    /// Always.
    Any,
}

/// A tenant to create.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewTenant {
    /// Chosen by the client, a ULID.
    pub id: TenantId,
    pub name: String,
    pub created_at: Timestamp,
}

/// The outcome of creating a tenant.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum TenantCreate {
    Created(Tenant),
    /// The ID is taken. Carries who created the tenant, so the caller can tell a retry from a clash.
    Exists {
        created_by: Actor,
    },
}

/// A tenant as stored, including a soft-deleted one that purge hasn't removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TenantRecord {
    pub tenant: Tenant,
    /// Who created the tenant.
    pub created_by: Actor,
    /// The device allowance Cloud Services last answered, as JSON. `None` until it answers.
    pub services_allowance: Option<String>,
    /// Whether a purge has begun. A purging tenant can no longer be restored.
    pub purging: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewDeployment {
    /// Content hash of the resolved config, already written to storage.
    pub config: Sha256,
    pub message: Option<String>,
    /// The exact secret versions the deployment references.
    pub secrets: Vec<SecretRef>,
    /// The Android manifest the configuration compiles to, already stored, or
    /// none when the configuration has no Android policies.
    pub android_manifest: Option<Sha256>,
    /// Warnings recorded when the deployment was created.
    pub warnings: Vec<Issue>,
    /// Content hash of the compiled Apple bundle, already written to storage;
    /// none when the configuration has no Apple policies.
    pub apple_bundle: Option<Sha256>,
    /// Content hash of the compiled Windows bundle, already written to storage;
    /// none when the configuration has no Windows policies.
    pub windows_bundle: Option<Sha256>,
    /// Stable Android policy identity of each policy source key.
    pub policies: Vec<(String, PolicyId)>,
}

impl NewDeployment {
    /// A deployment of `config` with nothing else: no message, secrets, warnings or platform artifacts.
    pub fn of(config: Sha256) -> Self {
        Self {
            config,
            message: None,
            secrets: Vec::new(),
            android_manifest: None,
            warnings: Vec::new(),
            apple_bundle: None,
            windows_bundle: None,
            policies: Vec::new(),
        }
    }
}

/// A page request for deployments, newest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page {
    pub limit: u32,
    /// Start after this version (strictly smaller versions).
    pub cursor: Option<DeploymentVersion>,
}

/// One page of deployments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeploymentPage {
    pub items: Vec<Deployment>,
    pub next_cursor: Option<DeploymentVersion>,
}

/// The outcome of creating a deployment.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum DeploymentCreate {
    Created(Deployment),
    TenantNotFound,
    /// Secret references that are not the latest live version of an existing secret.
    /// Nothing was created.
    Rejected(Vec<SecretRejection>),
}

/// A secret reference a deployment may not use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretRejection {
    /// No live secret has this name.
    Missing(SecretRef),
    /// The reference is not the latest live version of its secret.
    Stale {
        reference: SecretRef,
        latest: SecretVersion,
    },
}

/// A deployment with the secret versions it references.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeploymentRecord {
    pub deployment: Deployment,
    pub secrets: Vec<SecretRef>,
}

/// What a deployment was compiled to: its stored configuration and the bundles built from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeploymentArtefacts {
    pub config: Sha256,
    pub android_manifest: Option<Sha256>,
    pub apple_bundle: Option<Sha256>,
    pub windows_bundle: Option<Sha256>,
}

/// What an activation changes, computed by the caller before the transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivationPlan {
    /// Activate even with warnings.
    pub force: bool,
    /// The configuration's `tenant.domain`, or `None` to clear it.
    pub domain: Option<String>,
    /// The configuration's `tenant.management_host`, or `None` to clear it.
    pub management_host: Option<String>,
    /// Warnings the caller found about this change. They block the activation
    /// like a deployment's own warnings, until `force` acknowledges them.
    pub warnings: Vec<Issue>,
}

/// The outcome of approving a deployment.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum DeploymentApprove {
    Approved(Deployment),
    NotFound,
    /// The deployment is the tenant's active version already.
    AlreadyActive,
    /// The deployment has warnings, including a stale base for a pending
    /// deployment, that must be acknowledged with `force`.
    Warnings(Vec<Issue>),
    /// Another tenant already uses this domain.
    DomainTaken,
}

/// Anything that can go wrong talking to a depot.
///
/// Expected outcomes (not found, stale base, missing secrets, ...) are
/// returned as values in the enums above. This error is only for
/// infrastructure failures.
#[derive(Debug)]
pub enum Error {
    /// The backend failed to connect or execute an operation.
    Backend {
        /// What was being attempted, e.g. "create tenant".
        operation: &'static str,
        /// The underlying database error.
        source: Box<dyn StdError + Send + Sync>,
    },
}

impl Error {
    /// Wrap a backend error with the operation that failed.
    pub fn backend(operation: &'static str, source: impl StdError + Send + Sync + 'static) -> Self {
        Self::Backend {
            operation,
            source: Box::new(source),
        }
    }

    /// A stored value is malformed or fails a domain check.
    pub fn data(message: impl Into<String>) -> Self {
        Self::backend(
            "",
            std::io::Error::new(std::io::ErrorKind::InvalidData, message.into()),
        )
    }

    /// Names the operation that failed, unless an inner method already did.
    pub(crate) fn during(mut self, name: &'static str) -> Self {
        let Self::Backend { operation, .. } = &mut self;
        if operation.is_empty() {
            *operation = name;
        }
        self
    }
}

impl From<mttx_sql::Error> for Error {
    fn from(source: mttx_sql::Error) -> Self {
        Self::backend("", source)
    }
}

impl From<mttx_domain::ParseError> for Error {
    fn from(source: mttx_domain::ParseError) -> Self {
        Self::backend("", source)
    }
}

impl From<serde_json::Error> for Error {
    fn from(source: serde_json::Error) -> Self {
        Self::backend("", source)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Backend { operation, source } => write!(f, "{operation}: {source}"),
        }
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Backend { source, .. } => Some(source.as_ref()),
        }
    }
}
