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
    SecretInfo, SecretName, SecretRef, SecretVersionInfo, SessionId, Sha256, Tenant, TenantId,
    Timestamp,
};

pub mod actions;
pub mod android;
pub mod apple;
pub mod conformance;
pub mod lifecycle;
pub mod services;
pub mod sql;
mod sql_impl;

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
    AppleApnsImport, AppleApnsRequestRecord, AppleAuthenticateInput, AppleAuthenticateOutcome,
    AppleCaRecord, AppleCertificateBinding, AppleCommandRecord, AppleDeviceFilter, AppleDevicePage,
    AppleDeviceRecord, AppleDeviceState, AppleDeviceStateUpdate, AppleEnrollmentRecord,
    AppleIssuedCertificateRecord, AppleScepChallengeRecord, AppleTokenUpdateInput,
    AppleUserChannelRecord, NewAppleApnsRequest, NewAppleCa, NewAppleCommand, NewAppleDevice,
    NewAppleEnrollment, NewAppleIssuedCertificate, NewAppleScepChallenge, NewAppleUserChannel,
};
pub use services::{
    NewServiceOutboxRow, ServiceOutboxKind, ServiceOutboxRow, ServiceOutboxState,
    TenantServiceLink, TenantServiceLinkStatus,
};

/// A storage backend for Mattrax metadata.
///
/// The trait is object-safe, so a backend can be shared as an `Arc<dyn Depot>`.
#[async_trait]
pub trait Depot: Send + Sync {
    /// The backend name, e.g. `"sqlite"` or `"mysql"`.
    fn kind(&self) -> &'static str;

    /// Check that the backend is reachable and usable.
    async fn health(&self) -> Result<(), Error>;

    /// Create a tenant with its genesis deployment, activated, and its access
    /// index, in one transaction. Returns `Exists` when the ID is already taken.
    async fn tenant_create(
        &self,
        tenant: NewTenant,
        genesis: NewDeployment,
        created_by: &Actor,
        grants: &[[u8; 32]],
    ) -> Result<TenantCreate, Error>;
    /// Active tenant by id. A soft-deleted tenant returns `None`.
    async fn tenant_get(&self, id: &TenantId) -> Result<Option<Tenant>, Error>;
    /// Any tenant by id, including soft-deleted ones that purge hasn't removed.
    async fn tenant_get_any(&self, id: &TenantId) -> Result<Option<Tenant>, Error>;
    /// Who created a tenant, including soft-deleted ones.
    async fn tenant_created_by(&self, id: &TenantId) -> Result<Option<Actor>, Error>;
    /// A tenant's enrollment token, including soft-deleted tenants.
    async fn tenant_enrollment_token(&self, id: &TenantId) -> Result<Option<String>, Error>;
    /// Every active tenant, for background PKI and maintenance workers.
    async fn tenant_list_active(&self) -> Result<Vec<Tenant>, Error> {
        Err(unsupported("tenant list active"))
    }
    /// Soft-delete a tenant. Its grants and link are kept until purge.
    async fn tenant_delete(&self, id: &TenantId) -> Result<TenantDelete, Error>;
    /// Restore a soft-deleted tenant within its 30-day window.
    async fn tenant_restore(&self, id: &TenantId) -> Result<TenantRestore, Error>;
    /// Atomically claims due tenants so only one replica works on each.
    async fn tenant_claim_purge(&self, now: Timestamp, limit: u32) -> Result<Vec<TenantId>, Error>;
    /// Deletes every depot row for a claimed tenant in one transaction.
    async fn tenant_purge_finish(&self, id: &TenantId) -> Result<bool, Error>;

    /// Create a session. Its `secret_sha256` is unique.
    async fn session_create(&self, session: NewSession) -> Result<(), Error>;
    /// The session whose secret hashes to `secret_sha256`, revoked or not.
    async fn session_by_secret(&self, secret_sha256: &[u8; 32]) -> Result<Option<SessionRecord>, Error>;
    async fn session_get(&self, id: &SessionId) -> Result<Option<SessionRecord>, Error>;
    /// Replace a session's claims if `claims_checked_at` still equals `expected`. Returns whether it did.
    async fn session_refresh_claims(
        &self,
        id: &SessionId,
        expected: Timestamp,
        update: SessionClaimsUpdate,
    ) -> Result<bool, Error>;
    /// Revoke a session. Returns whether it was live.
    async fn session_revoke(&self, id: &SessionId, now: Timestamp) -> Result<bool, Error>;
    /// Delete revoked sessions and sessions whose claims were checked before `claims_checked_before`.
    async fn session_purge(&self, claims_checked_before: Timestamp) -> Result<u64, Error>;

    /// The tenants whose access index holds any of `lookup_hashes`. Candidates only: callers evaluate each one in full.
    async fn tenant_grants_lookup(&self, lookup_hashes: &[[u8; 32]]) -> Result<Vec<TenantId>, Error>;

    /// List secrets, newest version metadata per name. Deleted secrets are
    /// hidden unless `include_deleted` is set.
    async fn secret_list(
        &self,
        tenant: &TenantId,
        include_deleted: bool,
    ) -> Result<Vec<SecretInfo>, Error>;
    /// Append a new immutable version to a secret, numbering from 1 per name.
    async fn secret_create(
        &self,
        tenant: &TenantId,
        name: &SecretName,
        envelope: &Envelope,
    ) -> Result<SecretVersionInfo, Error>;
    /// Soft-delete a secret. Versions still referenced by a deployment are kept.
    async fn secret_delete(&self, tenant: &TenantId, name: &SecretName) -> Result<bool, Error>;

    /// The stored envelope for an exact secret version, including soft-deleted
    /// secrets whose version is still kept.
    async fn secret_version_get(
        &self,
        tenant: &TenantId,
        name: &SecretName,
        version: u32,
    ) -> Result<Option<Envelope>, Error> {
        let _ = (tenant, name, version);
        Err(unsupported("secret version get"))
    }

    async fn deployment_create(
        &self,
        tenant: &TenantId,
        deployment: NewDeployment,
        created_by: &Actor,
    ) -> Result<DeploymentCreate, Error>;
    async fn deployment_list(&self, tenant: &TenantId, page: Page)
    -> Result<DeploymentPage, Error>;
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
    ) -> Result<Vec<(SecretRef, Envelope)>, Error>;
    /// Activate a deployment: append an activation, move the tenant's active
    /// version, replace its access index and set its domain, in one transaction.
    async fn deployment_approve(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
        approved_by: &Actor,
        plan: ActivationPlan,
    ) -> Result<DeploymentApprove, Error>;
    /// Hashes not present in the tenant's `files` table.
    async fn missing_files(
        &self,
        tenant: &TenantId,
        hashes: &[Sha256],
    ) -> Result<Vec<Sha256>, Error>;
    /// Record an uploaded file in the tenant's `files` table.
    async fn file_record(&self, tenant: &TenantId, file: &FileInfo) -> Result<(), Error>;

    /// Look up the stable policy identity assigned to a configuration source.
    async fn policy_mapping_get(
        &self,
        tenant: &TenantId,
        source_key: &str,
    ) -> Result<Option<(PolicyId, String)>, Error> {
        let _ = (tenant, source_key);
        Err(unsupported("policy mapping get"))
    }

    /// Record a policy source's stable identity and current revision.
    async fn policy_mapping_put(
        &self,
        tenant: &TenantId,
        source_key: &str,
        policy_id: &PolicyId,
        revision: &str,
    ) -> Result<(), Error> {
        let _ = (tenant, source_key, policy_id, revision);
        Err(unsupported("policy mapping put"))
    }

    /// Store an immutable compiled declaration keyed by identifier and token.
    async fn declaration_put(
        &self,
        tenant: &TenantId,
        declaration: &Declaration,
    ) -> Result<(), Error> {
        let _ = (tenant, declaration);
        Err(unsupported("declaration put"))
    }

    /// Load declarations by reference.
    async fn declarations_get(
        &self,
        tenant: &TenantId,
        refs: &[DeclarationRef],
    ) -> Result<Vec<Declaration>, Error> {
        let _ = (tenant, refs);
        Err(unsupported("declarations get"))
    }

    /// Store an immutable manifest keyed by its token.
    async fn manifest_put(&self, tenant: &TenantId, manifest: &Manifest) -> Result<(), Error> {
        let _ = (tenant, manifest);
        Err(unsupported("manifest put"))
    }

    /// Load a manifest by token.
    async fn manifest_get(
        &self,
        tenant: &TenantId,
        token: &Sha256,
    ) -> Result<Option<Manifest>, Error> {
        let _ = (tenant, token);
        Err(unsupported("manifest get"))
    }

    /// Associate a deployment version with the Android manifest it compiles to.
    async fn deployment_manifest_set(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
        manifest_token: &Sha256,
    ) -> Result<(), Error> {
        let _ = (tenant, version, manifest_token);
        Err(unsupported("deployment manifest set"))
    }

    /// The Android manifest token of a deployment, if it has Android policies.
    async fn deployment_manifest_get(
        &self,
        tenant: &TenantId,
        version: DeploymentVersion,
    ) -> Result<Option<Sha256>, Error> {
        let _ = (tenant, version);
        Err(unsupported("deployment manifest get"))
    }

    /// Find an active tenant configured for a discovery domain.
    async fn tenant_find_by_domain(&self, domain: &str) -> Result<Option<Tenant>, Error> {
        let _ = domain;
        Err(unsupported("tenant find by domain"))
    }

    async fn enrollment_token_create(&self, token: NewEnrollmentToken) -> Result<(), Error> {
        let _ = token;
        Err(unsupported("enrollment token create"))
    }

    async fn enrollment_token_get(
        &self,
        token_sha256: &[u8; 32],
    ) -> Result<Option<EnrollmentTokenRecord>, Error> {
        let _ = token_sha256;
        Err(unsupported("enrollment token get"))
    }

    async fn enrollment_session_create(&self, session: NewEnrollmentSession) -> Result<(), Error> {
        let _ = session;
        Err(unsupported("enrollment session create"))
    }

    async fn enrollment_session_get(
        &self,
        id: &EnrollmentSessionId,
    ) -> Result<Option<EnrollmentSessionRecord>, Error> {
        let _ = id;
        Err(unsupported("enrollment session get"))
    }

    async fn enrollment_session_find_by_token_key(
        &self,
        token_sha256: &[u8; 32],
        csr_key: &str,
    ) -> Result<Option<EnrollmentSessionRecord>, Error> {
        let _ = (token_sha256, csr_key);
        Err(unsupported("enrollment session find by token key"))
    }

    async fn enrollment_session_authorize(
        &self,
        id: &EnrollmentSessionId,
        code_sha256: [u8; 32],
        approver: &Email,
        now: Timestamp,
    ) -> Result<Option<EnrollmentSessionRecord>, Error> {
        let _ = (id, code_sha256, approver, now);
        Err(unsupported("enrollment session authorize"))
    }

    async fn enrollment_complete(
        &self,
        completion: EnrollmentCompletion,
    ) -> Result<EnrollmentCompleteOutcome, Error> {
        let _ = completion;
        Err(unsupported("enrollment complete"))
    }

    async fn device_get(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
    ) -> Result<Option<DeviceRecord>, Error> {
        let _ = (tenant, id);
        Err(unsupported("device get"))
    }

    async fn device_list(
        &self,
        tenant: &TenantId,
        filter: DeviceFilter,
    ) -> Result<DevicePage, Error> {
        let _ = (tenant, filter);
        Err(unsupported("device list"))
    }

    async fn device_sync(
        &self,
        update: DeviceSyncUpdate,
    ) -> Result<Option<DeviceSyncOutcome>, Error> {
        let _ = update;
        Err(unsupported("device sync"))
    }

    /// Distinct devices in `devices` and `apple_devices` that checked in during
    /// `[start, end)`. Unenrolled devices still count if they checked in then.
    async fn tenant_active_device_count(
        &self,
        tenant: &TenantId,
        start: Timestamp,
        end: Timestamp,
    ) -> Result<u32, Error> {
        let _ = (tenant, start, end);
        Err(unsupported("count active tenant devices"))
    }

    async fn device_action_create(
        &self,
        action: NewDeviceAction,
    ) -> Result<DeviceActionCreateOutcome, Error> {
        let _ = action;
        Err(unsupported("device action create"))
    }

    async fn device_action_get(
        &self,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
    ) -> Result<Option<DeviceActionRecord>, Error> {
        let _ = (tenant, device_id, id);
        Err(unsupported("device action get"))
    }

    async fn device_action_list(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<Vec<DeviceActionRecord>, Error> {
        let _ = (tenant, device_id);
        Err(unsupported("device action list"))
    }

    async fn device_action_cancel(
        &self,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
        now: Timestamp,
    ) -> Result<DeviceActionCancelOutcome, Error> {
        let _ = (tenant, device_id, id, now);
        Err(unsupported("device action cancel"))
    }

    /// Complete pending actions of one type when the device checks in.
    async fn device_action_complete_pending(
        &self,
        tenant: &TenantId,
        device_id: &str,
        platform: DevicePlatform,
        action_type: &str,
        now: Timestamp,
    ) -> Result<Vec<DeviceActionRecord>, Error> {
        let _ = (tenant, device_id, platform, action_type, now);
        Err(unsupported("device action complete pending"))
    }

    /// Record that a wake for a pending action reached the push service or device.
    async fn device_action_mark_delivered(
        &self,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
        now: Timestamp,
    ) -> Result<Option<DeviceActionRecord>, Error> {
        let _ = (tenant, device_id, id, now);
        Err(unsupported("device action mark delivered"))
    }

    /// Fail a pending action that can no longer be delivered.
    async fn device_action_fail(
        &self,
        tenant: &TenantId,
        device_id: &str,
        id: &str,
        error: &str,
        now: Timestamp,
    ) -> Result<Option<DeviceActionRecord>, Error> {
        let _ = (tenant, device_id, id, error, now);
        Err(unsupported("device action fail"))
    }

    /// Remove a device that is no longer managed and its dependent rows.
    async fn device_delete(
        &self,
        tenant: &TenantId,
        platform: DevicePlatform,
        device_id: &str,
    ) -> Result<DeviceDeleteOutcome, Error> {
        let _ = (tenant, platform, device_id);
        Err(unsupported("device delete"))
    }

    /// Record a device-initiated unenroll notice.
    async fn device_user_unenroll(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        reason: Option<&str>,
        now: Timestamp,
    ) -> Result<Option<DeviceRecord>, Error> {
        let _ = (tenant, id, reason, now);
        Err(unsupported("device user unenroll"))
    }

    /// Record a device's unenroll completion report.
    async fn device_report_unenrolled(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        reason: Option<&str>,
        now: Timestamp,
    ) -> Result<Option<DeviceRecord>, Error> {
        let _ = (tenant, id, reason, now);
        Err(unsupported("device report unenrolled"))
    }

    /// Atomically advance a device's last accepted request sequence.
    ///
    /// Returns `true` when `sequence` is greater than the stored sequence.
    async fn device_advance_request_sequence(
        &self,
        tenant: &TenantId,
        id: &DeviceId,
        sequence: u64,
    ) -> Result<bool, Error> {
        let _ = (tenant, id, sequence);
        Err(unsupported("device advance request sequence"))
    }

    async fn certificate_lookup(
        &self,
        issuer_id: &str,
        serial: &str,
    ) -> Result<CertificateLookup, Error> {
        let _ = (issuer_id, serial);
        Err(unsupported("certificate lookup"))
    }

    async fn certificate_get(
        &self,
        tenant: &TenantId,
        id: &android_dm_protocol::CertificateId,
    ) -> Result<Option<IssuedCertificateRecord>, Error> {
        let _ = (tenant, id);
        Err(unsupported("certificate get"))
    }

    async fn certificate_set_pending(
        &self,
        tenant: &TenantId,
        device: &DeviceId,
        certificate: NewIssuedCertificate,
        now: Timestamp,
    ) -> Result<CertificatePending, Error> {
        let _ = (tenant, device, certificate, now);
        Err(unsupported("certificate set pending"))
    }

    async fn certificate_activate(
        &self,
        tenant: &TenantId,
        device: &DeviceId,
        certificate_id: &android_dm_protocol::CertificateId,
        now: Timestamp,
    ) -> Result<CertificateActivate, Error> {
        let _ = (tenant, device, certificate_id, now);
        Err(unsupported("certificate activate"))
    }

    async fn wake_list_after(
        &self,
        device: &DeviceId,
        after_id: i64,
        limit: u32,
    ) -> Result<Vec<WakeRow>, Error> {
        let _ = (device, after_id, limit);
        Err(unsupported("wake list"))
    }

    async fn wake_latest_id(&self) -> Result<i64, Error> {
        Err(unsupported("wake latest id"))
    }

    async fn pki_state_get(&self, key: &str) -> Result<Option<PkiStateRecord>, Error> {
        let _ = key;
        Err(unsupported("pki state get"))
    }

    async fn pki_state_put(&self, key: &str, value: &str, now: Timestamp) -> Result<(), Error> {
        let _ = (key, value, now);
        Err(unsupported("pki state put"))
    }

    async fn lease_acquire(
        &self,
        name: &str,
        holder: &str,
        now: Timestamp,
        expires_at: Timestamp,
    ) -> Result<bool, Error> {
        let _ = (name, holder, now, expires_at);
        Err(unsupported("lease acquire"))
    }

    async fn lease_release(&self, name: &str, holder: &str) -> Result<bool, Error> {
        let _ = (name, holder);
        Err(unsupported("lease release"))
    }

    /// Insert a value unless a live one exists under `kind` and `key`. A value
    /// whose `expires_at` is not after `now` counts as absent. Returns whether
    /// the value was inserted.
    async fn ephemeral_insert(
        &self,
        kind: &str,
        key: &str,
        value: &[u8],
        expires_at: Timestamp,
        now: Timestamp,
    ) -> Result<bool, Error>;

    /// The live value under `kind` and `key`, if any.
    async fn ephemeral_get(
        &self,
        kind: &str,
        key: &str,
        now: Timestamp,
    ) -> Result<Option<Vec<u8>>, Error>;

    /// Replace a live value with `new_value` only if its SHA-256 is
    /// `expected_sha256`. Returns whether the value was replaced. The expiry
    /// is unchanged.
    async fn ephemeral_update(
        &self,
        kind: &str,
        key: &str,
        expected_sha256: &Sha256,
        new_value: &[u8],
        now: Timestamp,
    ) -> Result<bool, Error>;

    /// Atomically delete a live value and return it. Expired values are
    /// deleted and return `None`.
    async fn ephemeral_take(
        &self,
        kind: &str,
        key: &str,
        now: Timestamp,
    ) -> Result<Option<Vec<u8>>, Error>;

    /// Delete every value that has expired at `now`. Returns the number of
    /// rows deleted.
    async fn ephemeral_purge(&self, now: Timestamp) -> Result<u64, Error>;

    /// Clean expired enrollment material and old manifests, and move devices
    /// whose work profile disappeared past the confirmation window to
    /// `unenroll_unconfirmed`.
    async fn android_cleanup(
        &self,
        now: Timestamp,
        pending_cert_cutoff: Timestamp,
        unenroll_window_cutoff: Timestamp,
    ) -> Result<CleanupCounts, Error> {
        let _ = (now, pending_cert_cutoff, unenroll_window_cutoff);
        Err(unsupported("android cleanup"))
    }

    async fn apple_device_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        let _ = (tenant, id);
        Err(unsupported("apple device get"))
    }

    async fn apple_device_get_by_udid(
        &self,
        tenant: &TenantId,
        udid: &str,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        let _ = (tenant, udid);
        Err(unsupported("apple device get by udid"))
    }

    async fn apple_device_get_by_certificate(
        &self,
        certificate_id: &str,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        let _ = certificate_id;
        Err(unsupported("apple device get by certificate"))
    }

    async fn apple_device_list(
        &self,
        tenant: &TenantId,
        filter: AppleDeviceFilter,
    ) -> Result<AppleDevicePage, Error> {
        let _ = (tenant, filter);
        Err(unsupported("apple device list"))
    }

    async fn apple_device_count(&self, tenant: &TenantId) -> Result<u32, Error> {
        let _ = tenant;
        Err(unsupported("apple device count"))
    }

    /// Enrolling and enrolled devices that last authenticated with a
    /// certificate issued through `enrollment_id`.
    async fn apple_enrollment_device_count(
        &self,
        tenant: &TenantId,
        enrollment_id: &str,
    ) -> Result<u32, Error> {
        let _ = (tenant, enrollment_id);
        Err(unsupported("apple enrollment device count"))
    }

    async fn apple_device_authenticate(
        &self,
        input: AppleAuthenticateInput,
    ) -> Result<AppleAuthenticateOutcome, Error> {
        let _ = input;
        Err(unsupported("apple device authenticate"))
    }

    async fn apple_device_token_update(
        &self,
        tenant: &TenantId,
        device_id: &str,
        input: AppleTokenUpdateInput,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        let _ = (tenant, device_id, input);
        Err(unsupported("apple device token update"))
    }

    async fn apple_device_checkout(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<Option<AppleDeviceRecord>, Error> {
        let _ = (tenant, device_id, now);
        Err(unsupported("apple device checkout"))
    }

    async fn apple_device_set_bootstrap_token(
        &self,
        tenant: &TenantId,
        device_id: &str,
        token: Option<Vec<u8>>,
        now: Timestamp,
    ) -> Result<bool, Error> {
        let _ = (tenant, device_id, token, now);
        Err(unsupported("apple device set bootstrap token"))
    }

    async fn apple_device_set_facts(
        &self,
        tenant: &TenantId,
        device_id: &str,
        facts: &str,
        manifest_token: Option<&Sha256>,
        now: Timestamp,
    ) -> Result<bool, Error> {
        let _ = (tenant, device_id, facts, manifest_token, now);
        Err(unsupported("apple device set facts"))
    }

    async fn apple_device_set_supervised(
        &self,
        tenant: &TenantId,
        device_id: &str,
        supervised: bool,
        now: Timestamp,
    ) -> Result<bool, Error> {
        let _ = (tenant, device_id, supervised, now);
        Err(unsupported("apple device set supervised"))
    }

    async fn apple_device_set_manifest(
        &self,
        tenant: &TenantId,
        device_id: &str,
        manifest_token: &Sha256,
        now: Timestamp,
    ) -> Result<bool, Error> {
        let _ = (tenant, device_id, manifest_token, now);
        Err(unsupported("apple device set manifest"))
    }

    async fn apple_device_touch(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<bool, Error> {
        let _ = (tenant, device_id, now);
        Err(unsupported("apple device touch"))
    }

    async fn apple_device_clear_push(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<bool, Error> {
        let _ = (tenant, device_id);
        Err(unsupported("apple device clear push"))
    }

    async fn apple_device_set_state(
        &self,
        tenant: &TenantId,
        device_id: &str,
        state: AppleDeviceState,
        now: Timestamp,
    ) -> Result<AppleDeviceStateUpdate, Error> {
        let _ = (tenant, device_id, state, now);
        Err(unsupported("apple device set state"))
    }

    async fn apple_user_channel_upsert(
        &self,
        channel: NewAppleUserChannel,
    ) -> Result<AppleUserChannelRecord, Error> {
        let _ = channel;
        Err(unsupported("apple user channel upsert"))
    }

    async fn apple_user_channel_list(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<Vec<AppleUserChannelRecord>, Error> {
        let _ = (tenant, device_id);
        Err(unsupported("apple user channel list"))
    }

    async fn apple_user_channel_get(
        &self,
        tenant: &TenantId,
        device_id: &str,
        user_id: &str,
    ) -> Result<Option<AppleUserChannelRecord>, Error> {
        let _ = (tenant, device_id, user_id);
        Err(unsupported("apple user channel get"))
    }

    async fn apple_user_channel_clear_push(
        &self,
        tenant: &TenantId,
        device_id: &str,
        user_id: &str,
    ) -> Result<bool, Error> {
        let _ = (tenant, device_id, user_id);
        Err(unsupported("apple user channel clear push"))
    }

    async fn apple_enrollment_create(
        &self,
        enrollment: NewAppleEnrollment,
    ) -> Result<AppleEnrollmentRecord, Error> {
        let _ = enrollment;
        Err(unsupported("apple enrollment create"))
    }

    async fn apple_enrollment_get_by_token(
        &self,
        token_sha256: &[u8; 32],
    ) -> Result<Option<AppleEnrollmentRecord>, Error> {
        let _ = token_sha256;
        Err(unsupported("apple enrollment get by token"))
    }

    async fn apple_enrollment_delete(&self, tenant: &TenantId, id: &str) -> Result<bool, Error> {
        let _ = (tenant, id);
        Err(unsupported("apple enrollment delete"))
    }

    async fn apple_scep_challenge_create(
        &self,
        challenge: NewAppleScepChallenge,
    ) -> Result<(), Error> {
        let _ = challenge;
        Err(unsupported("apple scep challenge create"))
    }

    async fn apple_scep_challenge_consume(
        &self,
        challenge_sha256: &[u8; 32],
        now: Timestamp,
    ) -> Result<Option<AppleScepChallengeRecord>, Error> {
        let _ = (challenge_sha256, now);
        Err(unsupported("apple scep challenge consume"))
    }

    async fn apple_ca_current(&self, tenant: &TenantId) -> Result<Option<AppleCaRecord>, Error> {
        let _ = tenant;
        Err(unsupported("apple ca current"))
    }

    async fn apple_ca_history(&self, tenant: &TenantId) -> Result<Vec<AppleCaRecord>, Error> {
        let _ = tenant;
        Err(unsupported("apple ca history"))
    }

    async fn apple_ca_add(&self, ca: NewAppleCa) -> Result<AppleCaRecord, Error> {
        let _ = ca;
        Err(unsupported("apple ca add"))
    }

    async fn apple_certificate_create(
        &self,
        cert: NewAppleIssuedCertificate,
    ) -> Result<AppleIssuedCertificateRecord, Error> {
        let _ = cert;
        Err(unsupported("apple certificate create"))
    }

    async fn apple_certificate_find_by_serial(
        &self,
        serial: &str,
    ) -> Result<Option<AppleIssuedCertificateRecord>, Error> {
        let _ = serial;
        Err(unsupported("apple certificate find by serial"))
    }

    async fn apple_certificate_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<AppleIssuedCertificateRecord>, Error> {
        let _ = (tenant, id);
        Err(unsupported("apple certificate get"))
    }

    async fn apple_certificate_bind_device(
        &self,
        tenant: &TenantId,
        certificate_id: &str,
        device_id: &str,
    ) -> Result<bool, Error> {
        let _ = (tenant, certificate_id, device_id);
        Err(unsupported("apple certificate bind device"))
    }

    async fn apple_certificate_revoke_for_device(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<u32, Error> {
        let _ = (tenant, device_id, now);
        Err(unsupported("apple certificate revoke for device"))
    }

    async fn apple_command_queue(
        &self,
        command: NewAppleCommand,
    ) -> Result<AppleCommandRecord, Error> {
        let _ = command;
        Err(unsupported("apple command queue"))
    }

    async fn apple_command_next(
        &self,
        tenant: &TenantId,
        device_id: &str,
        now: Timestamp,
    ) -> Result<Option<AppleCommandRecord>, Error> {
        let _ = (tenant, device_id, now);
        Err(unsupported("apple command next"))
    }

    async fn apple_command_complete(
        &self,
        tenant: &TenantId,
        command_id: &str,
        status: &str,
        result: Option<&str>,
        now: Timestamp,
    ) -> Result<bool, Error> {
        let _ = (tenant, command_id, status, result, now);
        Err(unsupported("apple command complete"))
    }

    async fn apple_command_list(
        &self,
        tenant: &TenantId,
        device_id: &str,
    ) -> Result<Vec<AppleCommandRecord>, Error> {
        let _ = (tenant, device_id);
        Err(unsupported("apple command list"))
    }

    async fn tenant_service_link_get(
        &self,
        tenant: &TenantId,
    ) -> Result<Option<TenantServiceLink>, Error> {
        let _ = tenant;
        Err(unsupported("get tenant service link"))
    }
    async fn tenant_service_link_list(&self) -> Result<Vec<TenantServiceLink>, Error> {
        Err(unsupported("list tenant service links"))
    }
    async fn tenant_service_link_save(&self, link: &TenantServiceLink) -> Result<(), Error> {
        let _ = link;
        Err(unsupported("save tenant service link"))
    }
    async fn tenant_service_link_delete(&self, tenant: &TenantId) -> Result<bool, Error> {
        let _ = tenant;
        Err(unsupported("delete tenant service link"))
    }
    async fn service_outbox_insert(
        &self,
        row: NewServiceOutboxRow,
    ) -> Result<ServiceOutboxRow, Error> {
        let _ = row;
        Err(unsupported("insert service outbox row"))
    }
    async fn service_outbox_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<ServiceOutboxRow>, Error> {
        let _ = (tenant, id);
        Err(unsupported("get service outbox row"))
    }
    async fn service_outbox_list_for_tenant(
        &self,
        tenant: &TenantId,
    ) -> Result<Vec<ServiceOutboxRow>, Error> {
        let _ = tenant;
        Err(unsupported("list service outbox rows"))
    }
    /// Claim pending rows due at `now`, leasing them until `lease_until`.
    async fn service_outbox_claim_due(
        &self,
        now: Timestamp,
        lease_until: Timestamp,
        limit: u32,
    ) -> Result<Vec<ServiceOutboxRow>, Error> {
        let _ = (now, lease_until, limit);
        Err(unsupported("claim service outbox rows"))
    }
    async fn service_outbox_save(&self, row: &ServiceOutboxRow) -> Result<bool, Error> {
        let _ = row;
        Err(unsupported("save service outbox row"))
    }
    async fn service_outbox_fail_pending(
        &self,
        tenant: &TenantId,
        error: &str,
        now: Timestamp,
    ) -> Result<u32, Error> {
        let _ = (tenant, error, now);
        Err(unsupported("fail pending service outbox rows"))
    }
    async fn service_outbox_make_due(
        &self,
        tenant: &TenantId,
        now: Timestamp,
    ) -> Result<u32, Error> {
        let _ = (tenant, now);
        Err(unsupported("make service outbox rows due"))
    }
    /// Move pending rows past `expires_at` to failed and return them.
    async fn service_outbox_expire(&self, now: Timestamp) -> Result<Vec<ServiceOutboxRow>, Error> {
        let _ = now;
        Err(unsupported("expire service outbox rows"))
    }
    /// Delete done rows after 7 days and failed rows after 30 days.
    async fn service_outbox_prune(&self, now: Timestamp) -> Result<u32, Error> {
        let _ = now;
        Err(unsupported("prune service outbox rows"))
    }

    async fn apple_apns_request_create(
        &self,
        request: NewAppleApnsRequest,
    ) -> Result<AppleApnsRequestRecord, Error> {
        let _ = request;
        Err(unsupported("apple apns request create"))
    }

    async fn apple_apns_request_get(
        &self,
        tenant: &TenantId,
        id: &str,
    ) -> Result<Option<AppleApnsRequestRecord>, Error> {
        let _ = (tenant, id);
        Err(unsupported("apple apns request get"))
    }

    async fn apple_apns_request_list(
        &self,
        tenant: &TenantId,
    ) -> Result<Vec<AppleApnsRequestRecord>, Error> {
        let _ = tenant;
        Err(unsupported("apple apns request list"))
    }

    async fn apple_apns_request_set_state(
        &self,
        tenant: &TenantId,
        id: &str,
        state: &str,
        plist: Option<&[u8]>,
        now: Timestamp,
    ) -> Result<bool, Error> {
        let _ = (tenant, id, state, plist, now);
        Err(unsupported("apple apns request set state"))
    }

    /// Attach a validated certificate to a request and mark it imported.
    async fn apple_apns_request_complete(
        &self,
        tenant: &TenantId,
        id: &str,
        import: AppleApnsImport,
    ) -> Result<bool, Error> {
        let _ = (tenant, id, import);
        Err(unsupported("apple apns request complete"))
    }
}

fn unsupported(operation: &'static str) -> Error {
    Error::backend(
        operation,
        std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "depot backend does not implement this operation",
        ),
    )
}

/// A tenant to create.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewTenant {
    /// Chosen by the client, a ULID.
    pub id: TenantId,
    pub name: String,
    /// The enrollment URL's token, random and unique.
    pub enrollment_token: String,
    pub created_at: Timestamp,
}

/// The outcome of creating a tenant.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum TenantCreate {
    Created(Tenant),
    /// The ID is taken. Carries who created the tenant, so the caller can tell a retry from a clash.
    Exists { created_by: Actor },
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
    /// `server`, `server@<tenant_id>` or `<tenant_id>/<provider_id>`.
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

/// New claims after a successful refresh with the IdP.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionClaimsUpdate {
    pub claims: String,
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
