//! The typed metadata depot: Mattrax's metadata in SQLite or MySQL.
//!
//! [`Depot`] runs each domain operation as one transaction. The SQL lives in
//! the `engine` module; `sql` holds the shared row and value helpers.

use std::error::Error as StdError;
use std::fmt;

use android_dm_declarations::PolicyId;
use mttx_domain::{
    Actor, Deployment, DeploymentVersion, Email, Issue, SecretRef, SessionId, Sha256, Tenant,
    TenantId, Timestamp,
};
use mttx_sql::sql_row;

pub mod actions;
mod admission;
pub mod android;
pub mod apple;
pub mod lifecycle;
pub mod machines;
pub use lifecycle::CommandState;
pub mod sql;

pub use engine::Depot;
mod engine;

pub use actions::{
    DeviceActionCancelOutcome, DeviceActionCreateOutcome, DeviceActionCursor,
    DeviceActionListFilter, DeviceActionPage, DeviceActionRecord, DeviceDeleteOutcome,
    DevicePlatform, NewDeviceAction,
};
pub use admission::admit;
pub use android::{
    CommandRow, DeviceEnrollOutcome, DeviceListFilter, DeviceListPage, DeviceRecord, DeviceState,
    DeviceSyncOutcome, DeviceSyncUpdate, DeviceWake, EnrolledUser, NewDeviceEnrollment,
    PkiStateRecord, StoredDevice,
};
pub use apple::{
    AppleApnsImport, AppleApnsRequestRecord, AppleAuthenticateInput, AppleAuthenticateOutcome,
    AppleCaRecord, AppleCertificateBinding, AppleCommandRecord, AppleDeviceRecord,
    AppleDeviceState, AppleDeviceStateUpdate, AppleIssuedCertificateRecord, AppleTokenUpdateInput,
    AppleUserChannelRecord, NewAppleApnsRequest, NewAppleCa, NewAppleCommand,
    NewAppleIssuedCertificate, NewAppleUserChannel,
};
pub use machines::apple_command::AppleCommandStatus;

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

/// The outcome of deleting a tenant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TenantDelete {
    Deleted(Tenant),
    /// Missing or already deleted.
    NotFound,
}

/// The outcome of restoring a deleted tenant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TenantRestore {
    Restored(Tenant),
    /// Missing or purged.
    NotFound,
    /// The tenant is active already.
    NotDeleted,
    /// Past the 30-day window or a purge has begun.
    Expired,
}

/// A new session. Lifetime comes from `claims_checked_at`, not an expiry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSession {
    pub id: SessionId,
    /// SHA-256 of the session's secret: a browser cookie or a DPoP-bound token.
    pub secret_sha256: [u8; 32],
    /// The DPoP key thumbprint. `None` for a browser cookie.
    pub jkt: Option<String>,
    /// The identity key of the provider the session came through.
    pub provider: String,
    /// `mattrax` or `<tenant_id>/<provider_id>`.
    pub origin: String,
    pub subject: String,
    pub email: Option<Email>,
    /// JSON snapshot of the verified claims.
    pub claims: String,
    pub claims_checked_at: Timestamp,
    /// The IdP's refresh token, encrypted. OIDC only.
    pub idp_refresh_token: Option<Vec<u8>>,
    pub created_at: Timestamp,
}

sql_row! {
    /// A session as stored.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct SessionRecord {
        pub id: SessionId,
        pub jkt: Option<String>,
        pub provider: String,
        pub origin: String,
        pub subject: String,
        pub email: Option<Email>,
        pub claims: String,
        pub claims_checked_at: Timestamp,
        pub idp_refresh_token: Option<Vec<u8>>,
        pub created_at: Timestamp,
        pub revoked_at: Option<Timestamp>,
    }
}

/// New claims after a successful refresh with the IdP.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionClaimsUpdate {
    pub claims: String,
    /// The verified email in the refreshed claims, or none.
    pub email: Option<Email>,
    pub claims_checked_at: Timestamp,
    /// The rotated refresh token, encrypted, if the IdP issued one.
    pub idp_refresh_token: Option<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewDeployment {
    /// Content hash of the resolved config, already written to storage.
    pub config: Sha256,
    pub message: Option<String>,
    /// The exact secret versions the deployment references.
    pub secrets: Vec<SecretRef>,
    pub files: Vec<Sha256>,
    /// Warnings recorded when the deployment was created.
    pub warnings: Vec<Issue>,
    /// Content hash of the compiled Android manifest, already written to storage;
    /// none when the configuration has no Android policies.
    pub android_manifest: Option<Sha256>,
    /// Content hash of the compiled Apple bundle, already written to storage;
    /// none when the configuration has no Apple policies.
    pub apple_bundle: Option<Sha256>,
    /// Stable Android policy identity of each policy source key.
    pub policies: Vec<(String, PolicyId)>,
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
    pub active: Option<DeploymentVersion>,
    pub next_cursor: Option<DeploymentVersion>,
}

/// The outcome of creating a deployment.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum DeploymentCreate {
    Created(Deployment),
    TenantNotFound,
    MissingSecrets(Vec<SecretRef>),
    /// References that are not the latest live version of their secret.
    StaleSecrets(Vec<SecretRef>),
    MissingFiles(Vec<Sha256>),
}

/// What an activation changes, computed by the caller before the transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivationPlan {
    /// Activate even with warnings.
    pub force: bool,
    /// Access index rows of the deployment's configuration (part 03).
    pub grants: Vec<[u8; 32]>,
    /// The configuration's `tenant.domain`, or `None` to clear it.
    pub domain: Option<String>,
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
    /// The tenant's active version changed while this approval was being
    /// prepared. Nothing was activated; retry.
    Conflict,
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
