//! Shared conformance suite for every `Depot` backend.
//!
//! SQLite runs this in memory and MySQL runs it when `MATTRAX_TEST_MYSQL_URL`
//! is configured. Each case creates fresh unique identifiers so the suite can
//! be run repeatedly against the same database.

mod concurrency;

use crate::*;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use android_dm_declarations::{
    Declaration, DeclarationId, DeclarationRef, DeclarationState, DeclarationStatus, Manifest,
    PolicyId,
};
use android_dm_policy::{DeviceFacts, ManagementMode};
use android_dm_protocol::{
    CertificateId, Command, CommandAck, CommandId, CommandOutcome, DeviceId, EnrollmentSessionId,
    WakeReason,
};
use mttx_domain::{
    Actor, Deployment, DeploymentStatus, DeploymentVersion, Email, Envelope, FileInfo, Issue,
    LoginId, SecretName, SecretRef, SessionId, SessionKind, SessionPrincipal, Sha256, TenantId,
    Timestamp, TokenId,
};

use crate::apple::{
    AppleApnsImport, AppleAuthenticateInput, AppleDeviceFilter, AppleDeviceState,
    AppleTokenUpdateInput, NewAppleApnsRequest, NewAppleCa, NewAppleCommand, NewAppleEnrollment,
    NewAppleIssuedCertificate, NewAppleScepChallenge, NewAppleUserChannel,
};
use crate::{
    Caller, CertificateActivate, CertificateKind, CertificateLookup, CertificatePending,
    DeploymentApprove, DeploymentCreate, DeploymentPromote, Depot, DeviceActionCancelOutcome,
    DeviceActionCreateOutcome, DeviceDeleteOutcome, DeviceFilter, DevicePlatform, DeviceRecord,
    DeviceState, DeviceSyncUpdate, EnrollmentCompleteOutcome, EnrollmentCompletion,
    IssuedCertificateRecord, LoginVerify, NewDeployment, NewDeviceAction, NewEnrollmentSession,
    NewEnrollmentToken, NewIssuedCertificate, NewLogin, NewSession, NewTenant, NextSessionTokens,
    Page, RefreshProof, SessionRefresh, TenantCreate, TenantDelete, TenantRestore,
};

fn ok<T, E: fmt::Debug>(result: Result<T, E>) -> T {
    result.unwrap_or_else(|error| panic!("depot call failed: {error:?}"))
}

fn some<T>(value: Option<T>, what: &str) -> T {
    value.unwrap_or_else(|| panic!("expected Some: {what}"))
}

fn email(tag: &str) -> Email {
    let unique = TenantId::generate();
    Email::parse(format!("{tag}-{unique}@example.test"))
        .unwrap_or_else(|e| panic!("invalid test email: {e}"))
}

fn secret(name: &str) -> SecretName {
    SecretName::parse(name).unwrap_or_else(|error| panic!("invalid test secret name: {error}"))
}

fn sha(tag: &str) -> Sha256 {
    Sha256::from_bytes(tag.as_bytes())
}

fn version(value: u32) -> DeploymentVersion {
    DeploymentVersion::new(value)
        .unwrap_or_else(|error| panic!("invalid test deployment version: {error}"))
}

fn envelope(ciphertext: &str) -> Envelope {
    Envelope {
        v: 1,
        kid: "01234567".to_owned(),
        nonce: "test-nonce".to_owned(),
        ciphertext: ciphertext.to_owned(),
    }
}

fn account(email: &Email) -> Actor {
    Actor::Account {
        email: email.clone(),
    }
}

fn tenant_new(id: TenantId, name: impl AsRef<str>, created_at: Timestamp) -> NewTenant {
    NewTenant {
        id,
        name: name.as_ref().to_owned(),
        created_at,
    }
}

fn deployment_new(config: &str, accounts: &[Email]) -> NewDeployment {
    NewDeployment {
        config: sha(config),
        message: None,
        secrets: Vec::new(),
        files: Vec::new(),
        accounts: accounts.to_vec(),
        warnings: Vec::new(),
    }
}

trait DeploymentSpec {
    fn message(self, value: &str) -> Self;
    fn secrets(self, value: Vec<SecretRef>) -> Self;
    fn files(self, value: Vec<Sha256>) -> Self;
    fn warnings(self, value: Vec<Issue>) -> Self;
}

impl DeploymentSpec for NewDeployment {
    fn message(mut self, value: &str) -> Self {
        self.message = Some(value.to_owned());
        self
    }
    fn secrets(mut self, value: Vec<SecretRef>) -> Self {
        self.secrets = value;
        self
    }
    fn files(mut self, value: Vec<Sha256>) -> Self {
        self.files = value;
        self
    }
    fn warnings(mut self, value: Vec<Issue>) -> Self {
        self.warnings = value;
        self
    }
}

fn sync_update(t: &TenantId, dev: &DeviceId, now: Timestamp) -> DeviceSyncUpdate {
    DeviceSyncUpdate {
        tenant_id: t.clone(),
        device_id: dev.clone(),
        manifest_token: None,
        status_token: None,
        statuses: None,
        facts: DeviceFacts::default(),
        command_acks: Vec::new(),
        last_error: None,
        now,
    }
}

trait SyncSpec {
    fn manifest(self, token: &Sha256) -> Self;
    fn facts(self, facts: DeviceFacts) -> Self;
    fn acks(self, acks: Vec<CommandAck>) -> Self;
}

impl SyncSpec for DeviceSyncUpdate {
    fn manifest(mut self, token: &Sha256) -> Self {
        self.manifest_token = Some(token.clone());
        self
    }
    fn facts(mut self, facts: DeviceFacts) -> Self {
        self.facts = facts;
        self
    }
    fn acks(mut self, acks: Vec<CommandAck>) -> Self {
        self.command_acks = acks;
        self
    }
}

async fn create_action(
    d: &dyn Depot,
    platform: DevicePlatform,
    t: &TenantId,
    id: &str,
    dev: &str,
    action: &str,
    at: Timestamp,
    a: &Actor,
) -> DeviceActionRecord {
    let input = action_request(t, id, dev, platform, action, at, a);
    match ok(d.device_action_create(input).await) {
        DeviceActionCreateOutcome::Created(record) => record,
        other => panic!("unexpected create outcome: {other:?}"),
    }
}

async fn create_android_action(
    d: &dyn Depot,
    t: &TenantId,
    id: &str,
    dev: &str,
    action: &str,
    at: Timestamp,
    a: &Actor,
) -> DeviceActionRecord {
    create_action(d, DevicePlatform::Android, t, id, dev, action, at, a).await
}

async fn create_apple_action(
    d: &dyn Depot,
    t: &TenantId,
    id: &str,
    dev: &str,
    action: &str,
    at: Timestamp,
    a: &Actor,
) -> DeviceActionRecord {
    create_action(d, DevicePlatform::Apple, t, id, dev, action, at, a).await
}

async fn get_action(d: &dyn Depot, t: &TenantId, dev: &str, id: &str) -> DeviceActionRecord {
    some(ok(d.device_action_get(t, dev, id).await), "device action")
}

fn apple_auth(
    t: &TenantId,
    new_device_id: &str,
    udid: &str,
    certificate_id: impl AsRef<str>,
    now: Timestamp,
) -> AppleAuthenticateInput {
    AppleAuthenticateInput {
        tenant_id: t.clone(),
        new_device_id: new_device_id.to_owned(),
        udid: udid.to_owned(),
        certificate_id: certificate_id.as_ref().to_owned(),
        enrollment_id: None,
        device_name: None,
        model: None,
        model_identifier: None,
        product_name: None,
        os_version: None,
        build_version: None,
        serial_number: None,
        now,
    }
}

fn apple_token_update(
    topic: &str,
    token: Vec<u8>,
    push_magic: &str,
    now: Timestamp,
) -> AppleTokenUpdateInput {
    AppleTokenUpdateInput {
        topic: topic.to_owned(),
        token,
        push_magic: push_magic.to_owned(),
        unlock_token: None,
        awaiting_configuration: None,
        now,
    }
}

fn apple_command(
    t: &TenantId,
    dev: impl AsRef<str>,
    id: &str,
    command_type: &str,
    created_at: Timestamp,
) -> NewAppleCommand {
    NewAppleCommand {
        id: id.to_owned(),
        tenant_id: t.clone(),
        device_id: dev.as_ref().to_owned(),
        user_id: None,
        command_type: command_type.to_owned(),
        payload: "{}".to_owned(),
        created_at,
    }
}

fn apple_enrollment(
    t: &TenantId,
    id: &str,
    token_sha256: [u8; 32],
    expires_at: Timestamp,
    max_devices: Option<u32>,
    created_at: Timestamp,
) -> NewAppleEnrollment {
    NewAppleEnrollment {
        id: id.to_owned(),
        tenant_id: t.clone(),
        token_sha256,
        expires_at,
        max_devices,
        created_at,
    }
}

fn apple_scep(
    t: &TenantId,
    challenge: [u8; 32],
    enrollment_id: &str,
    expires_at: Timestamp,
    created_at: Timestamp,
) -> NewAppleScepChallenge {
    NewAppleScepChallenge {
        challenge_sha256: challenge,
        tenant_id: t.clone(),
        enrollment_id: enrollment_id.to_owned(),
        expires_at,
        created_at,
    }
}

fn apple_ca(
    t: &TenantId,
    issuer_id: &str,
    generation: u32,
    cert_pem: &str,
    key_storage_key: &str,
    created_at: Timestamp,
    not_after: Timestamp,
) -> NewAppleCa {
    NewAppleCa {
        tenant_id: t.clone(),
        issuer_id: issuer_id.to_owned(),
        generation,
        cert_pem: cert_pem.to_owned(),
        key_storage_key: key_storage_key.to_owned(),
        created_at,
        not_after,
    }
}

fn apple_apns(
    t: &TenantId,
    id: &str,
    apple_id: &str,
    encrypted_key: &str,
    created_by: &Actor,
    created_at: Timestamp,
) -> NewAppleApnsRequest {
    NewAppleApnsRequest {
        id: id.to_owned(),
        tenant_id: t.clone(),
        apple_id: apple_id.to_owned(),
        encrypted_key: encrypted_key.to_owned(),
        csr_der: None,
        link_id: None,
        poll_token: None,
        verification_url: None,
        created_by: created_by.clone(),
        created_at,
    }
}

fn apple_user_channel(
    t: &TenantId,
    did: &str,
    user_id: &str,
    now: Timestamp,
) -> NewAppleUserChannel {
    NewAppleUserChannel {
        tenant_id: t.clone(),
        device_id: did.to_owned(),
        user_id: user_id.to_owned(),
        enrollment_id: None,
        user_short_name: None,
        user_long_name: None,
        topic: None,
        push_token: None,
        push_magic: None,
        configured: false,
        now,
    }
}

fn enrollment_session(
    t: &TenantId,
    id: EnrollmentSessionId,
    mode: ManagementMode,
    csr: impl AsRef<str>,
    now: Timestamp,
) -> NewEnrollmentSession {
    NewEnrollmentSession {
        id,
        tenant_id: t.clone(),
        mode,
        csr_public_key_sha256: csr.as_ref().to_owned(),
        pkce_challenge: "challenge".to_owned(),
        state: "state".to_owned(),
        token_sha256: None,
        email: None,
        expires_at: now.add_minutes(10),
        created_at: now,
    }
}

fn enrollment_token(
    t: &TenantId,
    token_sha256: [u8; 32],
    mode: Option<ManagementMode>,
    expires_at: Timestamp,
    created_at: Timestamp,
) -> NewEnrollmentToken {
    NewEnrollmentToken {
        token_sha256,
        tenant_id: t.clone(),
        mode,
        expires_at,
        created_at,
    }
}

fn android_action(
    t: &TenantId,
    id: &str,
    did: &str,
    action_type: &str,
    at: Timestamp,
    a: &Actor,
) -> NewDeviceAction {
    action_request(t, id, did, DevicePlatform::Android, action_type, at, a)
}

fn action_request(
    t: &TenantId,
    id: &str,
    did: &str,
    platform: DevicePlatform,
    action_type: &str,
    requested_at: Timestamp,
    a: &Actor,
) -> NewDeviceAction {
    NewDeviceAction {
        id: id.to_owned(),
        tenant_id: t.clone(),
        device_id: did.to_owned(),
        platform,
        action_type: action_type.to_owned(),
        parameters: "{}".to_owned(),
        encrypted_secret: None,
        requested_at,
        requested_by: a.clone(),
    }
}

/// Run every backend-independent depot test against `depot`.
pub async fn run(d: &dyn Depot) {
    ok(d.health().await);
    assert!(!d.kind().is_empty());

    test_tenants(d).await;
    test_tenant_list_active(d).await;
    test_tenant_lifecycle(d).await;
    test_tenant_email_limit(d).await;
    test_login(d).await;
    test_sessions(d).await;
    test_deployments(d).await;
    test_android_policies_and_domains(d).await;
    test_android_enrollment(d).await;
    test_android_devices(d).await;
    test_device_actions(d).await;
    test_device_delete(d).await;
    test_android_certificates(d).await;
    test_android_pki_and_leases(d).await;
    test_android_wake_rows(d).await;
    test_android_cleanup(d).await;
    test_android_deployment_wakes(d).await;
    test_apple(d).await;
    concurrency::run(d).await;
}

fn timestamp(value: &str) -> Timestamp {
    Timestamp::parse(value).unwrap_or_else(|error| panic!("invalid test timestamp: {error}"))
}

fn oauth_session(address: &Email, session_id: SessionId, now: Timestamp) -> NewSession {
    NewSession {
        email: address.clone(),
        kind: SessionKind::OAuth,
        principal: SessionPrincipal::Account,
        client_id: "mttx-cli".to_owned(),
        scopes: String::new(),
        idp: None,
        session_id,
        refresh_id: None,
        refresh_secret_sha256: None,
        access_id: None,
        access_secret_sha256: None,
        created_at: now,
        session_expires_at: now.add_days(30),
        access_expires_at: Some(now.add_minutes(15)),
    }
}

async fn test_tenants(d: &dyn Depot) {
    let o = email("tenant-owner");
    let other = email("tenant-other");
    let id = TenantId::generate();
    let created_at = timestamp("2026-01-02T03:04:05Z");
    let t = match ok(d
        .tenant_create(tenant_new(id.clone(), "Acme", created_at), &o)
        .await)
    {
        TenantCreate::Created { tenant: t } => t,
        TenantCreate::EmailLimitReached { max } => panic!("unexpected limit: {max}"),
    };
    assert_eq!(
        (&t.id, t.name.as_str(), t.created_at),
        (&id, "Acme", created_at)
    );
    assert!(t.active_deployment.is_none() && t.deleted_at.is_none() && t.restore_by.is_none());
    assert_eq!(ok(d.tenant_get(&id).await), Some(t.clone()));
    assert_eq!(ok(d.tenant_get_for(&o, &id).await), Some(t));
    assert_eq!(ok(d.tenant_get_for(&other, &id).await), None);
    let listed = ok(d.tenant_list_for(&o, false).await);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, id);
    assert!(ok(d.tenant_list_for(&other, false).await).is_empty());
}

async fn test_tenant_list_active(d: &dyn Depot) {
    let o = email("active-list-owner");
    let id = TenantId::generate();
    ok(
        d.tenant_create(tenant_new(id.clone(), "Active List", Timestamp::now()), &o)
            .await,
    );
    assert!(ok(d.tenant_list_active().await).iter().any(|t| t.id == id));
    ok(d.tenant_delete(&id, &o).await);
    assert!(!ok(d.tenant_list_active().await).iter().any(|t| t.id == id));
}

async fn test_tenant_lifecycle(d: &dyn Depot) {
    let o = email("lifecycle-owner");
    let other = email("lifecycle-other");
    let id = TenantId::generate();
    let now = Timestamp::now();
    ok(
        d.tenant_create(tenant_new(id.clone(), "Lifecycle", now), &o)
            .await,
    );

    assert_eq!(
        ok(d.tenant_delete(&id, &other).await),
        TenantDelete::NotFound
    );
    let deleted = match ok(d.tenant_delete(&id, &o).await) {
        TenantDelete::Deleted(t) => t,
        TenantDelete::NotFound => panic!("tenant should have been deleted"),
    };
    let deleted_at = some(deleted.deleted_at, "deleted_at");
    assert_eq!(
        (deleted.restore_by, &deleted.id),
        (Some(deleted_at.add_days(30)), &id)
    );

    assert_eq!(ok(d.tenant_get(&id).await), None);
    assert_eq!(ok(d.tenant_get_for(&o, &id).await), None);
    assert!(ok(d.tenant_list_for(&o, false).await).is_empty());
    let with_deleted = ok(d.tenant_list_for(&o, true).await);
    assert_eq!(with_deleted.len(), 1);
    assert_eq!(
        (
            &with_deleted[0].id,
            with_deleted[0].deleted_at,
            with_deleted[0].restore_by
        ),
        (&id, Some(deleted_at), Some(deleted_at.add_days(30)))
    );

    assert_eq!(ok(d.tenant_delete(&id, &o).await), TenantDelete::NotFound);
    assert_eq!(
        ok(d.tenant_restore(&id, &other).await),
        TenantRestore::NotFound
    );
    let restored = match ok(d.tenant_restore(&id, &o).await) {
        TenantRestore::Restored(t) => t,
        other => panic!("unexpected restore outcome: {other:?}"),
    };
    assert!(restored.deleted_at.is_none() && restored.restore_by.is_none());
    assert_eq!(ok(d.tenant_get(&id).await), Some(restored.clone()));
    assert_eq!(ok(d.tenant_get_for(&o, &id).await), Some(restored));
    assert_eq!(
        ok(d.tenant_restore(&id, &o).await),
        TenantRestore::NotDeleted
    );

    // Purge: a claimed purge blocks restore, finishes once, and hides the tenant.
    let purged = match ok(d.tenant_delete(&id, &o).await) {
        TenantDelete::Deleted(t) => t,
        TenantDelete::NotFound => panic!("tenant should have been deleted again"),
    };
    assert!(purged.deleted_at.is_some());
    let future = Timestamp::now().add_days(31);
    assert!(ok(d.tenant_claim_purge(future, 10_000).await).contains(&id));
    assert_eq!(ok(d.tenant_restore(&id, &o).await), TenantRestore::Expired);
    assert!(!ok(d.tenant_claim_purge(future, 10_000).await).contains(&id));
    assert!(ok(d.tenant_purge_finish(&id).await));
    assert!(!ok(d.tenant_purge_finish(&id).await));
    assert_eq!(ok(d.tenant_get(&id).await), None);
    assert_eq!(ok(d.tenant_get_for(&o, &id).await), None);
    assert_eq!(ok(d.tenant_restore(&id, &o).await), TenantRestore::NotFound);
    assert!(
        ok(d.tenant_list_for(&o, true).await)
            .iter()
            .all(|t| t.id != id)
    );
}

async fn test_tenant_email_limit(d: &dyn Depot) {
    let o = email("limit-owner");
    let now = Timestamp::now();
    let mut created_ids = Vec::new();
    for index in 0..5 {
        let id = TenantId::generate();
        assert!(matches!(
            ok(
                d.tenant_create(tenant_new(id.clone(), format!("Limit {index}"), now), &o)
                    .await
            ),
            TenantCreate::Created { .. }
        ));
        created_ids.push(id);
    }
    assert_eq!(
        ok(
            d.tenant_create(tenant_new(TenantId::generate(), "Limit 5", now), &o)
                .await
        ),
        TenantCreate::EmailLimitReached { max: 5 }
    );

    // A deleted tenant does not count against the active tenant limit.
    assert!(matches!(
        ok(d.tenant_delete(&created_ids[0], &o).await),
        TenantDelete::Deleted(_)
    ));
    assert!(matches!(
        ok(
            d.tenant_create(tenant_new(TenantId::generate(), "Limit 6", now), &o)
                .await
        ),
        TenantCreate::Created { .. }
    ));
    assert_eq!(ok(d.tenant_list_for(&o, false).await).len(), 5);
    assert_eq!(ok(d.tenant_list_for(&o, true).await).len(), 6);
}

async fn test_login(d: &dyn Depot) {
    let now = Timestamp::now();
    let address = email("login");
    let id = LoginId::generate();
    ok(d.login_create(NewLogin {
        id: id.clone(),
        email: address.clone(),
        code_hmac: [1; 32],
        created_at: now,
        expires_at: now.add_minutes(10),
    })
    .await);
    assert_eq!(
        ok(d.login_verify(&id, &[2; 32]).await),
        LoginVerify::WrongCode { attempts_left: 4 }
    );
    assert_eq!(
        ok(d.login_verify(&id, &[1; 32]).await),
        LoginVerify::Verified { email: address }
    );
    assert_eq!(ok(d.login_verify(&id, &[1; 32]).await), LoginVerify::Gone);

    // Five wrong codes consume the login.
    let attempts_id = LoginId::generate();
    ok(d.login_create(NewLogin {
        id: attempts_id.clone(),
        email: email("login-attempts"),
        code_hmac: [3; 32],
        created_at: now,
        expires_at: now.add_minutes(10),
    })
    .await);
    for expected in [4u8, 3, 2, 1, 0] {
        assert_eq!(
            ok(d.login_verify(&attempts_id, &[4; 32]).await),
            LoginVerify::WrongCode {
                attempts_left: expected
            }
        );
    }
    assert_eq!(
        ok(d.login_verify(&attempts_id, &[3; 32]).await),
        LoginVerify::Gone
    );

    // Expired and unknown logins are both Gone.
    let expired_id = LoginId::generate();
    ok(d.login_create(NewLogin {
        id: expired_id.clone(),
        email: email("login-expired"),
        code_hmac: [5; 32],
        created_at: now.add_minutes(-11),
        expires_at: now.add_minutes(-1),
    })
    .await);
    assert_eq!(
        ok(d.login_verify(&expired_id, &[5; 32]).await),
        LoginVerify::Gone
    );
    assert_eq!(
        ok(d.login_verify(&LoginId::generate(), &[5; 32]).await),
        LoginVerify::Gone
    );
}

async fn test_sessions(d: &dyn Depot) {
    let now = Timestamp::now();
    let address = email("session");
    let session_id = SessionId::generate();
    let refresh_id = TokenId::generate();
    let access_id = TokenId::generate();
    let refresh_secret = [10u8; 32];
    let access_secret = [11u8; 32];
    let session_expires = now.add_days(30);
    ok(d.session_create(NewSession {
        refresh_id: Some(refresh_id.clone()),
        refresh_secret_sha256: Some(refresh_secret),
        access_id: Some(access_id.clone()),
        access_secret_sha256: Some(access_secret),
        ..oauth_session(&address, session_id.clone(), now)
    })
    .await);
    let access_info = some(ok(d.token_get(&access_id).await), "access token info");
    assert_eq!(access_info.id, access_id);
    let caller = Caller {
        email: address.clone(),
        session: session_id.clone(),
        scopes: Vec::new(),
    };
    assert_eq!(
        some(
            ok(d.token_authenticate(&access_id, &access_secret).await),
            "access token"
        ),
        caller
    );
    assert_eq!(ok(d.token_authenticate(&access_id, &[99; 32]).await), None);

    let refresh_time = now.add_seconds(1);
    let next_refresh_id = TokenId::generate();
    let next_refresh_secret = [12u8; 32];
    let next_access_id = TokenId::generate();
    let next_access_secret = [13u8; 32];
    let next = NextSessionTokens {
        next_refresh_id: next_refresh_id.clone(),
        next_refresh_secret_sha256: next_refresh_secret,
        next_refresh_expires_at: session_expires,
        next_access_id: next_access_id.clone(),
        next_access_secret_sha256: next_access_secret,
        next_access_expires_at: refresh_time.add_minutes(15),
        now: refresh_time,
    };
    let proof = RefreshProof {
        refresh_id: refresh_id.clone(),
        secret_sha256: refresh_secret,
        now: refresh_time,
    };
    assert_eq!(
        ok(d.session_refresh(proof.clone(), next).await),
        SessionRefresh::Rotated {
            email: address.clone(),
            session_id: session_id.clone()
        }
    );
    assert_eq!(
        some(
            ok(d.token_authenticate(&next_access_id, &next_access_secret)
                .await),
            "refreshed access token"
        ),
        caller
    );

    // Reusing the old refresh token revokes the whole session.
    let dummy_next = NextSessionTokens {
        next_refresh_id: TokenId::generate(),
        next_refresh_secret_sha256: [14; 32],
        next_refresh_expires_at: session_expires,
        next_access_id: TokenId::generate(),
        next_access_secret_sha256: [15; 32],
        next_access_expires_at: refresh_time.add_minutes(15),
        now: refresh_time,
    };
    assert_eq!(
        ok(d.session_refresh(proof, dummy_next.clone()).await),
        SessionRefresh::Reused
    );
    assert_eq!(
        ok(d.token_authenticate(&next_access_id, &next_access_secret)
            .await),
        None
    );
    assert_eq!(
        ok(d.token_authenticate(&access_id, &access_secret).await),
        None
    );
    assert_eq!(
        ok(d.session_refresh(
            RefreshProof {
                refresh_id: next_refresh_id,
                secret_sha256: next_refresh_secret,
                now: refresh_time
            },
            dummy_next.clone()
        )
        .await),
        SessionRefresh::Invalid
    );

    // Revocation matches only the correct secret and is idempotent.
    let revoke_session = SessionId::generate();
    let revoke_refresh = TokenId::generate();
    let revoke_access = TokenId::generate();
    ok(d.session_create(NewSession {
        refresh_id: Some(revoke_refresh.clone()),
        refresh_secret_sha256: Some([20; 32]),
        access_id: Some(revoke_access.clone()),
        access_secret_sha256: Some([21; 32]),
        ..oauth_session(&address, revoke_session, now)
    })
    .await);
    assert!(!ok(d
        .session_revoke(RefreshProof {
            refresh_id: revoke_refresh.clone(),
            secret_sha256: [22; 32],
            now
        })
        .await));
    assert!(ok(d.token_authenticate(&revoke_access, &[21; 32]).await).is_some());
    let valid_revoke = RefreshProof {
        refresh_id: revoke_refresh,
        secret_sha256: [20; 32],
        now,
    };
    assert!(ok(d.session_revoke(valid_revoke.clone()).await));
    assert!(ok(d.session_revoke(valid_revoke).await));
    assert_eq!(
        ok(d.token_authenticate(&revoke_access, &[21; 32]).await),
        None
    );

    // Bad secret and expired refresh tokens are Invalid.
    let bad_secret_id = TokenId::generate();
    ok(d.session_create(NewSession {
        refresh_id: Some(bad_secret_id.clone()),
        refresh_secret_sha256: Some([30; 32]),
        access_id: Some(TokenId::generate()),
        access_secret_sha256: Some([31; 32]),
        ..oauth_session(&address, SessionId::generate(), now)
    })
    .await);
    assert_eq!(
        ok(d.session_refresh(
            RefreshProof {
                refresh_id: bad_secret_id,
                secret_sha256: [32; 32],
                now
            },
            dummy_next.clone()
        )
        .await),
        SessionRefresh::Invalid
    );
    let expired_id = TokenId::generate();
    ok(d.session_create(NewSession {
        refresh_id: Some(expired_id.clone()),
        refresh_secret_sha256: Some([33; 32]),
        access_id: Some(TokenId::generate()),
        access_secret_sha256: Some([34; 32]),
        created_at: now.add_days(-31),
        session_expires_at: now.add_days(-1),
        access_expires_at: Some(now.add_days(-31)),
        ..oauth_session(&address, SessionId::generate(), now)
    })
    .await);
    assert_eq!(
        ok(d.session_refresh(
            RefreshProof {
                refresh_id: expired_id,
                secret_sha256: [33; 32],
                now
            },
            dummy_next
        )
        .await),
        SessionRefresh::Invalid
    );
}

async fn create_deployment_ok(
    d: &dyn Depot,
    t: &TenantId,
    input: NewDeployment,
    actor: &Actor,
) -> Deployment {
    match ok(d.deployment_create(t, input, actor).await) {
        DeploymentCreate::Created(deployment) => deployment,
        other => panic!("unexpected deployment create outcome: {other:?}"),
    }
}

fn secret_ref(name: &SecretName, version: u32) -> SecretRef {
    SecretRef {
        name: name.clone(),
        version,
    }
}

async fn test_deployments(d: &dyn Depot) {
    let o = email("deploy-owner");
    let other = email("deploy-other");
    let t = TenantId::generate();
    let now = Timestamp::now();
    ok(
        d.tenant_create(tenant_new(t.clone(), "Deployments", now), &o)
            .await,
    );

    let file1 = sha("file-1");
    let file2 = sha("file-2");
    for (file, size) in [(&file1, 10), (&file2, 20)] {
        ok(d.file_record(
            &t,
            &FileInfo {
                sha256: file.clone(),
                size,
            },
        )
        .await);
    }
    let missing_file = sha("missing-file");
    assert_eq!(
        ok(d.missing_files(&t, &[file1.clone(), missing_file.clone()])
            .await),
        vec![missing_file]
    );
    assert!(ok(d.missing_files(&t, &[]).await).is_empty());

    let secret1 = secret("secret-one");
    let secret2 = secret("secret-two");
    let envelope1 = envelope("cipher-1");
    let envelope2 = envelope("cipher-2");
    let envelope3 = envelope("cipher-3");
    let ref1 = secret_ref(&secret1, 1);
    let ref2 = secret_ref(&secret2, 1);
    let info1 = ok(d.secret_create(&t, &secret1, &envelope1).await);
    assert_eq!((&info1.name, info1.version), (&secret1, 1));
    let info2 = ok(d.secret_create(&t, &secret2, &envelope2).await);
    assert_eq!((&info2.name, info2.version), (&secret2, 1));
    let listed = ok(d.secret_list(&t, false).await);
    assert_eq!(listed.len(), 2);
    assert!(
        listed
            .iter()
            .all(|item| item.latest_version == 1 && item.deleted_at.is_none())
    );

    let actor_owner = account(&o);
    let actor_other = account(&other);

    // Missing secrets roll back without allocating a version.
    let missing_ref = secret_ref(&secret("missing-secret"), 1);
    assert_eq!(
        ok(d.deployment_create(
            &t,
            deployment_new("config-bad-secret", &[o.clone()])
                .message("bad")
                .secrets(vec![ref1.clone(), missing_ref.clone()])
                .files(vec![file1.clone()]),
            &actor_owner,
        )
        .await),
        DeploymentCreate::MissingSecrets(vec![missing_ref])
    );

    // Missing files roll back and are returned sorted.
    let missing_a = sha("missing-a");
    let missing_b = sha("missing-b");
    assert_eq!(
        ok(d.deployment_create(
            &t,
            deployment_new("config-bad-file", &[o.clone()])
                .secrets(vec![ref1.clone()])
                .files(vec![missing_b.clone(), file1.clone(), missing_a.clone()]),
            &actor_owner,
        )
        .await),
        DeploymentCreate::MissingFiles(vec![missing_a, missing_b])
    );

    // First valid deployment is version 1: no gaps from the failed creates.
    let dep1 = create_deployment_ok(
        d,
        &t,
        deployment_new("config-1", &[o.clone(), other.clone()])
            .message("one")
            .secrets(vec![ref1.clone()])
            .files(vec![file1.clone()]),
        &actor_owner,
    )
    .await;
    assert_eq!(
        dep1,
        Deployment {
            version: version(1),
            status: DeploymentStatus::Pending,
            active: false,
            base: None,
            message: Some("one".to_owned()),
            created_at: dep1.created_at,
            created_by: actor_owner.clone(),
            approved_at: None,
            approved_by: None,
            warnings: Vec::new(),
        }
    );

    let detail = some(ok(d.deployment_get(&t, version(1)).await), "deployment 1");
    assert_eq!(
        (&detail.deployment, &detail.secrets, &detail.files),
        (
            &dep1,
            &vec![ref1.clone()],
            &vec![FileInfo {
                sha256: file1.clone(),
                size: 10
            }]
        )
    );
    assert_eq!(
        ok(d.deployment_secrets(&t, version(1)).await),
        vec![(ref1.clone(), envelope1.clone())]
    );
    assert_eq!(
        ok(d.deployment_config(&t, version(1)).await),
        Some(sha("config-1"))
    );
    assert_eq!(ok(d.deployment_config(&t, version(99)).await), None);
    assert_eq!(ok(d.deployment_get(&t, version(99)).await), None);
    assert!(ok(d.deployment_secrets(&t, version(99)).await).is_empty());

    // Creating a new version leaves the deployment snapshot on version 1.
    let info3 = ok(d.secret_create(&t, &secret1, &envelope3).await);
    assert_eq!((&info3.name, info3.version), (&secret1, 2));
    assert_eq!(
        ok(d.secret_version_get(&t, &secret1, 1).await),
        Some(envelope1.clone())
    );
    assert_eq!(
        ok(d.secret_version_get(&t, &secret1, 2).await),
        Some(envelope3.clone())
    );
    assert_eq!(ok(d.secret_version_get(&t, &secret1, 99).await), None);
    assert_eq!(
        ok(d.deployment_secrets(&t, version(1)).await),
        vec![(ref1.clone(), envelope1)]
    );
    let ref1_v2 = secret_ref(&secret1, 2);
    // A new deployment cannot reference a superseded version.
    assert_eq!(
        ok(d.deployment_create(
            &t,
            deployment_new("config-stale", &[o.clone()]).secrets(vec![ref1.clone()]),
            &actor_owner,
        )
        .await),
        DeploymentCreate::StaleSecrets(vec![ref1.clone()])
    );
    assert_eq!(
        ok(d.secret_list(&t, false).await)
            .into_iter()
            .find(|i| i.name == secret1)
            .map(|i| i.latest_version),
        Some(2)
    );

    let stored_warning = Issue {
        code: "apns-topic-change".to_owned(),
        pointer: "/tenant/apple/apns/certificate".to_owned(),
        message: "the APNs topic changed".to_owned(),
    };
    let dep2 = create_deployment_ok(
        d,
        &t,
        deployment_new("config-2", &[o.clone()])
            .message("two")
            .secrets(vec![ref1_v2.clone(), ref2.clone()])
            .files(vec![file1.clone(), file2.clone()])
            .warnings(vec![stored_warning.clone()]),
        &actor_owner,
    )
    .await;
    assert_eq!(
        (dep2.version, dep2.warnings.clone()),
        (version(2), vec![stored_warning.clone()])
    );
    let dep3 = create_deployment_ok(
        d,
        &t,
        deployment_new("config-3", &[other.clone()]),
        &actor_owner,
    )
    .await;
    assert_eq!(dep3.version, version(3));

    // Listing is newest first and cursor pagination works.
    let page1 = ok(d
        .deployment_list(
            &t,
            Page {
                limit: 2,
                cursor: None,
            },
        )
        .await);
    assert_eq!(
        (
            page1.items.iter().map(|d| d.version).collect::<Vec<_>>(),
            page1.next_cursor.clone(),
            page1.active
        ),
        (vec![version(3), version(2)], Some(version(2)), None)
    );
    let page2 = ok(d
        .deployment_list(
            &t,
            Page {
                limit: 2,
                cursor: Some(version(2)),
            },
        )
        .await);
    assert_eq!(
        (
            page2.items.iter().map(|d| d.version).collect::<Vec<_>>(),
            page2.next_cursor,
            page2.active
        ),
        (vec![version(1)], None, None)
    );

    // Approving version 1 makes it active and switches accounts.
    let approved1 = match ok(d
        .deployment_approve(&t, version(1), false, &actor_owner)
        .await)
    {
        DeploymentApprove::Approved(d) => d,
        other => panic!("unexpected approve outcome: {other:?}"),
    };
    assert_eq!(
        (
            approved1.version,
            approved1.status,
            approved1.active,
            approved1.approved_by.clone()
        ),
        (
            version(1),
            DeploymentStatus::Approved,
            true,
            Some(actor_owner.clone())
        )
    );
    assert!(approved1.approved_at.is_some());
    assert_eq!(
        some(ok(d.tenant_get_for(&o, &t).await), "owner tenant").active_deployment,
        Some(version(1))
    );
    assert!(ok(d.tenant_get_for(&other, &t).await).is_some());

    // Version 2 has a stored warning and base=None; approving without force
    // reports both warnings and changes nothing.
    match ok(d
        .deployment_approve(&t, version(2), false, &actor_owner)
        .await)
    {
        DeploymentApprove::Warnings(warnings) => {
            assert_eq!(warnings.len(), 2);
            assert_eq!(warnings[0], stored_warning);
            assert_eq!(warnings[1].code, "stale-base");
        }
        other => panic!("unexpected approve outcome: {other:?}"),
    }
    let still_pending = some(ok(d.deployment_get(&t, version(2)).await), "deployment 2");
    assert_eq!(
        (
            still_pending.deployment.status,
            still_pending.deployment.active
        ),
        (DeploymentStatus::Pending, false)
    );
    assert_eq!(
        some(
            ok(d.tenant_get_for(&other, &t).await),
            "other still has access"
        )
        .active_deployment,
        Some(version(1))
    );

    // Force approves despite the stale base, switching accounts to owner only.
    let approved2 = match ok(d
        .deployment_approve(&t, version(2), true, &actor_owner)
        .await)
    {
        DeploymentApprove::Approved(d) => d,
        other => panic!("unexpected force approve outcome: {other:?}"),
    };
    assert_eq!(
        (
            approved2.version,
            approved2.active,
            approved2.base.clone(),
            approved2.warnings.len()
        ),
        (version(2), true, None, 2)
    );
    assert_eq!(
        (
            approved2.warnings[0].clone(),
            approved2.warnings[1].code.as_str()
        ),
        (stored_warning.clone(), "stale-base")
    );
    assert_eq!(ok(d.tenant_get_for(&other, &t).await), None);
    assert_eq!(
        some(ok(d.tenant_get_for(&o, &t).await), "owner tenant").active_deployment,
        Some(version(2))
    );

    assert_eq!(
        ok(d.deployment_approve(&t, version(2), false, &actor_owner)
            .await),
        DeploymentApprove::NotPending
    );
    assert_eq!(
        ok(d.deployment_approve(&t, version(99), false, &actor_owner)
            .await),
        DeploymentApprove::NotFound
    );

    // Promoting a pending deployment is refused; promoting an approved one
    // rolls back active_version and tenant_accounts.
    assert_eq!(
        ok(d.deployment_promote(&t, version(3)).await),
        DeploymentPromote::NotApproved
    );
    let promoted1 = match ok(d.deployment_promote(&t, version(1)).await) {
        DeploymentPromote::Promoted(d) => d,
        other => panic!("unexpected promote outcome: {other:?}"),
    };
    assert_eq!(
        (promoted1.version, promoted1.active, promoted1.status),
        (version(1), true, DeploymentStatus::Approved)
    );
    assert!(ok(d.tenant_get_for(&other, &t).await).is_some());
    let dep2_after = some(ok(d.deployment_get(&t, version(2)).await), "deployment 2");
    assert_eq!(
        (
            dep2_after.deployment.active,
            dep2_after.deployment.warnings.len(),
            dep2_after.deployment.warnings[1].code.as_str()
        ),
        (false, 2, "stale-base")
    );
    assert_eq!(
        ok(d.deployment_promote(&t, version(99)).await),
        DeploymentPromote::NotFound
    );

    let page = ok(d
        .deployment_list(
            &t,
            Page {
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert_eq!((page.active, page.items.len()), (Some(version(1)), 3));
    assert_eq!(
        page.items
            .iter()
            .map(|d| (d.version, d.active))
            .collect::<Vec<_>>(),
        vec![(version(3), false), (version(2), false), (version(1), true)]
    );

    // Deleting a secret soft-deletes it and rejects new deployments while
    // versions referenced by deployments stay.
    let info2_v2 = ok(d.secret_create(&t, &secret2, &envelope3).await);
    assert_eq!(info2_v2.version, 2);
    assert!(ok(d.secret_delete(&t, &secret2).await));
    assert!(!ok(d.secret_delete(&t, &secret2).await));
    assert_eq!(
        ok(d.secret_version_get(&t, &secret2, 1).await),
        Some(envelope2.clone())
    );
    assert!(
        ok(d.secret_list(&t, false).await)
            .iter()
            .all(|i| i.name != secret2)
    );
    let deleted = ok(d.secret_list(&t, true).await)
        .into_iter()
        .find(|i| i.name == secret2)
        .expect("deleted secret listed");
    assert!(deleted.deleted_at.is_some());
    assert_eq!(
        ok(d.deployment_secrets(&t, version(2)).await),
        vec![(ref1_v2.clone(), envelope3), (ref2.clone(), envelope2)]
    );
    assert_eq!(
        ok(d.deployment_create(
            &t,
            deployment_new("config-4", &[o.clone()]).secrets(vec![ref2.clone()]),
            &actor_owner
        )
        .await),
        DeploymentCreate::MissingSecrets(vec![ref2])
    );

    // A warning on an otherwise current deployment still requires force.
    let dep4 = create_deployment_ok(
        d,
        &t,
        deployment_new("config-warning", &[o.clone()])
            .message("warning only")
            .warnings(vec![stored_warning.clone()]),
        &actor_owner,
    )
    .await;
    assert_eq!(
        (dep4.version, dep4.base.clone()),
        (version(4), Some(version(1)))
    );
    assert_eq!(
        ok(d.deployment_approve(&t, version(4), false, &actor_owner)
            .await),
        DeploymentApprove::Warnings(vec![stored_warning.clone()])
    );
    match ok(d
        .deployment_approve(&t, version(4), true, &actor_owner)
        .await)
    {
        DeploymentApprove::Approved(deployment) => {
            assert_eq!(deployment.warnings, vec![stored_warning])
        }
        other => panic!("unexpected force approve outcome: {other:?}"),
    }

    // A missing tenant returns TenantNotFound.
    assert_eq!(
        ok(d.deployment_create(
            &TenantId::generate(),
            deployment_new("config-missing-tenant", &[o.clone()]),
            &actor_other
        )
        .await),
        DeploymentCreate::TenantNotFound
    );
}

fn unique_bytes() -> [u8; 32] {
    let digest = Sha256::from_bytes(TenantId::generate().as_str().as_bytes());
    let mut out = [0u8; 32];
    for (index, byte) in out.iter_mut().enumerate() {
        let pair = &digest.as_hex()[index * 2..index * 2 + 2];
        match u8::from_str_radix(pair, 16) {
            Ok(value) => *byte = value,
            Err(error) => panic!("invalid hex digest byte: {error}"),
        }
    }
    out
}

fn declaration_id(tag: &str) -> DeclarationId {
    match DeclarationId::new(format!("{tag}-{}", TenantId::generate())) {
        Ok(id) => id,
        Err(error) => panic!("invalid test declaration id: {error}"),
    }
}

async fn create_test_tenant(d: &dyn Depot, name: &str) -> TenantId {
    let o = email("android-owner");
    let id = TenantId::generate();
    ok(d.tenant_create(
        tenant_new(id.clone(), name.to_owned(), Timestamp::now()),
        &o,
    )
    .await);
    id
}

fn new_device_certificate(
    t: &TenantId,
    dev: &DeviceId,
    csr: &str,
    now: Timestamp,
) -> NewIssuedCertificate {
    NewIssuedCertificate {
        id: CertificateId::generate(),
        tenant_id: t.clone(),
        device_id: Some(dev.clone()),
        serial: format!("serial-{}", CertificateId::generate()),
        issuer_id: format!("issuer-{}", TenantId::generate()),
        kind: CertificateKind::Device,
        certificate_chain_pem: "-----BEGIN CERTIFICATE-----\ntest\n-----END CERTIFICATE-----"
            .to_owned(),
        csr_public_key_sha256: Some(csr.to_owned()),
        issued_at: now,
        expires_at: now.add_days(90),
        activated_at: Some(now),
    }
}

async fn create_enrolled_device_with_token(
    d: &dyn Depot,
    t: &TenantId,
    mode: ManagementMode,
    token_sha256: Option<[u8; 32]>,
) -> (DeviceRecord, IssuedCertificateRecord) {
    let now = Timestamp::now();
    let session_id = EnrollmentSessionId::generate();
    let csr = format!("csr-{}", EnrollmentSessionId::generate());
    ok(d.enrollment_session_create(NewEnrollmentSession {
        token_sha256: token_sha256,
        ..enrollment_session(&t, session_id.clone(), mode, csr.clone(), now)
    })
    .await);
    let did = DeviceId::generate();
    let certificate = new_device_certificate(t, &did, &csr, now);
    let completion = EnrollmentCompletion {
        session_id,
        device_id: did,
        mode,
        csr_public_key_sha256: csr,
        certificate,
        approved_by: None,
        token_sha256,
        now,
    };
    match ok(d.enrollment_complete(completion).await) {
        EnrollmentCompleteOutcome::Enrolled {
            device: dev,
            certificate,
        } => (dev, certificate),
        other => panic!("unexpected enrollment outcome: {other:?}"),
    }
}

async fn create_enrolled_device(
    d: &dyn Depot,
    t: &TenantId,
    mode: ManagementMode,
) -> (DeviceRecord, IssuedCertificateRecord) {
    create_enrolled_device_with_token(d, t, mode, None).await
}

async fn test_android_policies_and_domains(d: &dyn Depot) {
    let t = create_test_tenant(d, "Android Policies").await;
    let source_key = format!("mdm/policies/{}.yaml", TenantId::generate());
    assert_eq!(ok(d.policy_mapping_get(&t, &source_key).await), None);

    let policy_id = PolicyId::generate();
    ok(
        d.policy_mapping_put(&t, &source_key, &policy_id, "revision-1")
            .await,
    );
    assert_eq!(
        ok(d.policy_mapping_get(&t, &source_key).await),
        Some((policy_id.clone(), "revision-1".to_owned()))
    );
    ok(
        d.policy_mapping_put(&t, &source_key, &policy_id, "revision-2")
            .await,
    );
    assert_eq!(
        ok(d.policy_mapping_get(&t, &source_key).await),
        Some((policy_id.clone(), "revision-2".to_owned()))
    );

    let config_id = DeclarationId::new(format!("{policy_id}:configuration"))
        .unwrap_or_else(|e| panic!("invalid declaration id: {e}"));
    let activation_id = DeclarationId::new(format!("{policy_id}:activation"))
        .unwrap_or_else(|e| panic!("invalid declaration id: {e}"));
    let config = Declaration::configuration(config_id, BTreeMap::new());
    let activation = Declaration::activation(activation_id, None, vec![config.id().clone()]);
    ok(d.declaration_put(&t, &config).await);
    ok(d.declaration_put(&t, &config).await);
    ok(d.declaration_put(&t, &activation).await);
    let missing_ref = DeclarationRef {
        id: declaration_id("missing"),
        token: sha("missing-declaration-token"),
    };
    let loaded = ok(d
        .declarations_get(
            &t,
            &[config.reference(), activation.reference(), missing_ref],
        )
        .await);
    assert_eq!(loaded.len(), 2);
    assert!(loaded.contains(&config) && loaded.contains(&activation));

    let manifest = Manifest::from_declarations(&[config.clone(), activation.clone()]);
    ok(d.manifest_put(&t, &manifest).await);
    ok(d.manifest_put(&t, &manifest).await);
    assert_eq!(
        ok(d.manifest_get(&t, &manifest.token).await),
        Some(manifest.clone())
    );
    assert_eq!(ok(d.manifest_get(&t, &sha("missing-manifest")).await), None);

    let o = email("android-policy-actor");
    let deployment = create_deployment_ok(
        d,
        &t,
        deployment_new("android-policy-config", &[o.clone()]).message("android"),
        &account(&o),
    )
    .await;
    assert_eq!(
        ok(d.deployment_manifest_get(&t, deployment.version).await),
        None
    );
    ok(
        d.deployment_manifest_set(&t, deployment.version, &manifest.token)
            .await,
    );
    assert_eq!(
        ok(d.deployment_manifest_get(&t, deployment.version).await),
        Some(manifest.token.clone())
    );

    let domain = format!(
        "{}.android.example.test",
        TenantId::generate().as_str().to_lowercase()
    );
    assert_eq!(ok(d.tenant_find_by_domain(&domain).await), None);
    ok(d.tenant_domain_set(&t, Some(&domain)).await);
    let found = some(
        ok(d.tenant_find_by_domain(&domain).await),
        "tenant by domain",
    );
    assert_eq!(found.id, t);
    let domain2 = format!(
        "{}.android.example.test",
        TenantId::generate().as_str().to_lowercase()
    );
    ok(d.tenant_domain_set(&t, Some(&domain2)).await);
    assert_eq!(ok(d.tenant_find_by_domain(&domain).await), None);
    assert!(ok(d.tenant_find_by_domain(&domain2).await).is_some());
    ok(d.tenant_domain_set(&t, None).await);
    assert_eq!(ok(d.tenant_find_by_domain(&domain2).await), None);
}

async fn test_android_enrollment(d: &dyn Depot) {
    use crate::android::{EnrollmentSessionRecord, EnrollmentTokenRecord, NewEnrollmentSession};

    let t = create_test_tenant(d, "Android Enrollment").await;
    let now = Timestamp::now();
    let token_bytes = unique_bytes();
    let token_expires = now.add_minutes(10);
    ok(d.enrollment_token_create(enrollment_token(
        &t,
        token_bytes,
        Some(ManagementMode::WorkProfile),
        token_expires,
        now,
    ))
    .await);
    assert_eq!(
        ok(d.enrollment_token_get(&token_bytes).await),
        Some(EnrollmentTokenRecord {
            token_sha256: token_bytes.to_vec(),
            tenant_id: t.clone(),
            mode: Some(ManagementMode::WorkProfile),
            expires_at: token_expires,
            consumed_at: None,
            created_at: now,
        })
    );
    assert_eq!(ok(d.enrollment_token_get(&unique_bytes()).await), None);

    let session_id = EnrollmentSessionId::generate();
    let csr = format!("csr-{}", EnrollmentSessionId::generate());
    let expires_at = now.add_minutes(10);
    let session_input = |id: EnrollmentSessionId| NewEnrollmentSession {
        pkce_challenge: "pkce-challenge".to_owned(),
        state: "state-value".to_owned(),
        token_sha256: Some(token_bytes),
        expires_at,
        ..enrollment_session(&t, id, ManagementMode::DeviceOwner, csr.clone(), now)
    };
    ok(
        d.enrollment_session_create(session_input(session_id.clone()))
            .await,
    );
    let session = some(
        ok(d.enrollment_session_get(&session_id).await),
        "enrollment session",
    );
    assert_eq!(
        session,
        EnrollmentSessionRecord {
            id: session_id.clone(),
            tenant_id: t.clone(),
            mode: ManagementMode::DeviceOwner,
            csr_public_key_sha256: csr.clone(),
            pkce_challenge: "pkce-challenge".to_owned(),
            state: "state-value".to_owned(),
            token_sha256: Some(token_bytes.to_vec()),
            email: None,
            code_sha256: None,
            approver: None,
            expires_at,
            approved_at: None,
            consumed_at: None,
            device_id: None,
            certificate_id: None,
            created_at: now,
        }
    );
    assert_eq!(
        some(
            ok(d.enrollment_session_find_by_token_key(&token_bytes, &csr)
                .await),
            "session by token key"
        ),
        session
    );

    let approver = email("android-approver");
    let authorized = some(
        ok(
            d.enrollment_session_authorize(&session_id, [9; 32], &approver, now)
                .await,
        ),
        "authorized session",
    );
    assert_eq!(authorized.code_sha256, Some(vec![9; 32]));
    assert_eq!(authorized.approver, Some(approver.clone()));
    assert_eq!(authorized.approved_at, Some(now));
    assert_eq!(
        ok(
            d.enrollment_session_authorize(&session_id, [8; 32], &approver, now.add_seconds(1))
                .await
        ),
        None
    );

    let did = DeviceId::generate();
    let certificate = new_device_certificate(&t, &did, &csr, now);
    let completion = EnrollmentCompletion {
        session_id: session_id.clone(),
        device_id: did.clone(),
        mode: ManagementMode::DeviceOwner,
        csr_public_key_sha256: csr.clone(),
        certificate: certificate.clone(),
        approved_by: Some(approver.clone()),
        token_sha256: Some(token_bytes),
        now,
    };
    let (dev, issued) = match ok(d.enrollment_complete(completion.clone()).await) {
        EnrollmentCompleteOutcome::Enrolled {
            device,
            certificate,
        } => (device, certificate),
        other => panic!("unexpected completion outcome: {other:?}"),
    };
    assert_eq!(
        dev,
        DeviceRecord {
            id: did.clone(),
            tenant_id: t.clone(),
            mode: ManagementMode::DeviceOwner,
            state: DeviceState::Enrolled,
            facts: DeviceFacts::default(),
            manifest_token: None,
            last_status_token: None,
            statuses: Vec::new(),
            last_error: None,
            current_certificate_id: Some(certificate.id.clone()),
            pending_certificate_id: None,
            csr_public_key_sha256: Some(csr.clone()),
            approved_by: Some(approver.clone()),
            enrolled_at: now,
            last_check_in_at: None,
            created_at: now,
        }
    );
    assert_eq!(
        issued,
        IssuedCertificateRecord {
            id: certificate.id.clone(),
            tenant_id: t.clone(),
            device_id: Some(did.clone()),
            serial: certificate.serial.clone(),
            issuer_id: certificate.issuer_id.clone(),
            kind: CertificateKind::Device,
            certificate_chain_pem: certificate.certificate_chain_pem.clone(),
            csr_public_key_sha256: Some(csr.clone()),
            issued_at: now,
            expires_at: certificate.expires_at,
            activated_at: Some(now),
            retired_at: None,
            revoked_at: None,
        }
    );
    assert_eq!(
        ok(d.certificate_get(&t, &issued.id).await),
        Some(issued.clone())
    );

    let token = some(
        ok(d.enrollment_token_get(&token_bytes).await),
        "consumed token",
    );
    assert_eq!(token.consumed_at, Some(now));
    let consumed_session = some(
        ok(d.enrollment_session_get(&session_id).await),
        "consumed session",
    );
    assert_eq!(
        (
            consumed_session.consumed_at,
            consumed_session.device_id.clone(),
            consumed_session.certificate_id.clone()
        ),
        (Some(now), Some(did.clone()), Some(certificate.id.clone()))
    );

    match ok(d.enrollment_complete(completion.clone()).await) {
        EnrollmentCompleteOutcome::AlreadyEnrolled {
            device,
            certificate,
        } => {
            assert_eq!((device, certificate), (dev, issued));
        }
        other => panic!("expected idempotent completion, got {other:?}"),
    }
    let mut different_device = completion.clone();
    different_device.device_id = DeviceId::generate();
    assert_eq!(
        ok(d.enrollment_complete(different_device).await),
        EnrollmentCompleteOutcome::SessionConsumed
    );

    let expired_id = EnrollmentSessionId::generate();
    let expired_csr = format!("csr-{}", EnrollmentSessionId::generate());
    ok(d.enrollment_session_create(NewEnrollmentSession {
        expires_at: now.add_seconds(-1),
        ..enrollment_session(
            &t,
            expired_id.clone(),
            ManagementMode::WorkProfile,
            expired_csr.clone(),
            now.add_minutes(-10),
        )
    })
    .await);
    let expired_device = DeviceId::generate();
    assert_eq!(
        ok(d.enrollment_complete(EnrollmentCompletion {
            session_id: expired_id,
            device_id: expired_device.clone(),
            mode: ManagementMode::WorkProfile,
            csr_public_key_sha256: expired_csr.clone(),
            certificate: new_device_certificate(&t, &expired_device, &expired_csr, now),
            approved_by: None,
            token_sha256: None,
            now,
        })
        .await),
        EnrollmentCompleteOutcome::SessionExpired
    );

    let mismatch_id = EnrollmentSessionId::generate();
    let mismatch_csr = format!("csr-{}", EnrollmentSessionId::generate());
    ok(d.enrollment_session_create(enrollment_session(
        &t,
        mismatch_id.clone(),
        ManagementMode::DeviceOwner,
        mismatch_csr.clone(),
        now,
    ))
    .await);
    let mismatch_device = DeviceId::generate();
    let mismatch_completion = EnrollmentCompletion {
        session_id: mismatch_id,
        device_id: mismatch_device.clone(),
        mode: ManagementMode::DeviceOwner,
        csr_public_key_sha256: mismatch_csr.clone(),
        certificate: new_device_certificate(&t, &mismatch_device, &mismatch_csr, now),
        approved_by: None,
        token_sha256: None,
        now,
    };
    let mut wrong_csr = mismatch_completion.clone();
    wrong_csr.csr_public_key_sha256 = "wrong-csr".to_owned();
    assert_eq!(
        ok(d.enrollment_complete(wrong_csr).await),
        EnrollmentCompleteOutcome::CsrMismatch
    );
    let mut wrong_mode = mismatch_completion.clone();
    wrong_mode.mode = ManagementMode::WorkProfile;
    assert_eq!(
        ok(d.enrollment_complete(wrong_mode).await),
        EnrollmentCompleteOutcome::ModeMismatch
    );
    let mut unknown_session = mismatch_completion;
    unknown_session.session_id = EnrollmentSessionId::generate();
    assert_eq!(
        ok(d.enrollment_complete(unknown_session).await),
        EnrollmentCompleteOutcome::SessionNotFound
    );
}

fn ack(id: &str, outcome: CommandOutcome, detail: Option<&str>) -> CommandAck {
    CommandAck {
        id: CommandId::new(id),
        outcome,
        detail: detail.map(str::to_owned),
    }
}

async fn test_android_devices(d: &dyn Depot) {
    let t = create_test_tenant(d, "Android Devices").await;
    let (dev, _) = create_enrolled_device(d, &t, ManagementMode::WorkProfile).await;
    let (device2, _) = create_enrolled_device(d, &t, ManagementMode::WorkProfile).await;
    let (device3, _) = create_enrolled_device(d, &t, ManagementMode::WorkProfile).await;

    assert_eq!(ok(d.device_get(&t, &dev.id).await), Some(dev.clone()));
    assert_eq!(ok(d.device_get(&TenantId::generate(), &dev.id).await), None);

    let mut expected_ids = [dev.id.clone(), device2.id.clone(), device3.id.clone()];
    expected_ids.sort();
    let page1 = ok(d
        .device_list(
            &t,
            DeviceFilter {
                mode: Some(ManagementMode::WorkProfile),
                state: Some(DeviceState::Enrolled),
                search: None,
                limit: 2,
                cursor: None,
            },
        )
        .await);
    assert_eq!(
        (
            page1.items.iter().map(|d| d.id.clone()).collect::<Vec<_>>(),
            page1.next_cursor.clone()
        ),
        (expected_ids[..2].to_vec(), Some(expected_ids[1].clone()))
    );
    let page2 = ok(d
        .device_list(
            &t,
            DeviceFilter {
                mode: None,
                state: None,
                search: None,
                limit: 2,
                cursor: Some(expected_ids[1].clone()),
            },
        )
        .await);
    assert_eq!(
        (
            page2.items.iter().map(|d| d.id.clone()).collect::<Vec<_>>(),
            page2.next_cursor
        ),
        (expected_ids[2..].to_vec(), None)
    );
    let searched = ok(d
        .device_list(
            &t,
            DeviceFilter {
                mode: None,
                state: None,
                search: Some(device2.id.as_str().to_uppercase()),
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert_eq!(searched.items.len(), 1);
    assert_eq!(searched.items[0].id, device2.id);
    assert!(
        ok(d.device_list(
            &t,
            DeviceFilter {
                mode: None,
                state: Some(DeviceState::Unenrolled),
                search: None,
                limit: 10,
                cursor: None
            }
        )
        .await)
        .items
        .is_empty()
    );

    let manifest_token = sha("android-device-manifest");
    let status_token = sha("android-device-status");
    let statuses = vec![DeclarationStatus {
        id: declaration_id("status"),
        token: sha("status-declaration-token"),
        state: DeclarationState::Active,
    }];
    let facts = DeviceFacts {
        os_version: Some("14".to_owned()),
        sdk_int: Some(34),
        management_mode: Some(ManagementMode::WorkProfile),
        capabilities: BTreeSet::from(["play_services".to_owned()]),
    };
    let now = Timestamp::now();
    let outcome = some(
        ok(d.device_sync(DeviceSyncUpdate {
            tenant_id: t.clone(),
            device_id: dev.id.clone(),
            manifest_token: Some(manifest_token.clone()),
            status_token: Some(status_token.clone()),
            statuses: Some(statuses.clone()),
            facts: facts.clone(),
            command_acks: Vec::new(),
            last_error: Some("first-error".to_owned()),
            now,
        })
        .await),
        "sync outcome",
    );
    assert_eq!(
        (
            outcome.device.manifest_token.clone(),
            outcome.device.last_status_token.clone(),
            outcome.device.statuses.clone(),
            outcome.device.facts.clone()
        ),
        (
            Some(manifest_token.clone()),
            Some(status_token.clone()),
            statuses.clone(),
            facts.clone()
        )
    );
    assert_eq!(
        (
            outcome.device.last_error.as_deref(),
            outcome.device.last_check_in_at,
            outcome.stored_status_token.clone()
        ),
        (Some("first-error"), Some(now), Some(status_token.clone()))
    );
    assert!(outcome.commands.is_empty());

    let now2 = now.add_seconds(5);
    let outcome2 = some(
        ok(d.device_sync(sync_update(&t, &dev.id, now2).facts(facts))
            .await),
        "second sync outcome",
    );
    assert_eq!(
        (
            outcome2.device.manifest_token,
            outcome2.device.last_status_token.clone(),
            outcome2.device.statuses,
            outcome2.device.last_error,
            outcome2.device.last_check_in_at
        ),
        (
            Some(manifest_token),
            Some(status_token.clone()),
            statuses,
            None,
            Some(now2)
        )
    );
    assert_eq!(outcome2.stored_status_token, Some(status_token));
    assert!(
        ok(d.device_sync(sync_update(&t, &DeviceId::generate(), now2))
            .await)
        .is_none()
    );

    let facts_search = ok(d
        .device_list(
            &t,
            DeviceFilter {
                mode: None,
                state: None,
                search: Some("PLAY_SERV".to_owned()),
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert!(facts_search.items.iter().any(|item| item.id == dev.id));
}

async fn test_device_actions(d: &dyn Depot) {
    let t = create_test_tenant(d, "Device Actions").await;
    let a = Actor::Account {
        email: email("actions-actor"),
    };
    let (dev, _) = create_enrolled_device(d, &t, ManagementMode::WorkProfile).await;
    let did = dev.id.to_string();
    let now = Timestamp::now();

    assert_eq!(
        ok(d.device_action_create(android_action(
            &t,
            "act-missing",
            &DeviceId::generate().to_string(),
            "wipe",
            now,
            &a
        ))
        .await),
        DeviceActionCreateOutcome::DeviceNotFound
    );
    let before_wake = ok(d.wake_latest_id().await);
    let wipe = match ok(d
        .device_action_create(android_action(&t, "act-wipe-1", &did, "wipe", now, &a))
        .await)
    {
        DeviceActionCreateOutcome::Created(record) => record,
        other => panic!("unexpected create outcome: {other:?}"),
    };
    assert_eq!(
        (
            &wipe.id,
            &wipe.tenant_id,
            &wipe.device_id,
            wipe.platform,
            wipe.action_type.as_str(),
            wipe.requested_at
        ),
        (
            &"act-wipe-1".to_owned(),
            &t,
            &did,
            DevicePlatform::Android,
            "wipe",
            now
        )
    );
    assert_eq!(wipe.requested_by, a);
    assert!(
        wipe.delivered_at.is_none()
            && wipe.acknowledged_at.is_none()
            && wipe.completed_at.is_none()
    );
    assert!(wipe.cancelled_at.is_none() && wipe.failed_at.is_none() && wipe.error.is_none());
    assert_eq!(
        ok(d.device_action_get(&t, &did, "act-wipe-1").await),
        Some(wipe.clone())
    );
    assert_eq!(ok(d.device_action_list(&t, &did).await), vec![wipe.clone()]);
    let wakes = ok(d.wake_list_after(&dev.id, before_wake, 10).await);
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].reason, WakeReason::CommandQueued);

    match ok(d
        .device_action_create(android_action(
            &t,
            "act-wipe-duplicate",
            &did,
            "wipe",
            now.add_seconds(1),
            &a,
        ))
        .await)
    {
        DeviceActionCreateOutcome::AlreadyPending(record) => assert_eq!(record.id, "act-wipe-1"),
        other => panic!("expected AlreadyPending, got {other:?}"),
    }
    assert!(matches!(
        ok(
            d.device_action_create(android_action(&t, "act-lock-1", &did, "lock", now, &a))
                .await
        ),
        DeviceActionCreateOutcome::Created(_)
    ));

    let cancel_now = now.add_seconds(2);
    let cancelled = match ok(d
        .device_action_cancel(&t, &did, "act-wipe-1", cancel_now)
        .await)
    {
        DeviceActionCancelOutcome::Cancelled(record) => record,
        other => panic!("unexpected cancel outcome: {other:?}"),
    };
    assert_eq!(cancelled.cancelled_at, Some(cancel_now));
    assert_eq!(
        ok(d.device_action_cancel(&t, &did, "act-missing", cancel_now)
            .await),
        DeviceActionCancelOutcome::NotFound
    );
    match ok(d
        .device_action_cancel(&t, &did, "act-wipe-1", cancel_now)
        .await)
    {
        DeviceActionCancelOutcome::InvalidState(record) => {
            assert_eq!(record.cancelled_at, Some(cancel_now))
        }
        other => panic!("expected InvalidState, got {other:?}"),
    }

    let wipe_now = now.add_seconds(3);
    assert!(matches!(
        ok(
            d.device_action_create(android_action(&t, "act-wipe-2", &did, "wipe", wipe_now, &a))
                .await
        ),
        DeviceActionCreateOutcome::Created(_)
    ));
    let deliver_now = now.add_seconds(4);
    let delivered = some(
        ok(d.device_sync(sync_update(&t, &dev.id, deliver_now)).await),
        "deliver actions",
    );
    assert_eq!(delivered.commands.len(), 2);
    assert!(delivered.commands.contains(&Command::Lock {
        id: CommandId::new("act-lock-1")
    }));
    assert!(delivered.commands.contains(&Command::Wipe {
        id: CommandId::new("act-wipe-2")
    }));
    assert_eq!(delivered.device.state, DeviceState::Enrolled);
    assert_eq!(
        get_action(d, &t, &did, "act-wipe-2").await.delivered_at,
        Some(deliver_now)
    );
    assert!(matches!(
        ok(
            d.device_action_cancel(&t, &did, "act-wipe-2", deliver_now.add_seconds(1))
                .await
        ),
        DeviceActionCancelOutcome::InvalidState(_)
    ));

    let ack_now = now.add_seconds(5);
    let acknowledged = some(
        ok(
            d.device_sync(sync_update(&t, &dev.id, ack_now).acks(vec![ack(
                "act-wipe-2",
                CommandOutcome::Received,
                None,
            )]))
            .await,
        ),
        "acknowledge action",
    );
    assert_eq!(acknowledged.device.state, DeviceState::Unenrolling);
    assert_eq!(
        get_action(d, &t, &did, "act-wipe-2").await.acknowledged_at,
        Some(ack_now)
    );

    let complete_now = now.add_seconds(6);
    let completed = some(
        ok(
            d.device_sync(sync_update(&t, &dev.id, complete_now).acks(vec![
                ack("act-wipe-2", CommandOutcome::Completed, Some("done")),
                ack("act-lock-1", CommandOutcome::Completed, None),
            ]))
            .await,
        ),
        "complete actions",
    );
    assert_eq!(completed.device.state, DeviceState::Unenrolled);
    let completed_action = get_action(d, &t, &did, "act-wipe-2").await;
    assert_eq!(completed_action.completed_at, Some(complete_now));
    assert_eq!(
        get_action(d, &t, &did, "act-lock-1").await.completed_at,
        Some(complete_now)
    );
    assert_eq!(ok(d.device_action_list(&t, &did).await).len(), 3);

    let (failed_device, _) = create_enrolled_device(d, &t, ManagementMode::WorkProfile).await;
    let failed_device_id = failed_device.id.to_string();
    let failed_now = Timestamp::now();
    create_android_action(
        d,
        &t,
        "act-fail-1",
        &failed_device_id,
        "unenroll",
        failed_now,
        &a,
    )
    .await;
    let delivered = some(
        ok(d.device_sync(sync_update(
            &t,
            &failed_device.id,
            failed_now.add_seconds(1),
        ))
        .await),
        "deliver failed action",
    );
    assert_eq!(
        delivered.commands,
        vec![Command::Unenroll {
            id: CommandId::new("act-fail-1")
        }]
    );
    ok(d.device_sync(
        sync_update(&t, &failed_device.id, failed_now.add_seconds(2)).acks(vec![ack(
            "act-fail-1",
            CommandOutcome::Failed,
            Some("boom"),
        )]),
    )
    .await);
    let failed_action = get_action(d, &t, &failed_device_id, "act-fail-1").await;
    assert_eq!(
        (failed_action.failed_at, failed_action.error.as_deref()),
        (Some(failed_now.add_seconds(2)), Some("boom"))
    );
    create_android_action(
        d,
        &t,
        "act-fail-2",
        &failed_device_id,
        "unenroll",
        failed_now.add_seconds(3),
        &a,
    )
    .await;
    ok(d.device_sync(sync_update(
        &t,
        &failed_device.id,
        failed_now.add_seconds(4),
    ))
    .await);
    ok(d.device_sync(
        sync_update(&t, &failed_device.id, failed_now.add_seconds(5)).acks(vec![ack(
            "act-fail-2",
            CommandOutcome::Unsupported,
            None,
        )]),
    )
    .await);
    let unsupported = get_action(d, &t, &failed_device_id, "act-fail-2").await;
    assert_eq!(
        (unsupported.failed_at, unsupported.error.as_deref()),
        (Some(failed_now.add_seconds(5)), Some("unsupported"))
    );

    let (sync_device, _) = create_enrolled_device(d, &t, ManagementMode::WorkProfile).await;
    let sync_device_id = sync_device.id.to_string();
    let sync_now = Timestamp::now();
    create_android_action(d, &t, "act-sync-1", &sync_device_id, "sync", sync_now, &a).await;
    let delivered = some(
        ok(
            d.device_sync(sync_update(&t, &sync_device.id, sync_now.add_seconds(1)))
                .await,
        ),
        "sync outcome",
    );
    assert_eq!(
        delivered.commands,
        vec![Command::Sync {
            id: CommandId::new("act-sync-1")
        }]
    );
    let sync_action = get_action(d, &t, &sync_device_id, "act-sync-1").await;
    assert_eq!(
        (sync_action.delivered_at, sync_action.completed_at),
        (Some(sync_now.add_seconds(1)), None)
    );
    ok(d.device_sync(
        sync_update(&t, &sync_device.id, sync_now.add_seconds(2)).acks(vec![ack(
            "act-sync-1",
            CommandOutcome::Completed,
            None,
        )]),
    )
    .await);
    let sync_action = get_action(d, &t, &sync_device_id, "act-sync-1").await;
    assert_eq!(
        (sync_action.completed_at, sync_action.acknowledged_at),
        (Some(sync_now.add_seconds(2)), Some(sync_now.add_seconds(2)))
    );

    create_android_action(
        d,
        &t,
        "act-sync-2",
        &sync_device_id,
        "sync",
        sync_now.add_seconds(2),
        &a,
    )
    .await;
    let completed_pending = ok(d
        .device_action_complete_pending(
            &t,
            &sync_device_id,
            DevicePlatform::Android,
            "sync",
            sync_now.add_seconds(3),
        )
        .await);
    assert_eq!(completed_pending.len(), 1);
    assert_eq!(
        (
            completed_pending[0].id.as_str(),
            completed_pending[0].completed_at
        ),
        ("act-sync-2", Some(sync_now.add_seconds(3)))
    );

    for (id, at) in [("act-sync-3", 4), ("act-sync-4", 6)] {
        create_android_action(
            d,
            &t,
            id,
            &sync_device_id,
            "sync",
            sync_now.add_seconds(at),
            &a,
        )
        .await;
        if id == "act-sync-3" {
            let marked = some(
                ok(d.device_action_mark_delivered(
                    &t,
                    &sync_device_id,
                    id,
                    sync_now.add_seconds(5),
                )
                .await),
                "delivered sync action",
            );
            assert_eq!(
                (marked.delivered_at, marked.completed_at),
                (Some(sync_now.add_seconds(5)), None)
            );
            ok(d.device_action_complete_pending(
                &t,
                &sync_device_id,
                DevicePlatform::Android,
                "sync",
                sync_now.add_seconds(5),
            )
            .await);
        }
    }
    let failed = some(
        ok(d.device_action_fail(
            &t,
            &sync_device_id,
            "act-sync-4",
            "no push token",
            sync_now.add_seconds(7),
        )
        .await),
        "failed sync action",
    );
    assert_eq!(
        (failed.failed_at, failed.error.as_deref()),
        (Some(sync_now.add_seconds(7)), Some("no push token"))
    );
    let unchanged = some(
        ok(d.device_action_fail(
            &t,
            &sync_device_id,
            "act-sync-3",
            "too late",
            sync_now.add_seconds(8),
        )
        .await),
        "completed sync action",
    );
    assert_eq!(
        (unchanged.failed_at, unchanged.completed_at),
        (None, Some(sync_now.add_seconds(5)))
    );

    let (user_device, _) = create_enrolled_device(d, &t, ManagementMode::WorkProfile).await;
    let user_device_id = user_device.id.to_string();
    let user_now = Timestamp::now();
    create_android_action(
        d,
        &t,
        "act-user-1",
        &user_device_id,
        "unenroll",
        user_now,
        &a,
    )
    .await;
    let user_updated = some(
        ok(d.device_user_unenroll(
            &t,
            &user_device.id,
            Some("user-requested"),
            user_now.add_seconds(1),
        )
        .await),
        "user unenroll",
    );
    assert_eq!(user_updated.state, DeviceState::Unenrolled);
    assert_eq!(
        get_action(d, &t, &user_device_id, "act-user-1")
            .await
            .completed_at,
        Some(user_now.add_seconds(1))
    );

    let (report_device, _) = create_enrolled_device(d, &t, ManagementMode::WorkProfile).await;
    let report_device_id = report_device.id.to_string();
    let report_now = Timestamp::now();
    create_android_action(
        d,
        &t,
        "act-report-1",
        &report_device_id,
        "unenroll",
        report_now,
        &a,
    )
    .await;
    let report_updated = some(
        ok(d.device_report_unenrolled(
            &t,
            &report_device.id,
            Some("profile-gone"),
            report_now.add_seconds(1),
        )
        .await),
        "report unenrolled",
    );
    assert_eq!(report_updated.state, DeviceState::Unenrolled);
    assert_eq!(
        get_action(d, &t, &report_device_id, "act-report-1")
            .await
            .completed_at,
        Some(report_now.add_seconds(1))
    );

    let (unconfirmed_device, _) = create_enrolled_device(d, &t, ManagementMode::WorkProfile).await;
    let unconfirmed_device_id = unconfirmed_device.id.to_string();
    let base = Timestamp::now();
    create_android_action(
        d,
        &t,
        "act-unconfirmed-1",
        &unconfirmed_device_id,
        "unenroll",
        base,
        &a,
    )
    .await;
    ok(
        d.device_sync(sync_update(&t, &unconfirmed_device.id, base.add_seconds(1)))
            .await,
    );
    ok(d.device_sync(
        sync_update(&t, &unconfirmed_device.id, base.add_seconds(2)).acks(vec![ack(
            "act-unconfirmed-1",
            CommandOutcome::Received,
            None,
        )]),
    )
    .await);
    ok(
        d.android_cleanup(base.add_days(1), base.add_days(1), base.add_seconds(3))
            .await,
    );
    assert_eq!(
        some(
            ok(d.device_get(&t, &unconfirmed_device.id).await),
            "unconfirmed device"
        )
        .state,
        DeviceState::UnenrollUnconfirmed
    );

    // Apple actions are linked to apple_commands by the shared action id.
    let apple_now = Timestamp::now();
    let apple = ok(d
        .apple_device_authenticate(apple_auth(
            &t,
            "apple-action-device",
            "UDID-ACTION",
            "cert-action",
            apple_now,
        ))
        .await);
    create_apple_action(d, &t, "act-apple-wipe", &apple.id, "wipe", apple_now, &a).await;
    ok(d.apple_command_queue(apple_command(
        &t,
        apple.id.clone(),
        "act-apple-wipe",
        "wipe",
        apple_now,
    ))
    .await);
    let next = some(
        ok(
            d.apple_command_next(&t, &apple.id, apple_now.add_seconds(1))
                .await,
        ),
        "apple command next",
    );
    assert_eq!(next.id, "act-apple-wipe");
    assert_eq!(
        get_action(d, &t, &apple.id, "act-apple-wipe")
            .await
            .delivered_at,
        Some(apple_now.add_seconds(1))
    );
    assert!(ok(d
        .apple_command_complete(
            &t,
            "act-apple-wipe",
            "Acknowledged",
            Some("{}"),
            apple_now.add_seconds(2)
        )
        .await));
    let apple_action = get_action(d, &t, &apple.id, "act-apple-wipe").await;
    assert_eq!(
        (apple_action.acknowledged_at, apple_action.completed_at),
        (
            Some(apple_now.add_seconds(2)),
            Some(apple_now.add_seconds(2))
        )
    );

    create_apple_action(
        d,
        &t,
        "act-apple-error",
        &apple.id,
        "restart",
        apple_now.add_seconds(3),
        &a,
    )
    .await;
    ok(d.apple_command_queue(apple_command(
        &t,
        apple.id.clone(),
        "act-apple-error",
        "restart",
        apple_now.add_seconds(3),
    ))
    .await);
    ok(
        d.apple_command_next(&t, &apple.id, apple_now.add_seconds(4))
            .await,
    );
    assert!(ok(d
        .apple_command_complete(
            &t,
            "act-apple-error",
            "Error",
            Some("nope"),
            apple_now.add_seconds(5)
        )
        .await));
    let apple_error = get_action(d, &t, &apple.id, "act-apple-error").await;
    assert_eq!(
        (apple_error.failed_at, apple_error.error.as_deref()),
        (Some(apple_now.add_seconds(5)), Some("nope"))
    );

    create_apple_action(
        d,
        &t,
        "act-apple-cancel",
        &apple.id,
        "lock",
        apple_now.add_seconds(6),
        &a,
    )
    .await;
    ok(d.apple_command_queue(apple_command(
        &t,
        apple.id.clone(),
        "act-apple-cancel",
        "lock",
        apple_now.add_seconds(6),
    ))
    .await);
    assert!(matches!(
        ok(
            d.device_action_cancel(&t, &apple.id, "act-apple-cancel", apple_now.add_seconds(7))
                .await
        ),
        DeviceActionCancelOutcome::Cancelled(_)
    ));
    assert!(
        ok(
            d.apple_command_next(&t, &apple.id, apple_now.add_seconds(8))
                .await
        )
        .is_none()
    );
}

async fn test_device_delete(d: &dyn Depot) {
    let t = create_test_tenant(d, "Device Delete").await;
    let a = Actor::Account {
        email: email("delete-actor"),
    };
    let (android, certificate) = create_enrolled_device(d, &t, ManagementMode::WorkProfile).await;
    assert_eq!(
        ok(
            d.device_delete(&t, DevicePlatform::Android, android.id.as_str())
                .await
        ),
        DeviceDeleteOutcome::StillManaged
    );
    let now = Timestamp::now();
    create_android_action(
        d,
        &t,
        "act-delete-1",
        android.id.as_str(),
        "unenroll",
        now,
        &a,
    )
    .await;
    ok(
        d.device_user_unenroll(&t, &android.id, None, now.add_seconds(1))
            .await,
    );
    assert_eq!(
        ok(
            d.device_delete(&t, DevicePlatform::Android, android.id.as_str())
                .await
        ),
        DeviceDeleteOutcome::Deleted
    );
    assert_eq!(ok(d.device_get(&t, &android.id).await), None);
    assert_eq!(
        ok(d.device_action_list(&t, android.id.as_str()).await),
        Vec::new()
    );
    assert_eq!(ok(d.certificate_get(&t, &certificate.id).await), None);
    assert_eq!(
        ok(
            d.device_delete(&t, DevicePlatform::Android, android.id.as_str())
                .await
        ),
        DeviceDeleteOutcome::NotFound
    );

    let enrolling = ok(d
        .apple_device_authenticate(apple_auth(
            &t,
            "apple-enrolling-delete",
            "UDID-DELETE-1",
            "cert-delete-1",
            now,
        ))
        .await);
    assert_eq!(
        ok(d.device_delete(&t, DevicePlatform::Apple, &enrolling.id)
            .await),
        DeviceDeleteOutcome::Deleted
    );
    assert_eq!(ok(d.apple_device_get(&t, &enrolling.id).await), None);

    let apple = ok(d
        .apple_device_authenticate(apple_auth(
            &t,
            "apple-enrolled-delete",
            "UDID-DELETE-2",
            "cert-delete-2",
            now,
        ))
        .await);
    ok(d.apple_device_token_update(
        &t,
        &apple.id,
        apple_token_update(
            "com.apple.mgmt.test",
            vec![1, 2, 3],
            "magic",
            now.add_seconds(1),
        ),
    )
    .await);
    assert_eq!(
        ok(d.device_delete(&t, DevicePlatform::Apple, &apple.id).await),
        DeviceDeleteOutcome::StillManaged
    );
    ok(d.apple_device_checkout(&t, &apple.id, now.add_seconds(2))
        .await);
    assert_eq!(
        ok(d.device_delete(&t, DevicePlatform::Apple, &apple.id).await),
        DeviceDeleteOutcome::Deleted
    );
    assert_eq!(ok(d.apple_device_get(&t, &apple.id).await), None);
    assert!(ok(d.apple_command_list(&t, &apple.id).await).is_empty());
}

async fn test_android_certificates(d: &dyn Depot) {
    let t = create_test_tenant(d, "Android Certificates").await;
    let (dev, current) = create_enrolled_device(d, &t, ManagementMode::WorkProfile).await;
    assert_eq!(
        ok(d.certificate_lookup(&current.issuer_id, &current.serial)
            .await),
        CertificateLookup::Found(current.clone())
    );
    assert_eq!(
        ok(d.certificate_lookup(&current.issuer_id, "missing-serial")
            .await),
        CertificateLookup::NotFound
    );
    assert_eq!(
        ok(d.certificate_get(&t, &current.id).await),
        Some(current.clone())
    );
    assert_eq!(
        ok(d.certificate_get(&t, &CertificateId::generate()).await),
        None
    );

    let now = Timestamp::now();
    let pending2 = match ok(d
        .certificate_set_pending(
            &t,
            &dev.id,
            new_device_certificate(&t, &dev.id, "csr-2", now),
            now,
        )
        .await)
    {
        CertificatePending::Set(certificate) => certificate,
        other => panic!("unexpected set pending outcome: {other:?}"),
    };
    assert_eq!(
        (
            pending2.kind,
            pending2.activated_at,
            pending2.retired_at,
            pending2.device_id.clone()
        ),
        (
            CertificateKind::PendingDevice,
            None,
            None,
            Some(dev.id.clone())
        )
    );
    assert_eq!(
        ok(d.certificate_get(&t, &pending2.id).await),
        Some(pending2.clone())
    );
    let reloaded = some(ok(d.device_get(&t, &dev.id).await), "device with pending");
    assert_eq!(
        (
            reloaded.pending_certificate_id.clone(),
            reloaded.current_certificate_id.clone()
        ),
        (Some(pending2.id.clone()), Some(current.id.clone()))
    );

    let now1 = now.add_seconds(1);
    let pending3 = match ok(d
        .certificate_set_pending(
            &t,
            &dev.id,
            new_device_certificate(&t, &dev.id, "csr-3", now1),
            now1,
        )
        .await)
    {
        CertificatePending::Set(certificate) => certificate,
        other => panic!("unexpected set pending outcome: {other:?}"),
    };
    assert_eq!(
        some(
            ok(d.certificate_get(&t, &pending2.id).await),
            "retired pending certificate"
        )
        .retired_at,
        Some(now1)
    );
    assert_eq!(
        some(
            ok(d.device_get(&t, &dev.id).await),
            "device with replaced pending"
        )
        .pending_certificate_id,
        Some(pending3.id.clone())
    );

    let now2 = now.add_seconds(2);
    assert_eq!(
        ok(d.certificate_activate(&t, &dev.id, &pending2.id, now2)
            .await),
        CertificateActivate::InvalidState
    );
    let activated = match ok(d
        .certificate_activate(&t, &dev.id, &pending3.id, now2)
        .await)
    {
        CertificateActivate::Activated(certificate) => certificate,
        other => panic!("unexpected activate outcome: {other:?}"),
    };
    assert_eq!(
        (activated.kind, activated.activated_at, activated.retired_at),
        (CertificateKind::Device, Some(now2), None)
    );
    assert_eq!(
        some(
            ok(d.certificate_get(&t, &current.id).await),
            "retired current certificate"
        )
        .retired_at,
        Some(now2)
    );
    let activated_device = some(
        ok(d.device_get(&t, &dev.id).await),
        "device with active certificate",
    );
    assert_eq!(
        (
            activated_device.current_certificate_id.clone(),
            activated_device.pending_certificate_id
        ),
        (Some(pending3.id.clone()), None)
    );
    assert_eq!(
        ok(d.certificate_lookup(&pending3.issuer_id, &pending3.serial)
            .await),
        CertificateLookup::Found(activated.clone())
    );
    assert_eq!(
        ok(
            d.certificate_activate(&t, &dev.id, &pending3.id, now.add_seconds(3))
                .await
        ),
        CertificateActivate::AlreadyActive(activated)
    );
    assert_eq!(
        ok(
            d.certificate_activate(&t, &dev.id, &CertificateId::generate(), now.add_seconds(4))
                .await
        ),
        CertificateActivate::NotFound
    );

    assert_eq!(
        ok(d.certificate_set_pending(
            &t,
            &DeviceId::generate(),
            new_device_certificate(&t, &DeviceId::generate(), "csr-missing", now),
            now
        )
        .await),
        CertificatePending::NotFound
    );
    ok(
        d.device_user_unenroll(&t, &dev.id, None, now.add_seconds(5))
            .await,
    );
    assert_eq!(
        ok(d.certificate_set_pending(
            &t,
            &dev.id,
            new_device_certificate(&t, &dev.id, "csr-unenrolled", now),
            now.add_seconds(5)
        )
        .await),
        CertificatePending::InvalidState
    );
}

async fn try_lease(
    d: &dyn Depot,
    name: &str,
    holder: &str,
    acquired: Timestamp,
    expires: Timestamp,
) -> bool {
    ok(d.lease_acquire(name, holder, acquired, expires).await)
}

async fn test_android_pki_and_leases(d: &dyn Depot) {
    let key = format!("pki-{}", TenantId::generate());
    let now = Timestamp::now();
    assert_eq!(ok(d.pki_state_get(&key).await), None);
    ok(d.pki_state_put(&key, "value-1", now).await);
    let record = some(ok(d.pki_state_get(&key).await), "pki state record");
    assert_eq!(
        (&record.key, record.value.as_str(), record.updated_at),
        (&key, "value-1", now)
    );
    let now2 = now.add_seconds(1);
    ok(d.pki_state_put(&key, "value-2", now2).await);
    let record = some(ok(d.pki_state_get(&key).await), "updated pki state record");
    assert_eq!(
        (record.value.as_str(), record.updated_at),
        ("value-2", now2)
    );
    assert_eq!(ok(d.pki_state_get(&format!("{key}-missing")).await), None);

    let name = format!("lease-{}", TenantId::generate());
    assert!(try_lease(d, &name, "holder-a", now, now.add_seconds(60)).await);
    assert!(
        try_lease(
            d,
            &name,
            "holder-a",
            now.add_seconds(10),
            now.add_seconds(120)
        )
        .await
    );
    assert!(
        !try_lease(
            d,
            &name,
            "holder-b",
            now.add_seconds(20),
            now.add_seconds(180)
        )
        .await
    );
    assert!(
        try_lease(
            d,
            &name,
            "holder-b",
            now.add_seconds(121),
            now.add_seconds(240)
        )
        .await
    );
    assert!(
        !try_lease(
            d,
            &name,
            "holder-a",
            now.add_seconds(122),
            now.add_seconds(300)
        )
        .await
    );
    assert!(!ok(d.lease_release(&name, "holder-a").await));
    assert!(ok(d.lease_release(&name, "holder-b").await));
    assert!(!ok(d.lease_release(&name, "holder-b").await));
    assert!(
        try_lease(
            d,
            &name,
            "holder-a",
            now.add_seconds(123),
            now.add_seconds(400)
        )
        .await
    );
    assert!(ok(d.lease_release(&name, "holder-a").await));
}

async fn test_android_wake_rows(d: &dyn Depot) {
    let t = create_test_tenant(d, "Android Wake Rows").await;
    let a = Actor::Account {
        email: email("wake-actor"),
    };
    let (dev, _) = create_enrolled_device(d, &t, ManagementMode::WorkProfile).await;
    let before = ok(d.wake_latest_id().await);
    let now = Timestamp::now();
    let mut times = Vec::new();
    for offset in 0..3 {
        let at = now.add_seconds(offset);
        let id = format!("act-wake-{offset}");
        create_android_action(d, &t, &id, dev.id.as_str(), "unenroll", at, &a).await;
        assert!(matches!(
            ok(
                d.device_action_cancel(&t, dev.id.as_str(), &id, at.add_seconds(1))
                    .await
            ),
            DeviceActionCancelOutcome::Cancelled(_)
        ));
        times.push(at);
    }
    let rows = ok(d.wake_list_after(&dev.id, before, 10).await);
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|row| row.device_id == dev.id
        && row.tenant_id == t
        && row.reason == WakeReason::CommandQueued));
    assert!(rows[0].id < rows[1].id && rows[1].id < rows[2].id);
    assert_eq!(rows.iter().map(|r| r.created_at).collect::<Vec<_>>(), times);
    assert!(ok(d.wake_latest_id().await) >= rows[2].id);
    let limited = ok(d.wake_list_after(&dev.id, before, 1).await);
    assert_eq!((limited.len(), limited[0].id), (1, rows[0].id));
    let after_first = ok(d.wake_list_after(&dev.id, rows[0].id, 10).await);
    assert_eq!(
        after_first.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![rows[1].id, rows[2].id]
    );
}

async fn test_android_cleanup(d: &dyn Depot) {
    let t = create_test_tenant(d, "Android Cleanup").await;
    let now = Timestamp::now();
    let (dev, _) = create_enrolled_device(d, &t, ManagementMode::WorkProfile).await;
    let create_token = |token: [u8; 32],
                        mode: Option<ManagementMode>,
                        expires_at: Timestamp,
                        created_at: Timestamp| {
        d.enrollment_token_create(enrollment_token(&t, token, mode, expires_at, created_at))
    };
    let expired_token = unique_bytes();
    ok(create_token(
        expired_token,
        None,
        now.add_seconds(-1),
        now.add_minutes(-10),
    )
    .await);
    let live_token = unique_bytes();
    ok(create_token(
        live_token,
        Some(ManagementMode::DeviceOwner),
        now.add_days(1),
        now,
    )
    .await);
    let consumed_token = unique_bytes();
    ok(create_token(
        consumed_token,
        Some(ManagementMode::DeviceOwner),
        now.add_days(1),
        now,
    )
    .await);
    let _ =
        create_enrolled_device_with_token(d, &t, ManagementMode::DeviceOwner, Some(consumed_token))
            .await;
    assert!(
        some(
            ok(d.enrollment_token_get(&consumed_token).await),
            "consumed token before cleanup"
        )
        .consumed_at
        .is_some()
    );

    let expired_session = EnrollmentSessionId::generate();
    let live_session = EnrollmentSessionId::generate();
    for (id, expires_at, created_at) in [
        (
            expired_session.clone(),
            now.add_seconds(-1),
            now.add_minutes(-10),
        ),
        (live_session.clone(), now.add_days(1), now),
    ] {
        ok(d.enrollment_session_create(NewEnrollmentSession {
            expires_at,
            ..enrollment_session(
                &t,
                id,
                ManagementMode::WorkProfile,
                format!("csr-{}", EnrollmentSessionId::generate()),
                created_at,
            )
        })
        .await);
    }

    let pending = match ok(d
        .certificate_set_pending(
            &t,
            &dev.id,
            new_device_certificate(&t, &dev.id, "csr-cleanup", now.add_minutes(-5)),
            now,
        )
        .await)
    {
        CertificatePending::Set(certificate) => certificate,
        other => panic!("unexpected set pending outcome: {other:?}"),
    };
    let manifest_for = |tag: &str| {
        Manifest::from_declarations(&[Declaration::activation(
            declaration_id(tag),
            None,
            Vec::new(),
        )])
    };
    let unref_manifest = manifest_for("cleanup-unref");
    let deployment_manifest = manifest_for("cleanup-deployment");
    let device_manifest = manifest_for("cleanup-device");
    for manifest in [&unref_manifest, &deployment_manifest, &device_manifest] {
        ok(d.manifest_put(&t, manifest).await);
    }
    let o = email("android-cleanup-actor");
    let deployment = create_deployment_ok(
        d,
        &t,
        deployment_new("android-cleanup-config", &[o.clone()]),
        &account(&o),
    )
    .await;
    ok(
        d.deployment_manifest_set(&t, deployment.version, &deployment_manifest.token)
            .await,
    );
    let sync_now = Timestamp::now();
    ok(
        d.device_sync(sync_update(&t, &dev.id, sync_now).manifest(&device_manifest.token.clone()))
            .await,
    );

    let counts = ok(d
        .android_cleanup(now, now.add_days(1), now.add_days(-1))
        .await);
    assert!(
        counts.enrollment_sessions >= 1
            && counts.enrollment_tokens >= 2
            && counts.pending_certificates >= 1
            && counts.manifests >= 1
    );
    assert_eq!(ok(d.enrollment_token_get(&expired_token).await), None);
    assert_eq!(ok(d.enrollment_token_get(&consumed_token).await), None);
    assert!(ok(d.enrollment_token_get(&live_token).await).is_some());
    assert_eq!(ok(d.enrollment_session_get(&expired_session).await), None);
    assert!(ok(d.enrollment_session_get(&live_session).await).is_some());
    assert_eq!(ok(d.manifest_get(&t, &unref_manifest.token).await), None);
    assert_eq!(
        ok(d.manifest_get(&t, &deployment_manifest.token).await),
        Some(deployment_manifest)
    );
    assert_eq!(
        ok(d.manifest_get(&t, &device_manifest.token).await),
        Some(device_manifest.clone())
    );
    assert_eq!(
        some(
            ok(d.certificate_get(&t, &pending.id).await),
            "retired pending certificate"
        )
        .retired_at,
        Some(now)
    );
    let cleaned_device = some(ok(d.device_get(&t, &dev.id).await), "cleaned device");
    assert_eq!(
        (
            cleaned_device.pending_certificate_id,
            cleaned_device.manifest_token
        ),
        (None, Some(device_manifest.token))
    );
}

async fn test_android_deployment_wakes(d: &dyn Depot) {
    let t = create_test_tenant(d, "Android Deployment Wakes").await;
    let (device_a, _) = create_enrolled_device(d, &t, ManagementMode::WorkProfile).await;
    let (device_b, _) = create_enrolled_device(d, &t, ManagementMode::DeviceOwner).await;
    let o = email("android-deployment-wakes");
    let a = account(&o);
    let dep1 =
        create_deployment_ok(d, &t, deployment_new("android-wake-1", &[o.clone()]), &a).await;
    let dep2 =
        create_deployment_ok(d, &t, deployment_new("android-wake-2", &[o.clone()]), &a).await;
    let base = ok(d.wake_latest_id().await);
    let wakes = |after: i64| {
        let id = device_a.id.clone();
        async move { ok(d.wake_list_after(&id, after, 200).await) }
    };

    assert!(matches!(
        ok(d.deployment_approve(&t, dep1.version, false, &a).await),
        DeploymentApprove::Approved(_)
    ));
    let wakes_a = wakes(base).await;
    let wakes_b = ok(d.wake_list_after(&device_b.id, base, 200).await);
    assert_eq!(
        (
            wakes_a.len(),
            wakes_a[0].reason.clone(),
            wakes_b.len(),
            wakes_b[0].reason.clone()
        ),
        (
            1,
            WakeReason::DesiredStateChanged,
            1,
            WakeReason::DesiredStateChanged
        )
    );
    let after_approve_a = wakes_a[0].id;
    let after_approve_b = wakes_b[0].id;

    assert!(matches!(
        ok(d.deployment_approve(&t, dep2.version, true, &a).await),
        DeploymentApprove::Approved(_)
    ));
    let wakes_a2 = wakes(after_approve_a).await;
    let wakes_b2 = ok(d.wake_list_after(&device_b.id, after_approve_b, 200).await);
    assert_eq!(
        (
            wakes_a2.len(),
            wakes_a2[0].reason.clone(),
            wakes_b2.len(),
            wakes_b2[0].reason.clone()
        ),
        (
            1,
            WakeReason::DesiredStateChanged,
            1,
            WakeReason::DesiredStateChanged
        )
    );
    let after_force_a = wakes_a2[0].id;
    let after_force_b = wakes_b2[0].id;

    assert!(matches!(
        ok(d.deployment_promote(&t, dep1.version).await),
        DeploymentPromote::Promoted(_)
    ));
    let wakes_a3 = wakes(after_force_a).await;
    let wakes_b3 = ok(d.wake_list_after(&device_b.id, after_force_b, 200).await);
    assert_eq!(
        (
            wakes_a3.len(),
            wakes_a3[0].reason.clone(),
            wakes_b3.len(),
            wakes_b3[0].reason.clone()
        ),
        (
            1,
            WakeReason::DesiredStateChanged,
            1,
            WakeReason::DesiredStateChanged
        )
    );

    // Promoting the already-active deployment does not wake again.
    assert!(matches!(
        ok(d.deployment_promote(&t, dep1.version).await),
        DeploymentPromote::Promoted(_)
    ));
    assert!(wakes(wakes_a3[0].id).await.is_empty());
}

async fn test_apple(d: &dyn Depot) {
    test_apple_devices(d).await;
    test_apple_enrollment_scep(d).await;
    test_apple_ca_certs(d).await;
    test_apple_commands(d).await;
    test_apple_command_not_now(d).await;
    test_apple_apns_requests(d).await;
    test_apple_purge(d).await;
}

async fn test_apple_devices(d: &dyn Depot) {
    let t = create_test_tenant(d, "Apple Devices").await;
    let now = timestamp("2026-03-01T00:00:00Z");
    let cert = ok(d
        .apple_certificate_create(NewAppleIssuedCertificate {
            id: "apple-cert-device-1".to_owned(),
            tenant_id: t.clone(),
            device_id: None,
            serial: format!("apple-serial-{}", TenantId::generate()),
            issuer_id: "apple-issuer".to_owned(),
            certificate_chain_pem: "-----BEGIN CERTIFICATE-----\ntest\n-----END CERTIFICATE-----"
                .to_owned(),
            issued_at: now,
            expires_at: now.add_days(365),
        })
        .await);
    assert_eq!((cert.device_id, cert.revoked_at), (None, None));

    let first = ok(d
        .apple_device_authenticate(AppleAuthenticateInput {
            enrollment_id: Some("enroll-1".to_owned()),
            device_name: Some("Bob iPad".to_owned()),
            model: Some("iPad14,3".to_owned()),
            model_identifier: Some("iPad14,3".to_owned()),
            product_name: Some("iPad Pro".to_owned()),
            os_version: Some("18.1".to_owned()),
            build_version: Some("22B83".to_owned()),
            serial_number: Some("SER-ONE".to_owned()),
            ..apple_auth(&t, "apple-dev-1", "UDID-APPLE-1", cert.id.clone(), now)
        })
        .await);
    assert_eq!(
        first,
        AppleDeviceRecord {
            id: "apple-dev-1".to_owned(),
            tenant_id: t.clone(),
            udid: "UDID-APPLE-1".to_owned(),
            enrollment_id: Some("enroll-1".to_owned()),
            serial_number: Some("SER-ONE".to_owned()),
            device_name: Some("Bob iPad".to_owned()),
            model: Some("iPad14,3".to_owned()),
            model_identifier: Some("iPad14,3".to_owned()),
            product_name: Some("iPad Pro".to_owned()),
            os_version: Some("18.1".to_owned()),
            build_version: Some("22B83".to_owned()),
            supervised: None,
            state: AppleDeviceState::Enrolling,
            certificate_id: Some(cert.id.clone()),
            topic: None,
            push_token: None,
            push_magic: None,
            unlock_token: None,
            bootstrap_token: None,
            facts: "{}".to_owned(),
            manifest_token: None,
            last_check_in_at: Some(now),
            enrolled_at: None,
            unenrolled_at: None,
            created_at: now,
        }
    );
    // Authenticate binds an existing issued certificate to the device.
    assert_eq!(
        some(
            ok(d.apple_certificate_get(&t, &cert.id).await),
            "bound certificate"
        )
        .device_id,
        Some("apple-dev-1".to_owned())
    );
    assert_eq!(
        (
            ok(d.apple_device_get(&t, "apple-dev-1").await),
            ok(d.apple_device_get_by_udid(&t, "UDID-APPLE-1").await),
            ok(d.apple_device_get_by_certificate(&cert.id).await)
        ),
        (
            Some(first.clone()),
            Some(first.clone()),
            Some(first.clone())
        )
    );
    assert_eq!(
        (
            ok(d.apple_device_get(&t, "missing").await),
            ok(d.apple_device_get_by_udid(&t, "MISSING").await)
        ),
        (None, None)
    );

    let now2 = now.add_minutes(1);
    let enrolled = some(
        ok(d.apple_device_token_update(
            &t,
            "apple-dev-1",
            AppleTokenUpdateInput {
                unlock_token: Some(vec![9, 9, 9]),
                awaiting_configuration: Some(false),
                ..apple_token_update(
                    "com.apple.mgmt.External.topic",
                    vec![1, 2, 3, 4],
                    "magic-1",
                    now2,
                )
            },
        )
        .await),
        "token updated device",
    );
    assert_eq!(
        (
            enrolled.state,
            enrolled.enrolled_at,
            enrolled.last_check_in_at,
            enrolled.supervised
        ),
        (AppleDeviceState::Enrolled, Some(now2), Some(now2), None)
    );
    assert_eq!(
        (
            enrolled.topic.as_deref(),
            enrolled.push_token.clone(),
            enrolled.push_magic.as_deref(),
            enrolled.unlock_token.clone()
        ),
        (
            Some("com.apple.mgmt.External.topic"),
            Some(vec![1, 2, 3, 4]),
            Some("magic-1"),
            Some(vec![9, 9, 9])
        )
    );
    let now_supervised = now2.add_seconds(1);
    assert!(ok(d
        .apple_device_set_supervised(&t, "apple-dev-1", true, now_supervised)
        .await));
    let supervised = some(
        ok(d.apple_device_get(&t, "apple-dev-1").await),
        "supervised device",
    );
    assert_eq!(
        (supervised.supervised, supervised.last_check_in_at),
        (Some(true), Some(now_supervised))
    );
    assert!(ok(d
        .apple_device_set_supervised(&t, "apple-dev-1", false, now_supervised)
        .await));
    assert_eq!(
        some(
            ok(d.apple_device_get(&t, "apple-dev-1").await),
            "unsupervised device"
        )
        .supervised,
        Some(false)
    );
    assert!(!ok(d
        .apple_device_set_supervised(&t, "missing", true, now_supervised)
        .await));
    assert_eq!(
        ok(d.apple_device_token_update(
            &t,
            "missing",
            apple_token_update("topic", vec![1], "magic", now2)
        )
        .await),
        None
    );

    let second = ok(d
        .apple_device_authenticate(AppleAuthenticateInput {
            enrollment_id: Some("enroll-2".to_owned()),
            device_name: Some("Alice iPhone".to_owned()),
            model: Some("iPhone15,2".to_owned()),
            product_name: Some("iPhone".to_owned()),
            os_version: Some("18.0".to_owned()),
            serial_number: Some("SER-ABC".to_owned()),
            ..apple_auth(&t, "apple-dev-2", "UDID-APPLE-2", "cert-other", now2)
        })
        .await);
    assert_eq!(
        (second.id.as_str(), second.state),
        ("apple-dev-2", AppleDeviceState::Enrolling)
    );
    assert_eq!(ok(d.apple_device_count(&t).await), 2);

    let page1 = ok(d
        .apple_device_list(
            &t,
            AppleDeviceFilter {
                state: None,
                search: None,
                limit: 1,
                cursor: None,
            },
        )
        .await);
    assert_eq!(
        (
            page1.items.len(),
            page1.items[0].id.as_str(),
            page1.next_cursor.clone()
        ),
        (1, "apple-dev-1", Some("apple-dev-1".to_owned()))
    );
    let page2 = ok(d
        .apple_device_list(
            &t,
            AppleDeviceFilter {
                state: None,
                search: None,
                limit: 1,
                cursor: page1.next_cursor.clone(),
            },
        )
        .await);
    assert_eq!(
        (
            page2.items.len(),
            page2.items[0].id.as_str(),
            page2.next_cursor
        ),
        (1, "apple-dev-2", None)
    );
    for search in ["aLiCe", "ser-abc"] {
        let searched = ok(d
            .apple_device_list(
                &t,
                AppleDeviceFilter {
                    state: None,
                    search: Some(search.to_owned()),
                    limit: 10,
                    cursor: None,
                },
            )
            .await);
        assert_eq!(
            (searched.items.len(), searched.items[0].id.as_str()),
            (1, "apple-dev-2")
        );
    }
    let enrolling = ok(d
        .apple_device_list(
            &t,
            AppleDeviceFilter {
                state: Some(AppleDeviceState::Enrolling),
                search: None,
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert_eq!(
        (enrolling.items.len(), enrolling.items[0].id.as_str()),
        (1, "apple-dev-2")
    );
    let enrolled_list = ok(d
        .apple_device_list(
            &t,
            AppleDeviceFilter {
                state: Some(AppleDeviceState::Enrolled),
                search: None,
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert_eq!(
        (
            enrolled_list.items.len(),
            enrolled_list.items[0].id.as_str()
        ),
        (1, "apple-dev-1")
    );

    let now3 = now.add_minutes(3);
    assert!(ok(d
        .apple_device_set_bootstrap_token(&t, "apple-dev-1", Some(vec![7, 8]), now3)
        .await));
    let updated = some(
        ok(d.apple_device_get(&t, "apple-dev-1").await),
        "bootstrap device",
    );
    assert_eq!(
        (updated.bootstrap_token, updated.last_check_in_at),
        (Some(vec![7, 8]), Some(now3))
    );
    assert!(!ok(d
        .apple_device_set_bootstrap_token(&t, "missing", Some(vec![7]), now3)
        .await));
    assert!(ok(d
        .apple_device_set_bootstrap_token(&t, "apple-dev-1", None, now3)
        .await));
    assert_eq!(
        some(ok(d.apple_device_get(&t, "apple-dev-1").await), "device").bootstrap_token,
        None
    );

    let now4 = now.add_minutes(4);
    let manifest = sha("apple-manifest-1");
    assert!(ok(d
        .apple_device_set_facts(
            &t,
            "apple-dev-1",
            "{\"os\":\"18.1\"}",
            Some(&manifest),
            now4
        )
        .await));
    let updated = some(
        ok(d.apple_device_get(&t, "apple-dev-1").await),
        "facts device",
    );
    assert_eq!(
        (
            updated.facts.as_str(),
            updated.manifest_token.clone(),
            updated.last_check_in_at
        ),
        ("{\"os\":\"18.1\"}", Some(manifest), Some(now4))
    );
    assert!(!ok(d
        .apple_device_set_facts(&t, "missing", "{}", None, now4)
        .await));

    let now5 = now.add_minutes(5);
    let manifest2 = sha("apple-manifest-2");
    assert!(ok(d
        .apple_device_set_manifest(&t, "apple-dev-1", &manifest2, now5)
        .await));
    assert_eq!(
        some(ok(d.apple_device_get(&t, "apple-dev-1").await), "device").manifest_token,
        Some(manifest2.clone())
    );
    assert!(!ok(d
        .apple_device_set_manifest(&t, "missing", &manifest2, now5)
        .await));

    let now6 = now.add_minutes(6);
    assert!(ok(d.apple_device_touch(&t, "apple-dev-1", now6).await));
    assert_eq!(
        some(ok(d.apple_device_get(&t, "apple-dev-1").await), "device").last_check_in_at,
        Some(now6)
    );
    assert!(!ok(d.apple_device_touch(&t, "missing", now6).await));

    assert!(ok(d.apple_device_clear_push(&t, "apple-dev-1").await));
    let cleared = some(
        ok(d.apple_device_get(&t, "apple-dev-1").await),
        "cleared device",
    );
    assert_eq!(
        (
            cleared.topic,
            cleared.push_token,
            cleared.push_magic,
            cleared.unlock_token
        ),
        (None, None, None, Some(vec![9, 9, 9]))
    );
    assert!(!ok(d.apple_device_clear_push(&t, "missing").await));

    // State transitions and checkout.
    let now7 = now.add_minutes(7);
    let unenrolling = some(
        ok(
            d.apple_device_set_state(&t, "apple-dev-1", AppleDeviceState::Unenrolling, now7)
                .await,
        ),
        "unenrolling device",
    );
    assert_eq!(
        (unenrolling.state, unenrolling.unenrolled_at),
        (AppleDeviceState::Unenrolling, None)
    );
    let now8 = now.add_minutes(8);
    let unenrolled = some(
        ok(
            d.apple_device_set_state(&t, "apple-dev-1", AppleDeviceState::Unenrolled, now8)
                .await,
        ),
        "unenrolled device",
    );
    assert_eq!(
        (unenrolled.state, unenrolled.unenrolled_at),
        (AppleDeviceState::Unenrolled, Some(now8))
    );
    assert_eq!(
        ok(
            d.apple_device_set_state(&t, "missing", AppleDeviceState::Revoked, now8)
                .await
        ),
        None
    );

    let checked_out = some(
        ok(d.apple_device_checkout(&t, "apple-dev-2", now8).await),
        "checked out device",
    );
    assert_eq!(
        (
            checked_out.state,
            checked_out.unenrolled_at,
            checked_out.last_check_in_at,
            checked_out.topic
        ),
        (AppleDeviceState::Unenrolled, Some(now8), Some(now8), None)
    );
    assert_eq!(ok(d.apple_device_count(&t).await), 0);
    assert_eq!(ok(d.apple_device_checkout(&t, "missing", now8).await), None);

    // Re-authentication resets enrollment state but preserves id and created_at.
    let now9 = now.add_minutes(9);
    let reauthenticated = ok(d
        .apple_device_authenticate(AppleAuthenticateInput {
            enrollment_id: Some("enroll-1b".to_owned()),
            device_name: Some("Bob iPad 2".to_owned()),
            model: Some("iPad14,3".to_owned()),
            os_version: Some("18.2".to_owned()),
            serial_number: Some("SER-ONE".to_owned()),
            ..apple_auth(
                &t,
                "should-not-be-used",
                "UDID-APPLE-1",
                "cert-reenroll",
                now9,
            )
        })
        .await);
    assert_eq!(
        (
            reauthenticated.id.as_str(),
            reauthenticated.created_at,
            reauthenticated.state,
            reauthenticated.certificate_id.as_deref()
        ),
        (
            "apple-dev-1",
            now,
            AppleDeviceState::Enrolling,
            Some("cert-reenroll")
        )
    );
    assert_eq!(
        (
            reauthenticated.enrollment_id.as_deref(),
            reauthenticated.device_name.as_deref(),
            reauthenticated.os_version.as_deref()
        ),
        (Some("enroll-1b"), Some("Bob iPad 2"), Some("18.2"))
    );
    assert_eq!(
        (
            reauthenticated.model_identifier,
            reauthenticated.product_name,
            reauthenticated.facts.as_str()
        ),
        (None, None, "{}")
    );
    assert!(
        reauthenticated.manifest_token.is_none()
            && reauthenticated.topic.is_none()
            && reauthenticated.push_token.is_none()
            && reauthenticated.push_magic.is_none()
            && reauthenticated.unlock_token.is_none()
    );
    assert!(
        reauthenticated.bootstrap_token.is_none()
            && reauthenticated.enrolled_at.is_none()
            && reauthenticated.unenrolled_at.is_none()
    );
    assert_eq!(reauthenticated.last_check_in_at, Some(now9));
    assert_eq!(
        some(
            ok(
                d.apple_device_checkout(&t, "apple-dev-1", now.add_minutes(10))
                    .await
            ),
            "checked out first device"
        )
        .state,
        AppleDeviceState::Unenrolled
    );

    // User channels.
    let channel_time = now.add_minutes(20);
    let channel = ok(d
        .apple_user_channel_upsert(NewAppleUserChannel {
            enrollment_id: Some("enroll-1".to_owned()),
            user_short_name: Some("bob".to_owned()),
            user_long_name: Some("Bob iPad".to_owned()),
            topic: Some("com.apple.mgmt.User.topic".to_owned()),
            push_token: Some(vec![5, 6]),
            push_magic: Some("user-magic".to_owned()),
            ..apple_user_channel(&t, "apple-dev-1", "user-1", channel_time)
        })
        .await);
    assert_eq!(
        channel,
        AppleUserChannelRecord {
            tenant_id: t.clone(),
            device_id: "apple-dev-1".to_owned(),
            user_id: "user-1".to_owned(),
            enrollment_id: Some("enroll-1".to_owned()),
            user_short_name: Some("bob".to_owned()),
            user_long_name: Some("Bob iPad".to_owned()),
            topic: Some("com.apple.mgmt.User.topic".to_owned()),
            push_token: Some(vec![5, 6]),
            push_magic: Some("user-magic".to_owned()),
            configured: false,
            updated_at: channel_time,
            created_at: channel_time,
        }
    );

    let channel_time2 = channel_time.add_minutes(1);
    let updated_channel = ok(d
        .apple_user_channel_upsert(NewAppleUserChannel {
            enrollment_id: Some("enroll-1b".to_owned()),
            user_short_name: Some("bobby".to_owned()),
            user_long_name: Some("Bob iPad 2".to_owned()),
            topic: Some("com.apple.mgmt.User.topic2".to_owned()),
            push_token: Some(vec![5, 6, 7]),
            push_magic: Some("user-magic-2".to_owned()),
            configured: true,
            ..apple_user_channel(&t, "apple-dev-1", "user-1", channel_time2)
        })
        .await);
    assert_eq!(
        (
            updated_channel.created_at,
            updated_channel.updated_at,
            updated_channel.configured
        ),
        (channel_time, channel_time2, true)
    );
    assert_eq!(
        (
            updated_channel.enrollment_id.as_deref(),
            updated_channel.user_short_name.as_deref(),
            updated_channel.user_long_name.as_deref()
        ),
        (Some("enroll-1b"), Some("bobby"), Some("Bob iPad 2"))
    );
    assert_eq!(
        (
            updated_channel.topic.as_deref(),
            updated_channel.push_token.clone(),
            updated_channel.push_magic.as_deref()
        ),
        (
            Some("com.apple.mgmt.User.topic2"),
            Some(vec![5, 6, 7]),
            Some("user-magic-2")
        )
    );

    ok(d.apple_user_channel_upsert(NewAppleUserChannel {
        user_short_name: Some("alice".to_owned()),
        ..apple_user_channel(&t, "apple-dev-1", "user-2", channel_time2)
    })
    .await);
    let channels = ok(d.apple_user_channel_list(&t, "apple-dev-1").await);
    assert_eq!(
        (
            channels.len(),
            channels[0].user_id.as_str(),
            channels[1].user_id.as_str()
        ),
        (2, "user-1", "user-2")
    );
    assert_eq!(
        ok(d.apple_user_channel_get(&t, "apple-dev-1", "user-1").await),
        Some(updated_channel)
    );
    assert_eq!(
        ok(d.apple_user_channel_get(&t, "apple-dev-1", "missing").await),
        None
    );
    assert!(ok(d
        .apple_user_channel_clear_push(&t, "apple-dev-1", "user-1")
        .await));
    let cleared_channel = some(
        ok(d.apple_user_channel_get(&t, "apple-dev-1", "user-1").await),
        "cleared channel",
    );
    assert_eq!(
        (
            cleared_channel.topic,
            cleared_channel.push_token,
            cleared_channel.push_magic,
            cleared_channel.configured
        ),
        (None, None, None, true)
    );
    assert!(!ok(d
        .apple_user_channel_clear_push(&t, "apple-dev-1", "missing")
        .await));
}

async fn test_apple_enrollment_scep(d: &dyn Depot) {
    let t = create_test_tenant(d, "Apple Enrollment").await;
    let now = timestamp("2026-03-02T00:00:00Z");
    let token_sha256 = unique_bytes();
    let enrollment = ok(d
        .apple_enrollment_create(apple_enrollment(
            &t,
            "apple-enrollment-1",
            token_sha256,
            now.add_days(7),
            Some(25),
            now,
        ))
        .await);
    assert_eq!(
        enrollment,
        AppleEnrollmentRecord {
            id: "apple-enrollment-1".to_owned(),
            tenant_id: t.clone(),
            token_sha256: token_sha256.to_vec(),
            expires_at: now.add_days(7),
            max_devices: Some(25),
            created_at: now,
        }
    );
    assert_eq!(
        ok(d.apple_enrollment_get_by_token(&token_sha256).await),
        Some(enrollment)
    );
    assert_eq!(
        ok(d.apple_enrollment_get_by_token(&unique_bytes()).await),
        None
    );
    assert!(ok(d
        .apple_enrollment_delete(&t, "apple-enrollment-1")
        .await));
    assert!(!ok(d
        .apple_enrollment_delete(&t, "apple-enrollment-1")
        .await));
    assert_eq!(
        ok(d.apple_enrollment_get_by_token(&token_sha256).await),
        None
    );

    let challenge = unique_bytes();
    let expires_at = now.add_minutes(10);
    ok(d.apple_scep_challenge_create(apple_scep(
        &t,
        challenge,
        "apple-enrollment-1",
        expires_at,
        now,
    ))
    .await);
    let consumed = some(
        ok(d.apple_scep_challenge_consume(&challenge, now).await),
        "consumed SCEP challenge",
    );
    assert_eq!(
        consumed,
        AppleScepChallengeRecord {
            challenge_sha256: challenge.to_vec(),
            tenant_id: t.clone(),
            enrollment_id: "apple-enrollment-1".to_owned(),
            expires_at,
            consumed_at: Some(now),
            created_at: now,
        }
    );
    assert_eq!(
        ok(
            d.apple_scep_challenge_consume(&challenge, now.add_seconds(1))
                .await
        ),
        None
    );

    let expired = unique_bytes();
    ok(d.apple_scep_challenge_create(apple_scep(
        &t,
        expired,
        "apple-enrollment-1",
        now.add_minutes(-1),
        now.add_minutes(-2),
    ))
    .await);
    assert_eq!(
        ok(d.apple_scep_challenge_consume(&expired, now).await),
        None
    );
    assert_eq!(
        ok(d.apple_scep_challenge_consume(&unique_bytes(), now).await),
        None
    );
}

async fn test_apple_ca_certs(d: &dyn Depot) {
    let t = create_test_tenant(d, "Apple CA").await;
    let now = timestamp("2026-03-03T00:00:00Z");
    assert_eq!(ok(d.apple_ca_current(&t).await), None);
    assert!(ok(d.apple_ca_history(&t).await).is_empty());

    let first = ok(d
        .apple_ca_add(apple_ca(
            &t,
            "issuer-1",
            1,
            "-----BEGIN CERTIFICATE-----\nca1\n-----END CERTIFICATE-----",
            "apple-ca-key-1",
            now,
            now.add_days(365),
        ))
        .await);
    assert_eq!(
        (first.generation, first.is_current, first.retired_at),
        (1, true, None)
    );
    assert_eq!(ok(d.apple_ca_current(&t).await), Some(first));

    let now2 = now.add_days(30);
    let second = ok(d
        .apple_ca_add(apple_ca(
            &t,
            "issuer-2",
            2,
            "-----BEGIN CERTIFICATE-----\nca2\n-----END CERTIFICATE-----",
            "apple-ca-key-2",
            now2,
            now2.add_days(365),
        ))
        .await);
    assert_eq!(
        (second.generation, second.is_current, second.retired_at),
        (2, true, None)
    );
    assert_eq!(ok(d.apple_ca_current(&t).await), Some(second.clone()));
    let history = ok(d.apple_ca_history(&t).await);
    assert_eq!(
        (
            history.len(),
            history[0].clone(),
            history[1].generation,
            history[1].is_current,
            history[1].retired_at
        ),
        (2, second, 1, false, Some(now2))
    );

    let serial = format!("apple-cert-serial-{}", TenantId::generate());
    let certificate = ok(d
        .apple_certificate_create(NewAppleIssuedCertificate {
            id: "apple-cert-1".to_owned(),
            tenant_id: t.clone(),
            device_id: None,
            serial: serial.clone(),
            issuer_id: "issuer-2".to_owned(),
            certificate_chain_pem: "-----BEGIN CERTIFICATE-----\ndev\n-----END CERTIFICATE-----"
                .to_owned(),
            issued_at: now2,
            expires_at: now2.add_days(90),
        })
        .await);
    assert_eq!(
        (&certificate.device_id, &certificate.revoked_at),
        (&None, &None)
    );
    assert_eq!(
        ok(d.apple_certificate_find_by_serial(&serial).await),
        Some(certificate.clone())
    );
    assert_eq!(
        ok(d.apple_certificate_find_by_serial("missing-serial").await),
        None
    );
    assert_eq!(
        ok(d.apple_certificate_get(&t, "apple-cert-1").await),
        Some(certificate)
    );
    assert_eq!(ok(d.apple_certificate_get(&t, "missing").await), None);
    assert!(ok(d
        .apple_certificate_bind_device(&t, "apple-cert-1", "apple-device-a")
        .await));
    assert_eq!(
        some(
            ok(d.apple_certificate_get(&t, "apple-cert-1").await),
            "bound certificate"
        )
        .device_id,
        Some("apple-device-a".to_owned())
    );
    assert!(!ok(d
        .apple_certificate_bind_device(&t, "missing", "apple-device-a")
        .await));

    let now3 = now2.add_days(1);
    assert_eq!(
        ok(
            d.apple_certificate_revoke_for_device(&t, "apple-device-a", now3)
                .await
        ),
        1
    );
    assert_eq!(
        ok(
            d.apple_certificate_revoke_for_device(&t, "apple-device-a", now3)
                .await
        ),
        0
    );
    assert_eq!(
        some(
            ok(d.apple_certificate_get(&t, "apple-cert-1").await),
            "revoked certificate"
        )
        .revoked_at,
        Some(now3)
    );
    assert_eq!(
        ok(
            d.apple_certificate_revoke_for_device(&t, "other-device", now3)
                .await
        ),
        0
    );
}

async fn test_apple_commands(d: &dyn Depot) {
    let t = create_test_tenant(d, "Apple Commands").await;
    let now = timestamp("2026-03-04T00:00:00Z");
    let did = "apple-device-commands";

    let first = ok(d
        .apple_command_queue(apple_command(
            &t,
            did.to_owned(),
            "apple-cmd-1",
            "InstalledApplicationList",
            now,
        ))
        .await);
    assert_eq!(
        (
            first.state.as_str(),
            &first.delivered_at,
            &first.acknowledged_at,
            &first.result
        ),
        ("queued", &None, &None, &None)
    );
    let user_command = ok(d
        .apple_command_queue(NewAppleCommand {
            id: "apple-cmd-user".to_owned(),
            tenant_id: t.clone(),
            device_id: did.to_owned(),
            user_id: Some("user-1".to_owned()),
            command_type: "UserList".to_owned(),
            payload: "{}".to_owned(),
            created_at: now.add_seconds(-1),
        })
        .await);
    assert_eq!(user_command.user_id.as_deref(), Some("user-1"));
    let second = ok(d
        .apple_command_queue(NewAppleCommand {
            id: "apple-cmd-2".to_owned(),
            tenant_id: t.clone(),
            device_id: did.to_owned(),
            user_id: None,
            command_type: "DeviceInformation".to_owned(),
            payload: "{\"queries\":[]}".to_owned(),
            created_at: now.add_seconds(1),
        })
        .await);
    assert_eq!(second.id, "apple-cmd-2");

    let now2 = now.add_minutes(1);
    let delivered = some(
        ok(d.apple_command_next(&t, did, now2).await),
        "first delivered command",
    );
    assert_eq!(
        (
            delivered.id.as_str(),
            delivered.state.as_str(),
            delivered.delivered_at,
            delivered.acknowledged_at
        ),
        ("apple-cmd-1", "delivered", Some(now2), None)
    );
    assert_eq!(
        ok(d.apple_command_next(&t, did, now2).await).map(|c| c.id),
        Some("apple-cmd-2".to_owned())
    );
    assert_eq!(ok(d.apple_command_next(&t, did, now2).await), None);

    let now3 = now.add_minutes(2);
    assert!(ok(d
        .apple_command_complete(
            &t,
            "apple-cmd-1",
            "acknowledged",
            Some("{\"ok\":true}"),
            now3
        )
        .await));
    assert!(!ok(d
        .apple_command_complete(
            &t,
            "apple-cmd-1",
            "acknowledged",
            Some("{\"ok\":true}"),
            now3
        )
        .await));
    assert!(!ok(d
        .apple_command_complete(&t, "missing", "acknowledged", None, now3)
        .await));

    let listed = ok(d.apple_command_list(&t, did).await);
    assert_eq!(
        listed.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        vec!["apple-cmd-user", "apple-cmd-1", "apple-cmd-2"]
    );
    assert_eq!(
        (
            listed[1].state.as_str(),
            listed[1].acknowledged_at,
            listed[1].result.as_deref(),
            listed[2].state.as_str()
        ),
        (
            "acknowledged",
            Some(now3),
            Some("{\"ok\":true}"),
            "delivered"
        )
    );
}

async fn test_apple_command_not_now(d: &dyn Depot) {
    let t = create_test_tenant(d, "Apple Command NotNow").await;
    let a = Actor::Account {
        email: email("notnow-actor"),
    };
    let now = Timestamp::now();
    let dev = ok(d
        .apple_device_authenticate(apple_auth(
            &t,
            "apple-notnow-device",
            "UDID-NOTNOW",
            "cert-notnow",
            now,
        ))
        .await);
    create_apple_action(d, &t, "act-apple-notnow", &dev.id, "restart", now, &a).await;
    ok(d.apple_command_queue(apple_command(
        &t,
        dev.id.clone(),
        "act-apple-notnow",
        "restart",
        now,
    ))
    .await);

    let delivered = some(
        ok(d.apple_command_next(&t, &dev.id, now.add_seconds(1)).await),
        "initial delivery",
    );
    assert_eq!(delivered.state, "delivered");
    assert!(ok(d
        .apple_command_complete(
            &t,
            "act-apple-notnow",
            "NotNow",
            Some("[]"),
            now.add_seconds(2)
        )
        .await));

    let command = some(
        ok(d.apple_command_list(&t, &dev.id).await)
            .into_iter()
            .find(|c| c.id == "act-apple-notnow"),
        "NotNow command",
    );
    assert_eq!(
        (
            command.state.as_str(),
            command.acknowledged_at,
            command.result
        ),
        ("queued", None, None)
    );
    let action = get_action(d, &t, &dev.id, "act-apple-notnow").await;
    assert_eq!(
        (
            action.delivered_at,
            action.acknowledged_at,
            action.completed_at,
            action.failed_at,
            action.error
        ),
        (Some(now.add_seconds(1)), None, None, None, None)
    );

    let redelivered = some(
        ok(d.apple_command_next(&t, &dev.id, now.add_seconds(3)).await),
        "redelivered command",
    );
    assert_eq!(
        (
            redelivered.id.as_str(),
            redelivered.state.as_str(),
            redelivered.delivered_at
        ),
        ("act-apple-notnow", "delivered", Some(now.add_seconds(3)))
    );
    assert!(ok(d
        .apple_command_complete(
            &t,
            "act-apple-notnow",
            "Acknowledged",
            Some("{}"),
            now.add_seconds(4)
        )
        .await));
    let completed_action = get_action(d, &t, &dev.id, "act-apple-notnow").await;
    assert_eq!(
        (
            completed_action.acknowledged_at,
            completed_action.completed_at,
            completed_action.failed_at
        ),
        (Some(now.add_seconds(4)), Some(now.add_seconds(4)), None)
    );
}

async fn test_apple_apns_requests(d: &dyn Depot) {
    let t = create_test_tenant(d, "Apple APNs").await;
    let now = timestamp("2026-03-05T00:00:00Z");
    let creator = account(&email("apple-apns-creator"));
    let created = ok(d
        .apple_apns_request_create(NewAppleApnsRequest {
            csr_der: Some(vec![0x30, 0x82, 0x01]),
            link_id: Some("link-1".to_owned()),
            poll_token: Some("poll-1".to_owned()),
            verification_url: Some("https://example.test/verify".to_owned()),
            ..apple_apns(
                &t,
                "apple-apns-1",
                "apple-id-1",
                "encrypted-key",
                &creator,
                now,
            )
        })
        .await);
    assert_eq!(
        (
            created.state.as_str(),
            &created.created_by,
            &created.imported_by
        ),
        ("pending", &creator, &None)
    );
    assert_eq!(
        ok(d.apple_apns_request_get(&t, "apple-apns-1").await),
        Some(created)
    );
    assert_eq!(ok(d.apple_apns_request_get(&t, "missing").await), None);
    assert_eq!(
        ok(
            d.apple_apns_request_get(&TenantId::generate(), "apple-apns-1")
                .await
        ),
        None
    );

    // A certificate imported with its own key has no signing-service fields.
    let now2 = now.add_minutes(1);
    let without_link = ok(d
        .apple_apns_request_create(apple_apns(
            &t,
            "apple-apns-2",
            "apple-id-2",
            "encrypted-key-2",
            &creator,
            now2,
        ))
        .await);
    assert_eq!(
        ok(d.apple_apns_request_get(&t, "apple-apns-2").await),
        Some(without_link)
    );
    let listed = ok(d.apple_apns_request_list(&t).await);
    assert_eq!(
        listed.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        vec!["apple-apns-2", "apple-apns-1"]
    );

    let now3 = now.add_minutes(2);
    let plist = vec![0x3c, 0x70, 0x6c, 0x69, 0x73, 0x74, 0x2f, 0x3e];
    assert!(ok(d
        .apple_apns_request_set_state(&t, "apple-apns-1", "signed", Some(&plist), now3)
        .await));
    assert!(!ok(d
        .apple_apns_request_set_state(&t, "missing", "denied", None, now3)
        .await));
    let updated = some(
        ok(d.apple_apns_request_get(&t, "apple-apns-1").await),
        "signed APNs request",
    );
    assert_eq!(
        (
            updated.state.as_str(),
            updated.plist.as_deref(),
            updated.updated_at
        ),
        ("signed", Some(plist.as_slice()), now3)
    );

    let now4 = now.add_minutes(3);
    let importer = account(&email("apple-apns-importer"));
    let import = AppleApnsImport {
        certificate_pem: "-----BEGIN CERTIFICATE-----".to_owned(),
        topic: "com.apple.mgmt.External.topic".to_owned(),
        fingerprint: "fingerprint-1".to_owned(),
        not_before: now4.add_days(-1),
        not_after: now4.add_days(364),
        imported_by: importer.clone(),
        imported_at: now4,
    };
    assert!(ok(d
        .apple_apns_request_complete(&t, "apple-apns-1", import.clone())
        .await));
    assert!(!ok(d
        .apple_apns_request_complete(&t, "missing", import.clone())
        .await));
    let completed = some(
        ok(d.apple_apns_request_get(&t, "apple-apns-1").await),
        "completed APNs request",
    );
    assert_eq!(
        (
            completed.state.as_str(),
            completed.certificate_pem.as_ref(),
            completed.topic.as_ref(),
            completed.fingerprint.as_ref()
        ),
        (
            "imported",
            Some(&import.certificate_pem),
            Some(&import.topic),
            Some(&import.fingerprint)
        )
    );
    assert_eq!(
        (
            completed.not_before,
            completed.not_after,
            completed.imported_by.as_ref(),
            completed.completed_at,
            completed.updated_at
        ),
        (
            Some(import.not_before),
            Some(import.not_after),
            Some(&importer),
            Some(now4),
            now4
        )
    );
}

async fn test_apple_purge(d: &dyn Depot) {
    let o = email("apple-purge-owner");
    let t = TenantId::generate();
    let now = Timestamp::now();
    ok(
        d.tenant_create(tenant_new(t.clone(), "Apple Purge", now), &o)
            .await,
    );

    let token_sha256 = unique_bytes();
    let challenge = unique_bytes();
    let certificate = ok(d
        .apple_certificate_create(NewAppleIssuedCertificate {
            id: "apple-purge-cert".to_owned(),
            tenant_id: t.clone(),
            device_id: None,
            serial: format!("apple-purge-serial-{}", TenantId::generate()),
            issuer_id: "apple-purge-issuer".to_owned(),
            certificate_chain_pem: "chain".to_owned(),
            issued_at: now,
            expires_at: now.add_days(30),
        })
        .await);
    ok(d.apple_device_authenticate(AppleAuthenticateInput {
        enrollment_id: Some("apple-purge-enrollment".to_owned()),
        device_name: Some("Purge Device".to_owned()),
        ..apple_auth(
            &t,
            "apple-purge-device",
            "apple-purge-udid",
            certificate.id.clone(),
            now,
        )
    })
    .await);
    ok(d.apple_user_channel_upsert(NewAppleUserChannel {
        enrollment_id: Some("apple-purge-enrollment".to_owned()),
        user_short_name: Some("purge".to_owned()),
        topic: Some("topic".to_owned()),
        push_token: Some(vec![1]),
        push_magic: Some("magic".to_owned()),
        configured: true,
        ..apple_user_channel(&t, "apple-purge-device", "apple-purge-user", now)
    })
    .await);
    ok(d.apple_enrollment_create(apple_enrollment(
        &t,
        "apple-purge-enrollment",
        token_sha256,
        now.add_days(7),
        None,
        now,
    ))
    .await);
    ok(d.apple_scep_challenge_create(apple_scep(
        &t,
        challenge,
        "apple-purge-enrollment",
        now.add_minutes(10),
        now,
    ))
    .await);
    ok(d.apple_ca_add(apple_ca(
        &t,
        "apple-purge-ca",
        1,
        "ca-pem",
        "ca-key",
        now,
        now.add_days(365),
    ))
    .await);
    ok(d.apple_command_queue(apple_command(
        &t,
        "apple-purge-device",
        "apple-purge-command",
        "DeviceInformation",
        now,
    ))
    .await);
    ok(d.apple_apns_request_create(apple_apns(
        &t,
        "apple-purge-apns",
        "apple-id",
        "encrypted",
        &account(&o),
        now,
    ))
    .await);

    assert!(matches!(
        ok(d.tenant_delete(&t, &o).await),
        TenantDelete::Deleted(_)
    ));
    let future = Timestamp::now().add_days(31);
    assert!(ok(d.tenant_claim_purge(future, 10_000).await).contains(&t));
    assert!(ok(d.tenant_purge_finish(&t).await));

    assert_eq!(
        (
            ok(d.apple_device_get(&t, "apple-purge-device").await),
            ok(d.apple_device_get_by_udid(&t, "apple-purge-udid").await)
        ),
        (None, None)
    );
    let listed = ok(d
        .apple_device_list(
            &t,
            AppleDeviceFilter {
                state: None,
                search: None,
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert_eq!(
        (listed.items.len(), ok(d.apple_device_count(&t).await)),
        (0, 0)
    );
    assert!(ok(d.apple_user_channel_list(&t, "apple-purge-device").await).is_empty());
    assert_eq!(
        ok(d.apple_enrollment_get_by_token(&token_sha256).await),
        None
    );
    assert_eq!(
        ok(d.apple_scep_challenge_consume(&challenge, now).await),
        None
    );
    assert_eq!(
        (
            ok(d.apple_ca_current(&t).await),
            ok(d.apple_ca_history(&t).await)
        ),
        (None, Vec::new())
    );
    assert_eq!(ok(d.apple_certificate_get(&t, &certificate.id).await), None);
    assert!(ok(d.apple_command_list(&t, "apple-purge-device").await).is_empty());
    assert!(ok(d.apple_apns_request_list(&t).await).is_empty());
}
