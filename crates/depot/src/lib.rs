//! The typed metadata depot abstraction.
//!
//! A depot stores Mattrax's metadata in a SQL database. Each trait method is
//! one domain operation executed as a single transaction. Backends live in
//! mttx-depot-sqlite and mttx-depot-mysql.

use std::error::Error as StdError;
use std::fmt;

use async_trait::async_trait;
use mttx_domain::{
    Actor, Deployment, DeploymentDetail, DeploymentVersion, Email, Envelope, FileInfo, Issue,
    LoginId, NewOAuthClient, NewOAuthRequest, NewPasskey, OAuthClientRecord, OAuthRequestRecord,
    PasskeyRecord, SecretInfo, SecretName, SecretRef, SecretVersionInfo, SessionId, SessionKind,
    SessionPrincipal, Sha256, Tenant, TenantId, Timestamp, TokenId, TokenInfo,
};

pub mod actions;
pub mod android;
pub mod apple;
pub mod conformance;

pub use actions::{
    DeviceActionCancelOutcome, DeviceActionCreateOutcome, DeviceActionRecord, DeviceDeleteOutcome,
    DevicePlatform, NewDeviceAction,
};
pub use android::{
    CertificateActivate, CertificateKind, CertificateLookup, CertificatePending, CleanupCounts,
    CommandRow, DeviceFilter, DevicePage, DeviceRecord, DeviceState, DeviceSyncOutcome,
    DeviceSyncUpdate, EnrollmentCompleteOutcome, EnrollmentCompletion, EnrollmentSessionRecord,
    EnrollmentTokenRecord, IssuedCertificateRecord, NewEnrollmentSession, NewEnrollmentToken,
    NewIssuedCertificate, PkiStateRecord, WakeRow,
};
use android_dm_declarations::PolicyId;
use android_dm_declarations::{Declaration, DeclarationRef, Manifest};
use android_dm_protocol::{DeviceId, EnrollmentSessionId};
pub use apple::{
    AppleApnsImport, AppleApnsRequestRecord, AppleAuthenticateInput, AppleCaRecord,
    AppleCommandRecord, AppleDeviceFilter, AppleDevicePage, AppleDeviceRecord, AppleDeviceState,
    AppleEnrollmentRecord, AppleIssuedCertificateRecord, AppleScepChallengeRecord,
    AppleTokenUpdateInput, AppleUserChannelRecord, NewAppleApnsRequest, NewAppleCa,
    NewAppleCommand, NewAppleDevice, NewAppleEnrollment, NewAppleIssuedCertificate,
    NewAppleScepChallenge, NewAppleUserChannel,
};

/// Result returned by depot operations.
pub type DepotResult<T> = Result<T, Error>;

/// A storage backend for Mattrax metadata.
///
/// The trait is object-safe, so a backend can be shared as an `Arc<dyn Depot>`.
#[async_trait]
pub trait Depot: Send + Sync {
    /// The backend name, e.g. `"sqlite"` or `"mysql"`.
    fn kind(&self) -> &'static str;

    /// Check that the backend is reachable and usable.
    async fn health(&self) -> DepotResult<()>;

    // Tenants
    async fn tenant_create(&self, tenant: NewTenant, owner: &Email) -> DepotResult<TenantCreate>;
    /// Active tenants only unless `include_deleted` is set.
    async fn tenant_list_for(
        &self,
        email: &Email,
        include_deleted: bool,
    ) -> DepotResult<Vec<Tenant>>;
    /// Active tenants only. A deleted tenant returns `None`, same as a missing
    /// or unauthorised one.
    async fn tenant_get_for(&self, email: &Email, id: &TenantId) -> DepotResult<Option<Tenant>>;
    /// Active tenant by id, regardless of account membership.
    async fn tenant_get(&self, id: &TenantId) -> DepotResult<Option<Tenant>>;
    /// Every active tenant, for background PKI and maintenance workers.
    async fn tenant_list_active(&self) -> DepotResult<Vec<Tenant>>;
    async fn tenant_delete(&self, id: &TenantId, email: &Email) -> DepotResult<TenantDelete>;
    async fn tenant_restore(&self, id: &TenantId, email: &Email) -> DepotResult<TenantRestore>;
    /// Atomically claims due tenants so only one replica works on each.
    async fn tenant_claim_purge(&self, now: Timestamp, limit: u32) -> DepotResult<Vec<TenantId>>;
    /// Deletes every depot row for a claimed tenant in one transaction.
    async fn tenant_purge_finish(&self, id: &TenantId) -> DepotResult<bool>;

    // Auth
    async fn login_create(&self, login: NewLogin) -> DepotResult<LoginId>;
    async fn login_verify(&self, id: &LoginId, code_hmac: &[u8; 32]) -> DepotResult<LoginVerify>;
    async fn session_create(&self, session: NewSession) -> DepotResult<()>;
    async fn session_refresh(
        &self,
        proof: RefreshProof,
        next: NextSessionTokens,
    ) -> DepotResult<SessionRefresh>;
    async fn session_revoke(&self, proof: RefreshProof) -> DepotResult<bool>;
    async fn session_get(&self, id: &SessionId) -> DepotResult<Option<SessionRecord>>;
    async fn session_revoke_by_id(&self, id: &SessionId, now: Timestamp) -> DepotResult<bool>;
    async fn access_token_session(
        &self,
        id: &TokenId,
        secret_sha256: &[u8; 32],
    ) -> DepotResult<Option<SessionRecord>>;
    async fn refresh_token_session(
        &self,
        id: &TokenId,
        secret_sha256: &[u8; 32],
    ) -> DepotResult<Option<SessionRecord>>;

    // OAuth
    async fn oauth_request_create(&self, request: NewOAuthRequest) -> DepotResult<()>;
    async fn oauth_request_get(&self, id: &str) -> DepotResult<Option<OAuthRequestRecord>>;
    async fn oauth_request_find_by_user_code(
        &self,
        user_code: &str,
    ) -> DepotResult<Option<OAuthRequestRecord>>;
    async fn oauth_request_find_by_code_hash(
        &self,
        hash: &[u8; 32],
    ) -> DepotResult<Option<OAuthRequestRecord>>;
    async fn oauth_request_find_by_device_code_hash(
        &self,
        hash: &[u8; 32],
    ) -> DepotResult<Option<OAuthRequestRecord>>;
    async fn oauth_request_approve(
        &self,
        id: &str,
        session_id: &SessionId,
        email: &Email,
        code_hash: Option<&[u8; 32]>,
        code_expires_at: Option<Timestamp>,
        now: Timestamp,
    ) -> DepotResult<Option<OAuthRequestRecord>>;
    async fn oauth_request_deny(
        &self,
        id: &str,
        session_id: &SessionId,
        now: Timestamp,
    ) -> DepotResult<Option<OAuthRequestRecord>>;
    async fn oauth_request_consume(
        &self,
        id: &str,
        issued_session_id: &SessionId,
        now: Timestamp,
    ) -> DepotResult<Option<OAuthRequestRecord>>;
    async fn oauth_request_touch_poll(&self, id: &str, at: Timestamp) -> DepotResult<()>;
    async fn oauth_client_create(&self, client: NewOAuthClient) -> DepotResult<()>;
    async fn oauth_client_get(&self, client_id: &str) -> DepotResult<Option<OAuthClientRecord>>;
    async fn oauth_client_count(&self) -> DepotResult<u64>;

    // Passkeys
    async fn passkey_create(&self, passkey: NewPasskey) -> DepotResult<()>;
    async fn passkey_list_for(&self, email: &Email) -> DepotResult<Vec<PasskeyRecord>>;
    async fn passkey_get(&self, credential_id: &str) -> DepotResult<Option<PasskeyRecord>>;
    async fn passkey_update_use(
        &self,
        credential_id: &str,
        sign_count: u64,
        now: Timestamp,
    ) -> DepotResult<bool>;

    async fn token_authenticate(
        &self,
        id: &TokenId,
        secret_sha256: &[u8; 32],
    ) -> DepotResult<Option<Caller>>;
    /// Token metadata, regardless of expiry or revocation.
    async fn token_get(&self, id: &TokenId) -> DepotResult<Option<TokenInfo>>;

    // Secrets
    /// List secrets, newest version metadata per name. Deleted secrets are
    /// hidden unless `include_deleted` is set.
    async fn secret_list(
        &self,
        tenant: &TenantId,
        include_deleted: bool,
    ) -> DepotResult<Vec<SecretInfo>>;
    /// Append a new immutable version to a secret, numbering from 1 per name.
    async fn secret_create(
        &self,
        tenant: &TenantId,
        name: &SecretName,
        envelope: &Envelope,
    ) -> DepotResult<SecretVersionInfo>;
    /// Soft-delete a secret. Versions still referenced by a deployment are kept.
    async fn secret_delete(&self, tenant: &TenantId, name: &SecretName) -> DepotResult<bool>;

    /// The stored envelope for an exact secret version, including soft-deleted
    /// secrets whose version is still kept.
    async fn secret_version_get(
        &self,
        tenant: &TenantId,
        name: &SecretName,
        version: u32,
    ) -> DepotResult<Option<Envelope>>;

    // Deployments
    async fn deployment_create(
        &self,
        tenant: &TenantId,
        deployment: NewDeployment,
        created_by: &Actor,
    ) -> DepotResult<DeploymentCreate>;
    async fn deployment_list(&self, tenant: &TenantId, page: Page) -> DepotResult<DeploymentPage>;
    async fn deployment_get(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> DepotResult<Option<DeploymentDetail>>;
    /// The config content hash for a deployment, if it exists.
    async fn deployment_config(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> DepotResult<Option<Sha256>>;
    async fn deployment_secrets(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> DepotResult<Vec<(SecretRef, Envelope)>>;
    async fn deployment_approve(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
        force: bool,
        approved_by: &Actor,
    ) -> DepotResult<DeploymentApprove>;
    async fn deployment_promote(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> DepotResult<DeploymentPromote>;
    /// Hashes not present in the tenant's `files` table.
    async fn missing_files(&self, tenant: &TenantId, hashes: &[Sha256])
    -> DepotResult<Vec<Sha256>>;
    /// Record an uploaded file in the tenant's `files` table.
    async fn file_record(&self, tenant: &TenantId, file: &FileInfo) -> DepotResult<()>;

    // -----------------------------------------------------------------------
    // Android device management
    // -----------------------------------------------------------------------

    /// Look up the stable policy identity assigned to a configuration source.
    async fn policy_mapping_get(
        &self,
        tenant: &TenantId,
        source_key: &str,
    ) -> DepotResult<Option<(PolicyId, String)>>;

    /// Record a policy source's stable identity and current revision.
    async fn policy_mapping_put(
        &self,
        tenant: &TenantId,
        source_key: &str,
        policy_id: &PolicyId,
        revision: &str,
    ) -> DepotResult<()>;

    /// Store an immutable compiled declaration keyed by identifier and token.
    async fn declaration_put(
        &self,
        tenant: &TenantId,
        declaration: &Declaration,
    ) -> DepotResult<()>;

    /// Load declarations by reference.
    async fn declarations_get(
        &self,
        tenant: &TenantId,
        refs: &[DeclarationRef],
    ) -> DepotResult<Vec<Declaration>>;

    /// Store an immutable manifest keyed by its token.
    async fn manifest_put(&self, tenant: &TenantId, manifest: &Manifest) -> DepotResult<()>;

    /// Load a manifest by token.
    async fn manifest_get(
        &self,
        tenant: &TenantId,
        token: &Sha256,
    ) -> DepotResult<Option<Manifest>>;

    /// Associate a deployment version with the Android manifest it compiles to.
    async fn deployment_manifest_set(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
        manifest_token: &Sha256,
    ) -> DepotResult<()>;

    /// The Android manifest token of a deployment, if it has Android policies.
    async fn deployment_manifest_get(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> DepotResult<Option<Sha256>>;

    /// Set or clear the tenant's discovery domain.
    async fn tenant_domain_set(&self, tenant: &TenantId, domain: Option<&str>) -> DepotResult<()>;

    /// Find an active tenant configured for a discovery domain.
    async fn tenant_find_by_domain(&self, domain: &str) -> DepotResult<Option<Tenant>>;

    // Enrollment

    async fn enrollment_token_create(&self, token: NewEnrollmentToken) -> DepotResult<()>;

    async fn enrollment_token_get(
        &self,
        token_sha256: &[u8; 32],
    ) -> DepotResult<Option<EnrollmentTokenRecord>>;

    async fn enrollment_session_create(&self, session: NewEnrollmentSession) -> DepotResult<()>;

    async fn enrollment_session_get(
        &self,
        id: &EnrollmentSessionId,
    ) -> DepotResult<Option<EnrollmentSessionRecord>>;

    async fn enrollment_session_find_by_token_key(
        &self,
        token_sha256: &[u8; 32],
        csr_key: &str,
    ) -> DepotResult<Option<EnrollmentSessionRecord>>;

    async fn enrollment_session_authorize(
        &self,
        id: &EnrollmentSessionId,
        code_sha256: [u8; 32],
        approver: &Email,
        now: Timestamp,
    ) -> DepotResult<Option<EnrollmentSessionRecord>>;

    async fn enrollment_complete(
        &self,
        completion: EnrollmentCompletion,
    ) -> DepotResult<EnrollmentCompleteOutcome>;

    // Devices

    async fn device_get(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
    ) -> DepotResult<Option<DeviceRecord>>;

    async fn device_list(&self, tenant: &TenantId, filter: DeviceFilter)
    -> DepotResult<DevicePage>;

    async fn device_sync(&self, update: DeviceSyncUpdate)
    -> DepotResult<Option<DeviceSyncOutcome>>;

    // Device actions

    async fn device_action_create(
        &self,
        action: NewDeviceAction,
    ) -> DepotResult<DeviceActionCreateOutcome>;

    async fn device_action_get(
        &self,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
    ) -> DepotResult<Option<DeviceActionRecord>>;

    async fn device_action_list(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> DepotResult<Vec<DeviceActionRecord>>;

    async fn device_action_cancel(
        &self,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
        now: Timestamp,
    ) -> DepotResult<DeviceActionCancelOutcome>;

    /// Complete pending actions of one type when the device checks in.
    async fn device_action_complete_pending(
        &self,
        tenant: &TenantId,
        device_id: &str,
        platform: DevicePlatform,
        action_type: &str,
        now: Timestamp,
    ) -> DepotResult<Vec<DeviceActionRecord>>;

    /// Record that a wake for a pending action reached the push service or device.
    async fn device_action_mark_delivered(
        &self,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
        now: Timestamp,
    ) -> DepotResult<Option<DeviceActionRecord>>;

    /// Fail a pending action that can no longer be delivered.
    async fn device_action_fail(
        &self,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
        error: &str,
        now: Timestamp,
    ) -> DepotResult<Option<DeviceActionRecord>>;

    /// Remove a device that is no longer managed and its dependent rows.
    async fn device_delete(
        &self,
        tenant: &TenantId,
        platform: DevicePlatform,
        device_id: &str,
    ) -> DepotResult<DeviceDeleteOutcome>;

    /// Record a device-initiated unenroll notice.
    async fn device_user_unenroll(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        reason: Option<&str>,
        now: Timestamp,
    ) -> DepotResult<Option<DeviceRecord>>;

    /// Record a device's unenroll completion report.
    async fn device_report_unenrolled(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        reason: Option<&str>,
        now: Timestamp,
    ) -> DepotResult<Option<DeviceRecord>>;

    // Certificates

    async fn certificate_lookup(
        &self,
        issuer_id: &str,
        serial: &str,
    ) -> DepotResult<CertificateLookup>;

    async fn certificate_get(
        &self,
        tenant: &TenantId,
        id: &android_dm_protocol::CertificateId,
    ) -> DepotResult<Option<IssuedCertificateRecord>>;

    async fn certificate_set_pending(
        &self,
        tenant: &TenantId,
        device: &DeviceId,
        certificate: NewIssuedCertificate,
        now: Timestamp,
    ) -> DepotResult<CertificatePending>;

    async fn certificate_activate(
        &self,
        tenant: &TenantId,
        device: &DeviceId,
        certificate_id: &android_dm_protocol::CertificateId,
        now: Timestamp,
    ) -> DepotResult<CertificateActivate>;

    // Wake rows

    async fn wake_list_after(
        &self,
        device: &DeviceId,
        after_id: i64,
        limit: u32,
    ) -> DepotResult<Vec<WakeRow>>;

    async fn wake_latest_id(&self) -> DepotResult<i64>;

    // PKI and leases

    async fn pki_state_get(&self, key: &str) -> DepotResult<Option<PkiStateRecord>>;

    async fn pki_state_put(&self, key: &str, value: &str, now: Timestamp) -> DepotResult<()>;

    async fn lease_acquire(
        &self,
        name: &str,
        holder: &str,
        now: Timestamp,
        expires_at: Timestamp,
    ) -> DepotResult<bool>;

    async fn lease_release(&self, name: &str, holder: &str) -> DepotResult<bool>;

    /// Clean expired enrollment material and old manifests, and move devices
    /// whose work profile disappeared past the confirmation window to
    /// `unenroll_unconfirmed`.
    async fn android_cleanup(
        &self,
        now: Timestamp,
        pending_cert_cutoff: Timestamp,
        unenroll_window_cutoff: Timestamp,
    ) -> DepotResult<CleanupCounts>;

    // -----------------------------------------------------------------------
    // Apple device management
    // -----------------------------------------------------------------------

    async fn apple_device_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> DepotResult<Option<AppleDeviceRecord>>;

    async fn apple_device_get_by_udid(
        &self,
        tenant: &TenantId,
        udid: &str,
    ) -> DepotResult<Option<AppleDeviceRecord>>;

    async fn apple_device_get_by_certificate(
        &self,
        certificate_id: &str,
    ) -> DepotResult<Option<AppleDeviceRecord>>;

    async fn apple_device_list(
        &self,
        tenant: &TenantId,
        filter: AppleDeviceFilter,
    ) -> DepotResult<AppleDevicePage>;

    async fn apple_device_count(&self, tenant: &TenantId) -> DepotResult<u32>;

    async fn apple_device_authenticate(
        &self,
        input: AppleAuthenticateInput,
    ) -> DepotResult<AppleDeviceRecord>;

    async fn apple_device_token_update(
        &self,
        tenant: &TenantId,
        device_id: &str,
        input: AppleTokenUpdateInput,
    ) -> DepotResult<Option<AppleDeviceRecord>>;

    async fn apple_device_checkout(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> DepotResult<Option<AppleDeviceRecord>>;

    async fn apple_device_set_bootstrap_token(
        &self,
        tenant: &TenantId,
        device_id: &str,
        token: Option<Vec<u8>>,
        now: Timestamp,
    ) -> DepotResult<bool>;

    async fn apple_device_set_facts(
        &self,
        tenant: &TenantId,
        device_id: &str,
        facts: &str,
        manifest_token: Option<&Sha256>,
        now: Timestamp,
    ) -> DepotResult<bool>;

    async fn apple_device_set_supervised(
        &self,
        tenant: &TenantId,
        device_id: &str,
        supervised: bool,
        now: Timestamp,
    ) -> DepotResult<bool>;

    async fn apple_device_set_manifest(
        &self,
        tenant: &TenantId,
        device_id: &str,
        manifest_token: &Sha256,
        now: Timestamp,
    ) -> DepotResult<bool>;

    async fn apple_device_touch(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> DepotResult<bool>;

    async fn apple_device_clear_push(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> DepotResult<bool>;

    async fn apple_device_set_state(
        &self,
        tenant: &TenantId,
        device_id: &str,
        state: AppleDeviceState,
        now: Timestamp,
    ) -> DepotResult<Option<AppleDeviceRecord>>;

    async fn apple_user_channel_upsert(
        &self,
        channel: NewAppleUserChannel,
    ) -> DepotResult<AppleUserChannelRecord>;

    async fn apple_user_channel_list(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> DepotResult<Vec<AppleUserChannelRecord>>;

    async fn apple_user_channel_get(
        &self,
        tenant: &TenantId,
        device_id: &str,
        user_id: &str,
    ) -> DepotResult<Option<AppleUserChannelRecord>>;

    async fn apple_user_channel_clear_push(
        &self,
        tenant: &TenantId,
        device_id: &str,
        user_id: &str,
    ) -> DepotResult<bool>;

    async fn apple_enrollment_create(
        &self,
        enrollment: NewAppleEnrollment,
    ) -> DepotResult<AppleEnrollmentRecord>;

    async fn apple_enrollment_get_by_token(
        &self,
        token_sha256: &[u8; 32],
    ) -> DepotResult<Option<AppleEnrollmentRecord>>;

    async fn apple_enrollment_delete(&self, tenant: &TenantId, id: &str) -> DepotResult<bool>;

    async fn apple_scep_challenge_create(
        &self,
        challenge: NewAppleScepChallenge,
    ) -> DepotResult<()>;

    async fn apple_scep_challenge_consume(
        &self,
        challenge_sha256: &[u8; 32],
        now: Timestamp,
    ) -> DepotResult<Option<AppleScepChallengeRecord>>;

    async fn apple_ca_current(&self, tenant: &TenantId) -> DepotResult<Option<AppleCaRecord>>;

    async fn apple_ca_history(&self, tenant: &TenantId) -> DepotResult<Vec<AppleCaRecord>>;

    async fn apple_ca_add(&self, ca: NewAppleCa) -> DepotResult<AppleCaRecord>;

    async fn apple_certificate_create(
        &self,
        cert: NewAppleIssuedCertificate,
    ) -> DepotResult<AppleIssuedCertificateRecord>;

    async fn apple_certificate_find_by_serial(
        &self,
        serial: &str,
    ) -> DepotResult<Option<AppleIssuedCertificateRecord>>;

    async fn apple_certificate_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> DepotResult<Option<AppleIssuedCertificateRecord>>;

    async fn apple_certificate_bind_device(
        &self,
        tenant: &TenantId,
        certificate_id: &str,
        device_id: &str,
    ) -> DepotResult<bool>;

    async fn apple_certificate_revoke_for_device(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> DepotResult<u32>;

    async fn apple_command_queue(
        &self,
        command: NewAppleCommand,
    ) -> DepotResult<AppleCommandRecord>;

    async fn apple_command_next(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> DepotResult<Option<AppleCommandRecord>>;

    async fn apple_command_complete(
        &self,
        tenant: &TenantId,
        command_id: &str,
        status: &str,
        result: Option<&str>,
        now: Timestamp,
    ) -> DepotResult<bool>;

    async fn apple_command_list(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> DepotResult<Vec<AppleCommandRecord>>;

    async fn apple_apns_request_create(
        &self,
        request: NewAppleApnsRequest,
    ) -> DepotResult<AppleApnsRequestRecord>;

    async fn apple_apns_request_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> DepotResult<Option<AppleApnsRequestRecord>>;

    async fn apple_apns_request_list(
        &self,
        tenant: &TenantId,
    ) -> DepotResult<Vec<AppleApnsRequestRecord>>;

    async fn apple_apns_request_set_state(
        &self,
        tenant: &TenantId,
        id: &str,
        state: &str,
        plist: Option<&[u8]>,
        now: Timestamp,
    ) -> DepotResult<bool>;

    /// Attach a validated certificate to a request and mark it imported.
    async fn apple_apns_request_complete(
        &self,
        tenant: &TenantId,
        id: &str,
        import: AppleApnsImport,
    ) -> DepotResult<bool>;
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
    Created { tenant: Tenant },
    EmailLimitReached { max: u32 },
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
    pub kind: SessionKind,
    pub principal: SessionPrincipal,
    pub client_id: String,
    pub scopes: String,
    pub idp: Option<String>,
    pub refresh_id: Option<TokenId>,
    pub refresh_secret_sha256: Option<[u8; 32]>,
    pub access_id: Option<TokenId>,
    pub access_secret_sha256: Option<[u8; 32]>,
    pub created_at: Timestamp,
    pub session_expires_at: Timestamp,
    pub access_expires_at: Option<Timestamp>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRecord {
    pub id: SessionId,
    pub email: Email,
    pub kind: SessionKind,
    pub principal: SessionPrincipal,
    pub client_id: String,
    pub scopes: String,
    pub idp: Option<String>,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
    pub revoked_at: Option<Timestamp>,
}

impl SessionRecord {
    pub fn scope_list(&self) -> Vec<String> {
        self.scopes.split_whitespace().map(str::to_owned).collect()
    }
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
    pub session: SessionId,
    pub scopes: Vec<String>,
}

/// A deployment to create.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewDeployment {
    /// Content hash of the resolved config, already written to storage.
    pub config: Sha256,
    pub message: Option<String>,
    /// The exact secret versions the deployment references.
    pub secrets: Vec<SecretRef>,
    pub files: Vec<Sha256>,
    /// Emails from the config's `accounts:`; stored for `tenant_accounts`.
    pub accounts: Vec<Email>,
    /// Warnings recorded when the deployment was created.
    pub warnings: Vec<Issue>,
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

/// The outcome of approving a deployment.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum DeploymentApprove {
    Approved(Deployment),
    NotFound,
    NotPending,
    /// The deployment has warnings, including a stale base, that must be
    /// acknowledged before it can be approved.
    Warnings(Vec<Issue>),
}

/// The outcome of promoting a deployment.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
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
