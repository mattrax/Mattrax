//! The typed metadata depot abstraction.
//!
//! A depot stores Mattrax's metadata in a SQL database. Each trait method is
//! one domain operation executed as a single transaction. Backends live in
//! mttx-depot-sqlite and mttx-depot-mysql.

use std::error::Error as StdError;
use std::fmt;

use async_trait::async_trait;
use mttx_domain::{
    Actor, Deployment, DeploymentDetail, DeploymentVersion, Email, Envelope, FileInfo, LoginId,
    SecretInfo, SecretName, SessionId, Sha256, Tenant, TenantId, Timestamp, TokenId, TokenInfo,
};

pub mod conformance;

/// Metadata about an API token.
///
/// The domain crate calls this record `TokenInfo`. PLAN.md refers to it as
/// `ApiTokenInfo` in this crate's trait; the alias keeps both names usable
/// without duplicating the record. `NewApiToken` in `mttx-domain` flattens
/// this type and adds the one-time raw token string.
pub type ApiTokenInfo = TokenInfo;

/// A storage backend for Mattrax metadata.
///
/// The trait is object-safe, so a backend can be shared as an `Arc<dyn Depot>`.
#[async_trait]
pub trait Depot: Send + Sync {
    /// The backend name, e.g. `"sqlite"` or `"mysql"`.
    fn kind(&self) -> &'static str;

    /// Check that the backend is reachable and usable.
    async fn health(&self) -> Result<(), Error>;

    // Tenants
    async fn tenant_create(
        &self,
        tenant: NewTenant,
        owner: &Email,
        owner_token: Option<NewPersonalToken>,
    ) -> Result<TenantCreate, Error>;
    /// Active tenants only unless `include_deleted` is set.
    async fn tenant_list_for(&self, email: &Email, include_deleted: bool)
    -> Result<Vec<Tenant>, Error>;
    /// Active tenants only. A deleted tenant returns `None`, same as a missing
    /// or unauthorised one.
    async fn tenant_get_for(
        &self,
        email: &Email,
        id: &TenantId,
    ) -> Result<Option<Tenant>, Error>;
    /// Active tenant by id, regardless of account membership.
    async fn tenant_get(&self, id: &TenantId) -> Result<Option<Tenant>, Error>;
    async fn tenant_delete(&self, id: &TenantId, email: &Email) -> Result<TenantDelete, Error>;
    async fn tenant_restore(&self, id: &TenantId, email: &Email)
    -> Result<TenantRestore, Error>;
    /// Atomically claims due tenants so only one replica works on each.
    async fn tenant_claim_purge(
        &self,
        now: Timestamp,
        limit: u32,
    ) -> Result<Vec<TenantId>, Error>;
    /// Deletes every depot row for a claimed tenant in one transaction.
    async fn tenant_purge_finish(&self, id: &TenantId) -> Result<bool, Error>;

    // Auth
    async fn login_create(&self, login: NewLogin) -> Result<LoginId, Error>;
    async fn login_verify(
        &self,
        id: &LoginId,
        code_hmac: &[u8; 32],
    ) -> Result<LoginVerify, Error>;
    async fn session_create(&self, session: NewSession) -> Result<(), Error>;
    async fn session_refresh(
        &self,
        proof: RefreshProof,
        next: NextSessionTokens,
    ) -> Result<SessionRefresh, Error>;
    async fn session_revoke(&self, proof: RefreshProof) -> Result<bool, Error>;
    async fn token_authenticate(
        &self,
        id: &TokenId,
        secret_sha256: &[u8; 32],
    ) -> Result<Option<Caller>, Error>;
    /// Token metadata for any kind, regardless of expiry or revocation.
    async fn token_get(&self, id: &TokenId) -> Result<Option<ApiTokenInfo>, Error>;
    async fn personal_token_create(
        &self,
        token: NewPersonalToken,
    ) -> Result<ApiTokenInfo, Error>;
    async fn personal_token_list(&self, email: &Email) -> Result<Vec<ApiTokenInfo>, Error>;
    async fn personal_token_delete(&self, email: &Email, id: &TokenId) -> Result<bool, Error>;

    // Secrets
    async fn secret_list(&self, tenant: &TenantId) -> Result<Vec<SecretInfo>, Error>;
    async fn secret_put(
        &self,
        tenant: &TenantId,
        name: &SecretName,
        envelope: &Envelope,
    ) -> Result<SecretPut, Error>;
    async fn secret_delete(&self, tenant: &TenantId, name: &SecretName) -> Result<bool, Error>;

    // Deployments
    async fn deployment_create(
        &self,
        tenant: &TenantId,
        deployment: NewDeployment,
        created_by: &Actor,
    ) -> Result<DeploymentCreate, Error>;
    async fn deployment_list(
        &self,
        tenant: &TenantId,
        page: Page,
    ) -> Result<DeploymentPage, Error>;
    async fn deployment_get(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<DeploymentDetail>, Error>;
    /// The config content hash for a deployment, if it exists.
    async fn deployment_config(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<Sha256>, Error>;
    async fn deployment_secrets(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Vec<(SecretName, Envelope)>, Error>;
    async fn deployment_approve(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
        force: bool,
        approved_by: &Actor,
    ) -> Result<DeploymentApprove, Error>;
    async fn deployment_promote(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<DeploymentPromote, Error>;
    /// Hashes not present in the tenant's `files` table.
    async fn missing_files(
        &self,
        tenant: &TenantId,
        hashes: &[Sha256],
    ) -> Result<Vec<Sha256>, Error>;
    /// Record an uploaded file in the tenant's `files` table.
    async fn file_record(&self, tenant: &TenantId, file: &FileInfo) -> Result<(), Error>;
}

/// A tenant to create.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewTenant {
    pub id: TenantId,
    pub name: String,
    pub created_at: Timestamp,
}

/// The outcome of creating a tenant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TenantCreate {
    Created {
        tenant: Tenant,
        owner_token: Option<ApiTokenInfo>,
    },
    EmailLimitReached {
        max: u32,
    },
}

/// The outcome of deleting a tenant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TenantDelete {
    Deleted(Tenant),
    /// Missing, not an account, or already deleted.
    NotFound,
}

/// The outcome of restoring a deleted tenant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TenantRestore {
    Restored(Tenant),
    /// Missing, not an account, or purged.
    NotFound,
    /// The tenant is active already.
    NotDeleted,
    /// Past the 30-day window or a purge has begun.
    Expired,
}

/// A login challenge to create.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewLogin {
    pub id: LoginId,
    pub email: Email,
    pub code_hmac: [u8; 32],
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
}

/// The outcome of verifying a login code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginVerify {
    Verified {
        email: Email,
    },
    WrongCode {
        attempts_left: u8,
    },
    /// Expired, already used, out of attempts or unknown. Deliberately
    /// indistinguishable.
    Gone,
}

/// A new session with its initial access and refresh tokens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSession {
    pub email: Email,
    pub session_id: SessionId,
    pub refresh_id: TokenId,
    pub refresh_secret_sha256: [u8; 32],
    pub access_id: TokenId,
    pub access_secret_sha256: [u8; 32],
    pub created_at: Timestamp,
    pub session_expires_at: Timestamp,
    pub access_expires_at: Timestamp,
}

/// The refresh token presented to refresh or log out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefreshProof {
    pub refresh_id: TokenId,
    pub secret_sha256: [u8; 32],
    pub now: Timestamp,
}

/// The replacement token pair issued by a refresh.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NextSessionTokens {
    pub next_refresh_id: TokenId,
    pub next_refresh_secret_sha256: [u8; 32],
    pub next_refresh_expires_at: Timestamp,
    pub next_access_id: TokenId,
    pub next_access_secret_sha256: [u8; 32],
    pub next_access_expires_at: Timestamp,
    pub now: Timestamp,
}

/// The outcome of refreshing a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionRefresh {
    Rotated {
        email: Email,
        session_id: SessionId,
    },
    /// The token matched a row that was already used. The session is now
    /// revoked.
    Reused,
    /// Unknown, expired, revoked or a bad secret.
    Invalid,
}

/// An authenticated token's owner.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    pub email: Email,
    pub session: Option<SessionId>,
}

/// A personal token to create.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewPersonalToken {
    pub id: TokenId,
    pub email: Email,
    pub name: String,
    pub secret_sha256: [u8; 32],
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
}

/// The outcome of putting a secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretPut {
    Created(SecretInfo),
    Replaced(SecretInfo),
}

/// A deployment to create.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewDeployment {
    /// Content hash of the resolved config, already written to storage.
    pub config: Sha256,
    pub message: Option<String>,
    pub secrets: Vec<SecretName>,
    pub files: Vec<Sha256>,
    /// Emails from the config's `accounts:`; stored for `tenant_accounts`.
    pub accounts: Vec<Email>,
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
pub enum DeploymentCreate {
    Created(Deployment),
    TenantNotFound,
    MissingSecrets(Vec<SecretName>),
    MissingFiles(Vec<Sha256>),
}

/// The outcome of approving a deployment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeploymentApprove {
    Approved(Deployment),
    NotFound,
    NotPending,
    /// The active deployment changed since this one was created.
    StaleBase {
        base: Option<DeploymentVersion>,
        active: Option<DeploymentVersion>,
    },
}

/// The outcome of promoting a deployment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeploymentPromote {
    Promoted(Deployment),
    NotFound,
    NotApproved,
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
