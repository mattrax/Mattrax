//! Shared conformance suite for every `Depot` backend.
//!
//! SQLite runs this in memory and MySQL runs it when `MATTRAX_TEST_MYSQL_URL`
//! is configured. Each case creates fresh unique identifiers so the suite can
//! be run repeatedly against the same database.
mod concurrency;
use crate::DevicePlatform::{Android, Apple};
use crate::apple::{
    AppleApnsImport, AppleAuthenticateInput, AppleDeviceFilter, AppleDeviceState,
    AppleTokenUpdateInput, NewAppleApnsRequest, NewAppleCa, NewAppleCommand, NewAppleEnrollment,
    NewAppleIssuedCertificate, NewAppleScepChallenge, NewAppleUserChannel,
};
use crate::*;
use crate::{
    Caller, CertificateKind, CertificateLookup, CertificatePending, DeploymentCreate, Depot,
    DeviceActionCancelOutcome, DeviceActionCreateOutcome, DeviceFilter, DevicePlatform,
    DeviceRecord, DeviceState, DeviceSyncUpdate, EnrollmentCompleteOutcome, EnrollmentCompletion,
    IssuedCertificateRecord, NewDeployment, NewDeviceAction, NewEnrollmentSession,
    NewEnrollmentToken, NewIssuedCertificate, NewLogin, NewSession, NewTenant, NextSessionTokens,
    Page, RefreshProof, TenantCreate, TenantDelete,
};
use AppleDeviceState::{
    Enrolled as AED, Enrolling as AE, Revoked as AR, Unenrolled as AUN, Unenrolling as AU,
};
use CommandOutcome::{Completed as CC, Failed as CF, Received as CR, Unsupported as CU};
use DeviceState::{
    Enrolled as DE, UnenrollUnconfirmed as DUC, Unenrolled as DU, Unenrolling as DUN,
};
use ManagementMode::{DeviceOwner as DO, WorkProfile as WP};
use WakeReason::{CommandQueued as CQ, DesiredStateChanged as DSC};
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
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
fn ok<T, E: fmt::Debug>(result: Result<T, E>) -> T {
    result.unwrap_or_else(|error| panic!("depot call failed: {error:?}"))
}

fn some<T>(value: Option<T>, what: &str) -> T {
    value.unwrap_or_else(|| panic!("expected Some: {what}"))
}

#[track_caller]
fn need<T, E: fmt::Debug>(result: Result<Option<T>, E>) -> T {
    match ok(result) {
        Some(value) => value,
        None => panic!("expected Some value from depot call"),
    }
}

fn tid() -> TenantId {
    TenantId::generate()
}
fn dev_id() -> DeviceId {
    DeviceId::generate()
}
fn sid() -> SessionId {
    SessionId::generate()
}
fn tok_id() -> TokenId {
    TokenId::generate()
}
fn esid() -> EnrollmentSessionId {
    EnrollmentSessionId::generate()
}
fn cid() -> CertificateId {
    CertificateId::generate()
}
fn ts() -> Timestamp {
    Timestamp::now()
}

fn email(tag: &str) -> Email {
    let unique = tid();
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
        kid: "01234567".into(),
        nonce: "test-nonce".into(),
        ciphertext: ciphertext.to_owned(),
    }
}

fn account(email: &Email) -> Actor {
    Actor::Account {
        email: email.clone(),
    }
}

fn tn(id: TenantId, name: impl AsRef<str>, created_at: Timestamp) -> NewTenant {
    NewTenant {
        id,
        name: name.as_ref().to_owned(),
        created_at,
    }
}

fn dn(config: &str, accounts: &[Email]) -> NewDeployment {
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

fn su(t: &TenantId, dev: &DeviceId, now: Timestamp) -> DeviceSyncUpdate {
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

async fn cact(
    d: &dyn Depot,
    platform: DevicePlatform,
    t: &TenantId,
    id: &str,
    dev: &str,
    action: &str,
    at: Timestamp,
    a: &Actor,
) -> DeviceActionRecord {
    let input = ar(t, id, dev, platform, action, at, a);
    match ok(d.device_action_create(input).await) {
        DeviceActionCreateOutcome::Created(record) => record,
        other => panic!("unexpected create outcome: {other:?}"),
    }
}

async fn caa(
    d: &dyn Depot,
    t: &TenantId,
    id: &str,
    dev: &str,
    action: &str,
    at: Timestamp,
    a: &Actor,
) -> DeviceActionRecord {
    cact(d, Android, t, id, dev, action, at, a).await
}

async fn cap(
    d: &dyn Depot,
    t: &TenantId,
    id: &str,
    dev: &str,
    action: &str,
    at: Timestamp,
    a: &Actor,
) -> DeviceActionRecord {
    cact(d, Apple, t, id, dev, action, at, a).await
}

async fn gact(d: &dyn Depot, t: &TenantId, dev: &str, id: &str) -> DeviceActionRecord {
    some(ok(d.device_action_get(t, dev, id).await), "device action")
}

async fn token_auth(d: &dyn Depot, id: &TokenId, secret: &[u8; 32]) -> Caller {
    need(d.token_authenticate(id, secret).await)
}

fn aauth(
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

fn atok(topic: &str, token: Vec<u8>, push_magic: &str, now: Timestamp) -> AppleTokenUpdateInput {
    AppleTokenUpdateInput {
        topic: topic.to_owned(),
        token,
        push_magic: push_magic.to_owned(),
        unlock_token: None,
        awaiting_configuration: None,
        now,
    }
}

fn acmd(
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
        payload: "{}".into(),
        created_at,
    }
}

fn aenr(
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

fn ascep(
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

fn aca(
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

fn apns(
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

fn achan(t: &TenantId, did: &str, user_id: &str, now: Timestamp) -> NewAppleUserChannel {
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

fn esess(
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
        pkce_challenge: "challenge".into(),
        state: "state".into(),
        token_sha256: None,
        email: None,
        expires_at: now.add_minutes(10),
        created_at: now,
    }
}

fn etok(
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

fn ar(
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
        parameters: "{}".into(),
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

fn tsp(value: &str) -> Timestamp {
    Timestamp::parse(value).unwrap_or_else(|error| panic!("invalid test tsp: {error}"))
}

fn osess(address: &Email, session_id: SessionId, now: Timestamp) -> NewSession {
    NewSession {
        email: address.clone(),
        kind: SessionKind::OAuth,
        principal: SessionPrincipal::Account,
        client_id: "mttx-cli".into(),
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

fn rproof(id: TokenId, secret: [u8; 32], now: Timestamp) -> RefreshProof {
    RefreshProof {
        refresh_id: id,
        secret_sha256: secret,
        now,
    }
}

async fn clog(
    d: &dyn Depot,
    address: Email,
    code: [u8; 32],
    created_at: Timestamp,
    expires_at: Timestamp,
) -> LoginId {
    let id = LoginId::generate();
    ok(d.login_create(NewLogin {
        id: id.clone(),
        email: address,
        code_hmac: code,
        created_at,
        expires_at,
    })
    .await);
    id
}

async fn test_tenants(d: &dyn Depot) {
    let (o, other) = (email("tenant-owner"), email("tenant-other"));
    let (id, created_at) = (tid(), tsp("2026-01-02T03:04:05Z"));
    let t = match ok(d
        .tenant_create(tn(id.clone(), "Acme", created_at), &o)
        .await)
    {
        TenantCreate::Created { tenant } => tenant,
        TenantCreate::EmailLimitReached { max } => panic!("unexpected limit: {max}"),
    };
    assert_eq!((&t.id, t.name.as_str()), (&id, "Acme"));
    assert_eq!(t.created_at, created_at);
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
    let id = tid();
    ok(d.tenant_create(tn(id.clone(), "Active List", ts()), &o)
        .await);
    assert!(ok(d.tenant_list_active().await).iter().any(|t| t.id == id));
    ok(d.tenant_delete(&id, &o).await);
    assert!(!ok(d.tenant_list_active().await).iter().any(|t| t.id == id));
}

async fn test_tenant_lifecycle(d: &dyn Depot) {
    use crate::{TenantDelete as TD, TenantRestore as TS};
    let (o, other) = (email("lifecycle-owner"), email("lifecycle-other"));
    let (id, now) = (tid(), ts());
    ok(d.tenant_create(tn(id.clone(), "Lifecycle", now), &o).await);
    assert!(ok(d.tenant_delete(&id, &other).await) == TD::NotFound);
    let deleted = match ok(d.tenant_delete(&id, &o).await) {
        TD::Deleted(t) => t,
        TD::NotFound => panic!("tenant should have been deleted"),
    };
    let at = some(deleted.deleted_at, "deleted_at");
    let restore_by = Some(at.add_days(30));
    assert!(deleted.id == id && deleted.restore_by == restore_by);
    assert_eq!(ok(d.tenant_get(&id).await), None);
    assert_eq!(ok(d.tenant_get_for(&o, &id).await), None);
    assert!(ok(d.tenant_list_for(&o, false).await).is_empty());
    let w = ok(d.tenant_list_for(&o, true).await);
    assert_eq!(w.len(), 1);
    assert!(w[0].id == id && w[0].deleted_at == Some(at) && w[0].restore_by == restore_by);
    assert!(ok(d.tenant_delete(&id, &o).await) == TD::NotFound);
    assert!(ok(d.tenant_restore(&id, &other).await) == TS::NotFound);
    let restored = match ok(d.tenant_restore(&id, &o).await) {
        TS::Restored(t) => t,
        other => panic!("unexpected restore outcome: {other:?}"),
    };
    assert!(restored.deleted_at.is_none() && restored.restore_by.is_none());
    assert_eq!(ok(d.tenant_get(&id).await), Some(restored.clone()));
    assert_eq!(ok(d.tenant_get_for(&o, &id).await), Some(restored));
    assert!(ok(d.tenant_restore(&id, &o).await) == TS::NotDeleted);
    // Purge: a claimed purge blocks restore, finishes once, and hides the tenant.
    let purged = match ok(d.tenant_delete(&id, &o).await) {
        TD::Deleted(t) => t,
        TD::NotFound => panic!("tenant should have been deleted again"),
    };
    assert!(purged.deleted_at.is_some());
    let future = ts().add_days(31);
    assert!(ok(d.tenant_claim_purge(future, 10_000).await).contains(&id));
    assert_eq!(ok(d.tenant_restore(&id, &o).await), TS::Expired);
    assert!(!ok(d.tenant_claim_purge(future, 10_000).await).contains(&id));
    assert!((ok(d.tenant_purge_finish(&id).await)) && (!ok(d.tenant_purge_finish(&id).await)));
    assert_eq!(ok(d.tenant_get(&id).await), None);
    assert_eq!(ok(d.tenant_get_for(&o, &id).await), None);
    assert_eq!(ok(d.tenant_restore(&id, &o).await), TS::NotFound);
    let l = ok(d.tenant_list_for(&o, true).await);
    assert!(l.iter().all(|t| t.id != id));
}

async fn test_tenant_email_limit(d: &dyn Depot) {
    let (o, now) = (email("limit-owner"), ts());
    let mut ids = Vec::new();
    for index in 0..5 {
        let id = tid();
        let r = ok(d
            .tenant_create(tn(id.clone(), format!("Limit {index}"), now), &o)
            .await);
        assert!(matches!(r, TenantCreate::Created { .. }));
        ids.push(id);
    }
    let r = ok(d.tenant_create(tn(tid(), "Limit 5", now), &o).await);
    assert_eq!(r, TenantCreate::EmailLimitReached { max: 5 });
    // A deleted tenant does not count against the active tenant limit.
    assert!(matches!(
        ok(d.tenant_delete(&ids[0], &o).await),
        TenantDelete::Deleted(_)
    ));
    let r = ok(d.tenant_create(tn(tid(), "Limit 6", now), &o).await);
    assert!(matches!(r, TenantCreate::Created { .. }));
    assert_eq!(ok(d.tenant_list_for(&o, false).await).len(), 5);
    assert_eq!(ok(d.tenant_list_for(&o, true).await).len(), 6);
}

async fn test_login(d: &dyn Depot) {
    use crate::LoginVerify as LV;
    let (now, address) = (ts(), email("login"));
    let id = clog(d, address.clone(), [1; 32], now, now.add_minutes(10)).await;
    assert!(ok(d.login_verify(&id, &[2; 32]).await) == LV::WrongCode { attempts_left: 4 });
    assert!(ok(d.login_verify(&id, &[1; 32]).await) == LV::Verified { email: address });
    assert_eq!(ok(d.login_verify(&id, &[1; 32]).await), LV::Gone);
    // Five wrong codes consume the login.
    let attempts_id = clog(
        d,
        email("login-attempts"),
        [3; 32],
        now,
        now.add_minutes(10),
    )
    .await;
    for expected in [4u8, 3, 2, 1, 0] {
        let r = ok(d.login_verify(&attempts_id, &[4; 32]).await);
        assert!(
            r == LV::WrongCode {
                attempts_left: expected
            }
        );
    }
    assert!(ok(d.login_verify(&attempts_id, &[3; 32]).await) == LV::Gone);
    // Expired and unknown logins are both Gone.
    let expired = clog(
        d,
        email("login-expired"),
        [5; 32],
        now.add_minutes(-11),
        now.add_minutes(-1),
    )
    .await;
    for id in [expired, LoginId::generate()] {
        assert!(ok(d.login_verify(&id, &[5; 32]).await) == LV::Gone);
    }
}

async fn test_sessions(d: &dyn Depot) {
    use crate::SessionRefresh as SR;
    let (now, address) = (ts(), email("session"));
    let (session_id, refresh_id, access_id) = (sid(), tok_id(), tok_id());
    let (refresh_secret, access_secret) = ([10u8; 32], [11u8; 32]);
    let session_expires = now.add_days(30);
    ok(d.session_create(NewSession {
        refresh_id: Some(refresh_id.clone()),
        refresh_secret_sha256: Some(refresh_secret),
        access_id: Some(access_id.clone()),
        access_secret_sha256: Some(access_secret),
        ..osess(&address, session_id.clone(), now)
    })
    .await);
    let refresh = |p: RefreshProof, n: NextSessionTokens| d.session_refresh(p, n);
    assert_eq!(need(d.token_get(&access_id).await).id, access_id);
    let caller = Caller {
        email: address.clone(),
        session: session_id.clone(),
        scopes: Vec::new(),
    };
    assert!(token_auth(d, &access_id, &access_secret).await == caller);
    assert_eq!(ok(d.token_authenticate(&access_id, &[99; 32]).await), None);
    let refresh_time = now.add_seconds(1);
    let make_next = |now: Timestamp| NextSessionTokens {
        next_refresh_id: tok_id(),
        next_refresh_secret_sha256: ubytes(),
        next_refresh_expires_at: session_expires,
        next_access_id: tok_id(),
        next_access_secret_sha256: ubytes(),
        next_access_expires_at: now.add_minutes(15),
        now,
    };
    let next = make_next(refresh_time);
    let proof = rproof(refresh_id.clone(), refresh_secret, refresh_time);
    let r = ok(refresh(proof.clone(), next.clone()).await);
    let e = SR::Rotated {
        email: address.clone(),
        session_id: session_id.clone(),
    };
    assert_eq!(r, e);
    let (nid, nsec) = (&next.next_access_id, &next.next_access_secret_sha256);
    assert_eq!(token_auth(d, nid, nsec).await, caller);
    // Reusing the old refresh token revokes the whole session.
    let dummy_next = make_next(refresh_time);
    assert!(ok(refresh(proof, dummy_next.clone()).await) == SR::Reused);
    assert_eq!(ok(d.token_authenticate(nid, nsec).await), None);
    assert!(ok(d.token_authenticate(&access_id, &access_secret).await) == None);
    let reused_proof = rproof(
        next.next_refresh_id.clone(),
        next.next_refresh_secret_sha256,
        refresh_time,
    );
    assert!(ok(refresh(reused_proof, dummy_next.clone()).await) == SR::Invalid);
    // Revocation matches only the correct secret and is idempotent.
    let (revoke_refresh, revoke_access) = (tok_id(), tok_id());
    ok(d.session_create(NewSession {
        refresh_id: Some(revoke_refresh.clone()),
        refresh_secret_sha256: Some([20; 32]),
        access_id: Some(revoke_access.clone()),
        access_secret_sha256: Some([21; 32]),
        ..osess(&address, sid(), now)
    })
    .await);
    let bad = rproof(revoke_refresh.clone(), [22; 32], now);
    assert!(!ok(d.session_revoke(bad).await));
    assert!(ok(d.token_authenticate(&revoke_access, &[21; 32]).await).is_some());
    let valid = rproof(revoke_refresh, [20; 32], now);
    assert!((ok(d.session_revoke(valid.clone()).await)) && (ok(d.session_revoke(valid).await)));
    assert!(ok(d.token_authenticate(&revoke_access, &[21; 32]).await) == None);
    // A bad secret and an expired session both fail refresh as Invalid.
    let old = now.add_days(-31);
    let old_ex = now.add_days(-1);
    for (ss, ps, cr, se, ae) in [
        (
            [30u8; 32],
            [32u8; 32],
            now,
            session_expires,
            now.add_minutes(15),
        ),
        ([33u8; 32], [33u8; 32], old, old_ex, old),
    ] {
        let rr = tok_id();
        ok(d.session_create(NewSession {
            refresh_id: Some(rr.clone()),
            refresh_secret_sha256: Some(ss),
            access_id: Some(tok_id()),
            access_secret_sha256: Some([31; 32]),
            created_at: cr,
            session_expires_at: se,
            access_expires_at: Some(ae),
            ..osess(&address, sid(), now)
        })
        .await);
        let p = rproof(rr, ps, now);
        assert!(ok(refresh(p, dummy_next.clone()).await) == SR::Invalid);
    }
}

async fn cdep(d: &dyn Depot, t: &TenantId, input: NewDeployment, actor: &Actor) -> Deployment {
    match ok(d.deployment_create(t, input, actor).await) {
        DeploymentCreate::Created(deployment) => deployment,
        other => panic!("unexpected deployment create outcome: {other:?}"),
    }
}

fn sref(name: &SecretName, version: u32) -> SecretRef {
    SecretRef {
        name: name.clone(),
        version,
    }
}

async fn test_deployments(d: &dyn Depot) {
    use crate::{DeploymentApprove as DA, DeploymentCreate as DC, DeploymentPromote as DP};
    use DeploymentStatus as DS;
    let (o, other) = (email("deploy-owner"), email("deploy-other"));
    let (t, now) = (tid(), ts());
    ok(d.tenant_create(tn(t.clone(), "Deployments", now), &o).await);
    let owner = account(&o);
    let v = version;
    let create = |input| d.deployment_create(&t, input, &owner);
    let approve = |n, force| d.deployment_approve(&t, v(n), force, &owner);
    let promote = |n| d.deployment_promote(&t, v(n));
    let get = |n| d.deployment_get(&t, v(n));
    let secrets = |n| d.deployment_secrets(&t, v(n));
    let created = |input| cdep(d, &t, input, &owner);
    let sec_create = |name, env| d.secret_create(&t, name, env);
    let sec_list = |inc| d.secret_list(&t, inc);
    let (file1, file2) = (sha("file-1"), sha("file-2"));
    for (sha256, size) in [(file1.clone(), 10), (file2.clone(), 20)] {
        ok(d.file_record(&t, &FileInfo { sha256, size }).await);
    }
    let missing_file = sha("missing-file");
    let files = &[file1.clone(), missing_file.clone()];
    assert!(ok(d.missing_files(&t, files).await) == vec![missing_file]);
    assert!(ok(d.missing_files(&t, &[]).await).is_empty());
    let (s1, s2) = (secret("secret-one"), secret("secret-two"));
    let (e1, e2, e3) = (
        envelope("cipher-1"),
        envelope("cipher-2"),
        envelope("cipher-3"),
    );
    let (ref1, ref2) = (sref(&s1, 1), sref(&s2, 1));
    let r = ok(sec_create(&s1, &e1).await);
    assert_eq!((&r.name, r.version), (&s1, 1));
    let r = ok(sec_create(&s2, &e2).await);
    assert_eq!((&r.name, r.version), (&s2, 1));
    let listed = ok(sec_list(false).await);
    assert_eq!(listed.len(), 2);
    let valid = listed
        .iter()
        .all(|i| i.latest_version == 1 && i.deleted_at.is_none());
    assert!(valid);
    // Missing secrets roll back without allocating a version.
    let missing_ref = sref(&secret("missing-secret"), 1);
    let input = dn("config-bad-secret", &[o.clone()])
        .message("bad")
        .secrets(vec![ref1.clone(), missing_ref.clone()])
        .files(vec![file1.clone()]);
    assert!(ok(create(input).await) == DC::MissingSecrets(vec![missing_ref]));
    // Missing files roll back and are returned sorted.
    let (missing_a, missing_b) = (sha("missing-a"), sha("missing-b"));
    let input = dn("config-bad-file", &[o.clone()])
        .secrets(vec![ref1.clone()])
        .files(vec![missing_b.clone(), file1.clone(), missing_a.clone()]);
    assert!(ok(create(input).await) == DC::MissingFiles(vec![missing_a, missing_b]));
    // First valid deployment is version 1: no gaps from the failed creates.
    let input = dn("config-1", &[o.clone(), other.clone()])
        .message("one")
        .secrets(vec![ref1.clone()])
        .files(vec![file1.clone()]);
    let dep1 = created(input).await;
    let e = Deployment {
        version: v(1),
        status: DS::Pending,
        active: false,
        base: None,
        message: Some("one".into()),
        created_at: dep1.created_at,
        created_by: owner.clone(),
        approved_at: None,
        approved_by: None,
        warnings: Vec::new(),
    };
    assert_eq!(dep1, e);
    let detail = need(get(1).await);
    assert_eq!(&detail.deployment, &dep1);
    assert_eq!(&detail.secrets, &vec![ref1.clone()]);
    assert_eq!(detail.files.len(), 1);
    assert!((detail.files[0].sha256.clone(), detail.files[0].size) == (file1.clone(), 10));
    assert!(ok(secrets(1).await) == vec![(ref1.clone(), e1.clone())]);
    assert!(ok(d.deployment_config(&t, v(1)).await) == Some(sha("config-1")));
    assert_eq!(ok(d.deployment_config(&t, v(99)).await), None);
    assert_eq!(ok(get(99).await), None);
    assert!(ok(secrets(99).await).is_empty());
    // Creating a new version leaves the deployment snapshot on version 1.
    let r = ok(sec_create(&s1, &e3).await);
    assert_eq!(r.version, 2);
    assert!(ok(d.secret_version_get(&t, &s1, 1).await) == Some(e1.clone()));
    assert!(ok(d.secret_version_get(&t, &s1, 2).await) == Some(e3.clone()));
    assert_eq!(ok(d.secret_version_get(&t, &s1, 99).await), None);
    assert_eq!(ok(secrets(1).await), vec![(ref1.clone(), e1.clone())]);
    let ref1_v2 = sref(&s1, 2);
    // A new deployment cannot reference a superseded version.
    let input = dn("config-stale", &[o.clone()]).secrets(vec![ref1.clone()]);
    assert!(ok(create(input).await) == DC::StaleSecrets(vec![ref1.clone()]));
    let ls = ok(sec_list(false).await);
    let latest = ls.iter().find(|i| i.name == s1).map(|i| i.latest_version);
    assert_eq!(latest, Some(2));
    let warn = Issue {
        code: "apns-topic-change".into(),
        pointer: "/tenant/apple/apns/certificate".into(),
        message: "the APNs topic changed".into(),
    };
    let input = dn("config-2", &[o.clone()])
        .message("two")
        .secrets(vec![ref1_v2.clone(), ref2.clone()])
        .files(vec![file1.clone(), file2.clone()])
        .warnings(vec![warn.clone()]);
    let dep2 = created(input).await;
    assert!((dep2.version, dep2.warnings.clone()) == (v(2), vec![warn.clone()]));
    let dep3 = created(dn("config-3", &[other.clone()])).await;
    assert_eq!(dep3.version, v(3));
    // Listing is newest first and cursor pagination works.
    let list = |limit, cursor| d.deployment_list(&t, Page { limit, cursor });
    let page1 = ok(list(2, None).await);
    let versions = |page: &DeploymentPage| page.items.iter().map(|d| d.version).collect::<Vec<_>>();
    assert_eq!(versions(&page1), vec![v(3), v(2)]);
    assert!((page1.next_cursor.clone(), page1.active) == (Some(v(2)), None));
    let page2 = ok(list(2, Some(v(2))).await);
    assert_eq!(versions(&page2), vec![v(1)]);
    assert_eq!((page2.next_cursor, page2.active), (None, None));
    // Approving version 1 makes it active and switches accounts.
    let a1 = match ok(approve(1, false).await) {
        DA::Approved(d) => d,
        other => panic!("unexpected approve outcome: {other:?}"),
    };
    assert_eq!((a1.version, a1.status), (v(1), DS::Approved));
    assert!(a1.active && a1.approved_at.is_some());
    assert_eq!(a1.approved_by.clone(), Some(owner.clone()));
    assert!(need(d.tenant_get_for(&o, &t).await).active_deployment == Some(v(1)));
    assert!(ok(d.tenant_get_for(&other, &t).await).is_some());
    // Version 2 has a stored warning and base=None; approving without force
    // reports both warnings and changes nothing.
    let w = match ok(approve(2, false).await) {
        DA::Warnings(w) => w,
        other => panic!("unexpected approve outcome: {other:?}"),
    };
    assert_eq!(w.len(), 2);
    assert_eq!(w[0], warn);
    assert_eq!(w[1].code, "stale-base");
    let sp = need(get(2).await);
    assert_eq!(sp.deployment.status, DS::Pending);
    assert!(!sp.deployment.active);
    assert!(need(d.tenant_get_for(&other, &t).await).active_deployment == Some(v(1)));
    // Force approves despite the stale base, switching accounts to owner only.
    let a2 = match ok(approve(2, true).await) {
        DA::Approved(d) => d,
        other => panic!("unexpected force approve outcome: {other:?}"),
    };
    assert_eq!((a2.version, a2.active, a2.base.clone()), (v(2), true, None));
    assert_eq!(a2.warnings.len(), 2);
    assert_eq!(a2.warnings[0], warn);
    assert_eq!(a2.warnings[1].code, "stale-base");
    assert_eq!(ok(d.tenant_get_for(&other, &t).await), None);
    assert!(need(d.tenant_get_for(&o, &t).await).active_deployment == Some(v(2)));
    assert_eq!(ok(approve(2, false).await), DA::NotPending);
    assert_eq!(ok(approve(99, false).await), DA::NotFound);
    // Promoting a pending deployment is refused; promoting an approved one
    // rolls back active_version and tenant_accounts.
    assert_eq!(ok(promote(3).await), DP::NotApproved);
    let pr1 = match ok(promote(1).await) {
        DP::Promoted(d) => d,
        other => panic!("unexpected promote outcome: {other:?}"),
    };
    assert!((pr1.version, pr1.active, pr1.status) == (v(1), true, DS::Approved));
    assert!(ok(d.tenant_get_for(&other, &t).await).is_some());
    let d2 = need(get(2).await).deployment;
    assert!(!d2.active);
    assert_eq!(d2.warnings.len(), 2);
    assert_eq!(d2.warnings[1].code, "stale-base");
    assert_eq!(ok(promote(99).await), DP::NotFound);
    let page = ok(list(10, None).await);
    assert_eq!((page.active, page.items.len()), (Some(v(1)), 3));
    let flags: Vec<_> = page.items.iter().map(|d| (d.version, d.active)).collect();
    assert_eq!(flags, vec![(v(3), false), (v(2), false), (v(1), true)]);
    // Deleting a secret soft-deletes it and rejects new deployments while
    // versions referenced by deployments stay.
    let r = ok(sec_create(&s2, &e3).await);
    assert_eq!(r.version, 2);
    assert!((ok(d.secret_delete(&t, &s2).await)) && (!ok(d.secret_delete(&t, &s2).await)));
    assert!(ok(d.secret_version_get(&t, &s2, 1).await) == Some(e2.clone()));
    let ls = ok(sec_list(false).await);
    assert!(ls.iter().all(|i| i.name != s2));
    let ls = ok(sec_list(true).await);
    let deleted = ls
        .into_iter()
        .find(|i| i.name == s2)
        .expect("deleted secret listed");
    assert!(deleted.deleted_at.is_some());
    assert!(ok(secrets(2).await) == vec![(ref1_v2.clone(), e3), (ref2.clone(), e2)]);
    let input = dn("config-4", &[o.clone()]).secrets(vec![ref2.clone()]);
    assert!(ok(create(input).await) == DC::MissingSecrets(vec![ref2]));
    // A warning on an otherwise current deployment still requires force.
    let input = dn("config-warning", &[o.clone()])
        .message("warning only")
        .warnings(vec![warn.clone()]);
    let dep4 = created(input).await;
    assert_eq!((dep4.version, dep4.base.clone()), (v(4), Some(v(1))));
    assert!(ok(approve(4, false).await) == DA::Warnings(vec![warn.clone()]));
    match ok(approve(4, true).await) {
        DA::Approved(dep) => assert_eq!(dep.warnings, vec![warn]),
        other => panic!("unexpected force approve outcome: {other:?}"),
    }
    // A missing tenant returns TenantNotFound.
    let input = dn("config-missing-tenant", &[o.clone()]);
    assert!(ok(d.deployment_create(&tid(), input, &account(&other)).await) == DC::TenantNotFound);
}

fn ubytes() -> [u8; 32] {
    let s = format!("{}{}", tid().as_str(), tid().as_str());
    let mut out = [0u8; 32];
    out.copy_from_slice(&s.as_bytes()[..32]);
    out
}

fn dclid(tag: &str) -> DeclarationId {
    match DeclarationId::new(format!("{tag}-{}", tid())) {
        Ok(id) => id,
        Err(error) => panic!("invalid test declaration id: {error}"),
    }
}

async fn create_test_tenant(d: &dyn Depot, name: &str) -> TenantId {
    let o = email("android-owner");
    let id = tid();
    ok(d.tenant_create(tn(id.clone(), name.to_owned(), ts()), &o)
        .await);
    id
}

fn dcert(t: &TenantId, dev: &DeviceId, csr: &str, now: Timestamp) -> NewIssuedCertificate {
    NewIssuedCertificate {
        id: cid(),
        tenant_id: t.clone(),
        device_id: Some(dev.clone()),
        serial: format!("serial-{}", cid()),
        issuer_id: format!("issuer-{}", tid()),
        kind: CertificateKind::Device,
        certificate_chain_pem: "-----BEGIN CERTIFICATE-----\ntest\n-----END CERTIFICATE-----"
            .to_owned(),
        csr_public_key_sha256: Some(csr.to_owned()),
        issued_at: now,
        expires_at: now.add_days(90),
        activated_at: Some(now),
    }
}

fn ecomp(
    session_id: EnrollmentSessionId,
    device_id: DeviceId,
    mode: ManagementMode,
    csr: &str,
    certificate: NewIssuedCertificate,
    now: Timestamp,
) -> EnrollmentCompletion {
    EnrollmentCompletion {
        session_id,
        device_id,
        mode,
        csr_public_key_sha256: csr.to_owned(),
        certificate,
        approved_by: None,
        token_sha256: None,
        now,
    }
}

async fn edev_tok(
    d: &dyn Depot,
    t: &TenantId,
    mode: ManagementMode,
    token_sha256: Option<[u8; 32]>,
) -> (DeviceRecord, IssuedCertificateRecord) {
    let now = ts();
    let session_id = esid();
    let csr = format!("csr-{}", esid());
    ok(d.enrollment_session_create(NewEnrollmentSession {
        token_sha256,
        ..esess(&t, session_id.clone(), mode, csr.clone(), now)
    })
    .await);
    let did = dev_id();
    let certificate = dcert(t, &did, &csr, now);
    let completion = EnrollmentCompletion {
        token_sha256,
        ..ecomp(session_id, did, mode, &csr, certificate, now)
    };
    match ok(d.enrollment_complete(completion).await) {
        EnrollmentCompleteOutcome::Enrolled {
            device,
            certificate,
        } => (device, certificate),
        other => panic!("unexpected enrollment outcome: {other:?}"),
    }
}

async fn edev(
    d: &dyn Depot,
    t: &TenantId,
    mode: ManagementMode,
) -> (DeviceRecord, IssuedCertificateRecord) {
    edev_tok(d, t, mode, None).await
}

async fn test_android_policies_and_domains(d: &dyn Depot) {
    let t = create_test_tenant(d, "Android Policies").await;
    let key = format!("mdm/policies/{}.yaml", tid());
    let pg = || d.policy_mapping_get(&t, &key);
    let pp = |p, r| d.policy_mapping_put(&t, &key, p, r);
    let pid = PolicyId::generate();
    assert_eq!(ok(pg().await), None);
    ok(pp(&pid, "revision-1").await);
    assert!(ok(pg().await) == Some((pid.clone(), "revision-1".into())));
    ok(pp(&pid, "revision-2").await);
    assert!(ok(pg().await) == Some((pid.clone(), "revision-2".into())));
    let did = |n: &str| DeclarationId::new(format!("{pid}:{n}")).unwrap();
    let config = Declaration::configuration(did("configuration"), BTreeMap::new());
    let activation = Declaration::activation(did("activation"), None, vec![config.id().clone()]);
    let dp = |x| d.declaration_put(&t, x);
    ok(dp(&config).await);
    ok(dp(&config).await);
    ok(dp(&activation).await);
    let missing_ref = DeclarationRef {
        id: dclid("missing"),
        token: sha("missing-declaration-token"),
    };
    let refs = [config.reference(), activation.reference(), missing_ref];
    let loaded = ok(d.declarations_get(&t, &refs).await);
    assert_eq!(loaded.len(), 2);
    assert!(loaded.contains(&config) && loaded.contains(&activation));
    let manifest = Manifest::from_declarations(&[config.clone(), activation.clone()]);
    ok(d.manifest_put(&t, &manifest).await);
    ok(d.manifest_put(&t, &manifest).await);
    assert!(ok(d.manifest_get(&t, &manifest.token).await) == Some(manifest.clone()));
    assert_eq!(ok(d.manifest_get(&t, &sha("missing-manifest")).await), None);
    let o = email("android-policy-actor");
    let input = dn("android-policy-config", &[o.clone()]).message("android");
    let dep = cdep(d, &t, input, &account(&o)).await;
    let mg = || d.deployment_manifest_get(&t, dep.version);
    let ms = |tok| d.deployment_manifest_set(&t, dep.version, tok);
    assert_eq!(ok(mg().await), None);
    ok(ms(&manifest.token).await);
    assert!(ok(mg().await) == Some(manifest.token.clone()));
    let domain = format!("{}.android.example.test", tid().as_str().to_lowercase());
    let find = |x| d.tenant_find_by_domain(x);
    assert_eq!(ok(find(&domain).await), None);
    ok(d.tenant_domain_set(&t, Some(&domain)).await);
    let found = some(ok(find(&domain).await), "tenant by domain");
    assert_eq!(found.id, t);
    let domain2 = format!("{}.android.example.test", tid().as_str().to_lowercase());
    ok(d.tenant_domain_set(&t, Some(&domain2)).await);
    assert_eq!(ok(find(&domain).await), None);
    assert!(ok(find(&domain2).await).is_some());
    ok(d.tenant_domain_set(&t, None).await);
    assert_eq!(ok(find(&domain2).await), None);
}

async fn test_android_enrollment(d: &dyn Depot) {
    use crate::EnrollmentCompleteOutcome as Done;
    use crate::android::NewEnrollmentSession;
    let t = create_test_tenant(d, "Android Enrollment").await;
    let (n, tb, mode) = (ts(), ubytes(), WP);
    let te = n.add_minutes(10);
    let tc = |i| d.enrollment_token_create(i);
    let tg = |x| d.enrollment_token_get(x);
    ok(tc(etok(&t, tb, Some(mode), te, n)).await);
    let tok = need(tg(&tb).await);
    assert!((tok.token_sha256.as_slice(), &tok.tenant_id) == (tb.as_slice(), &t));
    assert_eq!((tok.mode, tok.expires_at), (Some(mode), te));
    assert_eq!((tok.consumed_at, tok.created_at), (None, n));
    let missing = ubytes();
    assert_eq!(ok(tg(&missing).await), None);
    let sc = |i| d.enrollment_session_create(i);
    let sg = |id| d.enrollment_session_get(id);
    let sa = |id, c, who, at| d.enrollment_session_authorize(id, c, who, at);
    let mm = |c| d.enrollment_complete(c);
    let cg = |id| d.certificate_get(&t, id);
    let se = esid();
    let cs = format!("csr-{}", esid());
    let ex = n.add_minutes(10);
    let input = |id: EnrollmentSessionId| NewEnrollmentSession {
        pkce_challenge: "pkce-challenge".into(),
        state: "state-value".into(),
        token_sha256: Some(tb),
        expires_at: ex,
        ..esess(&t, id, DO, cs.clone(), n)
    };
    ok(sc(input(se.clone())).await);
    let s = need(sg(&se).await);
    assert_eq!((&s.id, &s.tenant_id, s.mode), (&se, &t, DO));
    assert!(s.csr_public_key_sha256 == cs && s.pkce_challenge == "pkce-challenge");
    assert!(s.state == "state-value" && s.token_sha256.as_deref() == Some(tb.as_slice()));
    assert!(s.email.is_none() && s.code_sha256.is_none() && s.approver.is_none());
    assert_eq!((s.expires_at, s.created_at), (ex, n));
    assert!(s.approved_at.is_none() && s.consumed_at.is_none());
    assert!(s.device_id.is_none() && s.certificate_id.is_none());
    assert!(need(d.enrollment_session_find_by_token_key(&tb, &cs).await) == s);
    let a = email("android-approver");
    let au = need(sa(&se, [9; 32], &a, n).await);
    assert_eq!(au.code_sha256.as_deref(), Some([9u8; 32].as_slice()));
    assert_eq!((au.approver.as_ref(), au.approved_at), (Some(&a), Some(n)));
    assert!(ok(sa(&se, [8; 32], &a, n.add_seconds(1)).await) == None);
    let i = dev_id();
    let x = dcert(&t, &i, &cs, n);
    let mk = |si, di, m, r, x| ecomp(si, di, m, r, x, n);
    let cmp = EnrollmentCompletion {
        approved_by: Some(a.clone()),
        token_sha256: Some(tb),
        ..mk(se.clone(), i.clone(), DO, &cs, x.clone())
    };
    let (dev, iss) = match ok(mm(cmp.clone()).await) {
        Done::Enrolled {
            device,
            certificate,
        } => (device, certificate),
        other => panic!("unexpected completion outcome: {other:?}"),
    };
    assert_eq!((&dev.id, &dev.tenant_id, dev.mode), (&i, &t, DO));
    assert!(dev.state == DE && dev.facts == DeviceFacts::default());
    assert!(dev.manifest_token.is_none() && dev.last_status_token.is_none());
    assert!(dev.statuses.is_empty() && dev.last_error.is_none());
    assert_eq!(dev.current_certificate_id.as_ref(), Some(&x.id));
    assert!(dev.pending_certificate_id.is_none());
    assert_eq!(dev.csr_public_key_sha256.as_deref(), Some(cs.as_str()));
    assert_eq!(dev.approved_by.as_ref(), Some(&a));
    assert!((dev.enrolled_at, dev.last_check_in_at, dev.created_at) == (n, None, n));
    assert_eq!((&iss.id, &iss.tenant_id), (&x.id, &t));
    assert_eq!(iss.device_id.as_ref(), Some(&i));
    assert_eq!(iss.serial, x.serial);
    assert_eq!(iss.issuer_id, x.issuer_id);
    assert_eq!(iss.kind, CertificateKind::Device);
    assert_eq!(iss.certificate_chain_pem, x.certificate_chain_pem);
    assert_eq!(iss.csr_public_key_sha256.as_deref(), Some(cs.as_str()));
    assert_eq!((iss.issued_at, iss.expires_at), (n, x.expires_at));
    assert!((iss.activated_at, iss.retired_at, iss.revoked_at) == (Some(n), None, None));
    assert!(ok(cg(&iss.id).await) == Some(iss.clone()));
    assert_eq!(need(tg(&tb).await).consumed_at, Some(n));
    let csess = need(sg(&se).await);
    assert_eq!(csess.consumed_at, Some(n));
    assert!((csess.device_id.as_ref(), csess.certificate_id.as_ref()) == (Some(&i), Some(&x.id)));
    match ok(mm(cmp.clone()).await) {
        Done::AlreadyEnrolled {
            device,
            certificate,
        } => assert_eq!((device, certificate), (dev, iss)),
        other => panic!("expected idempotent completion, got {other:?}"),
    }
    let mut different_device = cmp.clone();
    different_device.device_id = dev_id();
    assert!(ok(mm(different_device).await) == Done::SessionConsumed);
    let ex_id = esid();
    let ec = format!("csr-{}", esid());
    let input = NewEnrollmentSession {
        expires_at: n.add_seconds(-1),
        ..esess(&t, ex_id.clone(), mode, ec.clone(), n.add_minutes(-10))
    };
    ok(sc(input).await);
    let ed = dev_id();
    let expired = mk(ex_id, ed.clone(), mode, &ec, dcert(&t, &ed, &ec, n));
    assert!(ok(mm(expired).await) == Done::SessionExpired);
    let mi = esid();
    let mc = format!("csr-{}", esid());
    ok(sc(esess(&t, mi.clone(), DO, mc.clone(), n)).await);
    let md = dev_id();
    let mismatch = mk(mi, md.clone(), DO, &mc, dcert(&t, &md, &mc, n));
    let mut wrong_csr = mismatch.clone();
    wrong_csr.csr_public_key_sha256 = "wrong-csr".into();
    assert!(ok(mm(wrong_csr).await) == Done::CsrMismatch);
    let mut wrong_mode = mismatch.clone();
    wrong_mode.mode = WP;
    assert!(ok(mm(wrong_mode).await) == Done::ModeMismatch);
    let mut unknown_session = mismatch;
    unknown_session.session_id = esid();
    assert!(ok(mm(unknown_session).await) == Done::SessionNotFound);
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
    let (dev, _) = edev(d, &t, WP).await;
    let (device2, _) = edev(d, &t, WP).await;
    let (device3, _) = edev(d, &t, WP).await;
    assert_eq!(ok(d.device_get(&t, &dev.id).await), Some(dev.clone()));
    assert_eq!(ok(d.device_get(&tid(), &dev.id).await), None);
    let mut expected_ids = [dev.id.clone(), device2.id.clone(), device3.id.clone()];
    expected_ids.sort();
    let list = |mode, state, search, limit, cursor| {
        d.device_list(
            &t,
            DeviceFilter {
                mode,
                state,
                search,
                limit,
                cursor,
            },
        )
    };
    let page1 = ok(list(Some(WP), Some(DE), None, 2, None).await);
    let ids = |page: &DevicePage| page.items.iter().map(|d| d.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&page1), expected_ids[..2]);
    assert_eq!(page1.next_cursor, Some(expected_ids[1].clone()));
    let page2 = ok(list(None, None, None, 2, Some(expected_ids[1].clone())).await);
    assert_eq!(ids(&page2), expected_ids[2..].to_vec());
    assert_eq!(page2.next_cursor, None);
    let searched = ok(list(
        None,
        None,
        Some(device2.id.as_str().to_uppercase()),
        10,
        None,
    )
    .await);
    assert!((searched.items.len(), searched.items[0].id.clone()) == (1, device2.id.clone()));
    assert!(
        ok(list(None, Some(DU), None, 10, None).await)
            .items
            .is_empty()
    );
    let mt = sha("android-device-manifest");
    let st = sha("android-device-status");
    let sts = vec![DeclarationStatus {
        id: dclid("status"),
        token: sha("status-declaration-token"),
        state: DeclarationState::Active,
    }];
    let facts = DeviceFacts {
        os_version: Some("14".into()),
        sdk_int: Some(34),
        management_mode: Some(WP),
        capabilities: BTreeSet::from(["play_services".into()]),
    };
    let n = ts();
    let first = DeviceSyncUpdate {
        tenant_id: t.clone(),
        device_id: dev.id.clone(),
        manifest_token: Some(mt.clone()),
        status_token: Some(st.clone()),
        statuses: Some(sts.clone()),
        facts: facts.clone(),
        command_acks: Vec::new(),
        last_error: Some("first-error".into()),
        now: n,
    };
    let out = need(d.device_sync(first).await);
    let u = &out.device;
    assert!(u.manifest_token == Some(mt.clone()) && u.last_status_token == Some(st.clone()));
    assert!(u.statuses == sts && u.facts == facts);
    assert!(u.last_error.as_deref() == Some("first-error") && u.last_check_in_at == Some(n));
    assert!(out.stored_status_token.as_ref() == Some(&st) && out.commands.is_empty());
    let n2 = n.add_seconds(5);
    let out2 = need(d.device_sync(su(&t, &dev.id, n2).facts(facts)).await);
    let u = &out2.device;
    assert!(u.manifest_token == Some(mt) && u.last_status_token == Some(st.clone()));
    assert_eq!(u.statuses, sts);
    assert!(u.last_error.is_none() && u.last_check_in_at == Some(n2));
    assert_eq!(out2.stored_status_token, Some(st));
    assert!(ok(d.device_sync(su(&t, &dev_id(), n2)).await).is_none());
    let found = ok(list(None, None, Some("PLAY_SERV".into()), 10, None).await);
    assert!(found.items.iter().any(|item| item.id == dev.id));
}

async fn test_device_actions(d: &dyn Depot) {
    use crate::{DeviceActionCancelOutcome as Cancel, DeviceActionCreateOutcome as Create};
    let t = create_test_tenant(d, "Device Actions").await;
    let a = Actor::Account {
        email: email("actions-actor"),
    };
    let (dev, _) = edev(d, &t, WP).await;
    let did = dev.id.to_string();
    let now = ts();
    let at = |n: i64| now.add_seconds(n);
    let req = |id, v, ty, at| ar(&t, id, v, Android, ty, at, &a);
    let raw = |id, v, ty, at| d.device_action_create(req(id, v, ty, at));
    let mk = |id, v, ty, at| caa(d, &t, id, v, ty, at, &a);
    let sy = |v, n| d.device_sync(su(&t, v, n));
    let ak = |v, n, ks| d.device_sync(su(&t, v, n).acks(ks));
    let cancel = |v, id, at| d.device_action_cancel(&t, v, id, at);
    let missing = dev_id().to_string();
    assert!(ok(raw("act-missing", &missing, "wipe", now).await) == Create::DeviceNotFound);
    let before = ok(d.wake_latest_id().await);
    let wipe = mk("act-wipe-1", &did, "wipe", now).await;
    assert!(wipe.id == "act-wipe-1" && wipe.tenant_id == t && wipe.device_id == did);
    assert!((wipe.platform, wipe.action_type.as_str()) == (Android, "wipe"));
    assert_eq!((wipe.requested_at, &wipe.requested_by), (now, &a));
    assert!((wipe.delivered_at.is_none()) && (wipe.acknowledged_at.is_none()));
    assert!(wipe.completed_at.is_none());
    assert!(wipe.cancelled_at.is_none() && wipe.failed_at.is_none() && wipe.error.is_none());
    assert!(ok(d.device_action_get(&t, &did, "act-wipe-1").await) == Some(wipe.clone()));
    assert_eq!(ok(d.device_action_list(&t, &did).await), vec![wipe.clone()]);
    let wakes = ok(d.wake_list_after(&dev.id, before, 10).await);
    assert!(wakes.len() == 1 && wakes[0].reason == CQ);
    match ok(raw("act-wipe-duplicate", &did, "wipe", at(1)).await) {
        Create::AlreadyPending(record) => assert_eq!(record.id, "act-wipe-1"),
        other => panic!("expected AlreadyPending, got {other:?}"),
    }
    mk("act-lock-1", &did, "lock", now).await;
    let cancel_now = at(2);
    let cancelled = match ok(cancel(&did, "act-wipe-1", cancel_now).await) {
        Cancel::Cancelled(record) => record,
        other => panic!("unexpected cancel outcome: {other:?}"),
    };
    assert_eq!(cancelled.cancelled_at, Some(cancel_now));
    assert!(ok(cancel(&did, "act-missing", cancel_now).await) == Cancel::NotFound);
    match ok(cancel(&did, "act-wipe-1", cancel_now).await) {
        Cancel::InvalidState(record) => assert_eq!(record.cancelled_at, Some(cancel_now)),
        other => panic!("expected InvalidState, got {other:?}"),
    }
    let wipe_now = at(3);
    mk("act-wipe-2", &did, "wipe", wipe_now).await;
    let deliver_now = at(4);
    let del = need(sy(&dev.id, deliver_now).await);
    assert_eq!(del.commands.len(), 2);
    assert!(del.commands.contains(&Command::Lock {
        id: CommandId::new("act-lock-1")
    }));
    assert!(del.commands.contains(&Command::Wipe {
        id: CommandId::new("act-wipe-2")
    }));
    assert_eq!(del.device.state, DE);
    let act = gact(d, &t, &did, "act-wipe-2").await;
    assert_eq!(act.delivered_at, Some(deliver_now));
    assert!(matches!(
        ok(cancel(&did, "act-wipe-2", at(5)).await),
        Cancel::InvalidState(_)
    ));
    let ack_now = at(5);
    let acked = need(ak(&dev.id, ack_now, vec![ack("act-wipe-2", CR, None)]).await);
    assert_eq!(acked.device.state, DUN);
    assert!(gact(d, &t, &did, "act-wipe-2").await.acknowledged_at == Some(ack_now));
    let complete_now = at(6);
    let ks = vec![
        ack("act-wipe-2", CC, Some("done")),
        ack("act-lock-1", CC, None),
    ];
    let done = need(ak(&dev.id, complete_now, ks).await);
    assert_eq!(done.device.state, DU);
    assert!(gact(d, &t, &did, "act-wipe-2").await.completed_at == Some(complete_now));
    assert!(gact(d, &t, &did, "act-lock-1").await.completed_at == Some(complete_now));
    assert_eq!(ok(d.device_action_list(&t, &did).await).len(), 3);
    let (fdev, _) = edev(d, &t, WP).await;
    let fid = fdev.id.to_string();
    let f0 = ts();
    let fa = |n: i64| f0.add_seconds(n);
    mk("act-fail-1", &fid, "unenroll", f0).await;
    let del = need(sy(&fdev.id, fa(1)).await);
    assert!(
        del.commands
            == vec![Command::Unenroll {
                id: CommandId::new("act-fail-1")
            }]
    );
    ok(ak(&fdev.id, fa(2), vec![ack("act-fail-1", CF, Some("boom"))]).await);
    let r = gact(d, &t, &fid, "act-fail-1").await;
    assert!((r.failed_at, r.error.as_deref()) == (Some(fa(2)), Some("boom")));
    mk("act-fail-2", &fid, "unenroll", fa(3)).await;
    ok(sy(&fdev.id, fa(4)).await);
    ok(ak(&fdev.id, fa(5), vec![ack("act-fail-2", CU, None)]).await);
    let r = gact(d, &t, &fid, "act-fail-2").await;
    assert!((r.failed_at, r.error.as_deref()) == (Some(fa(5)), Some("unsupported")));
    let (sdev, _) = edev(d, &t, WP).await;
    let sid2 = sdev.id.to_string();
    let s0 = ts();
    let sa = |n: i64| s0.add_seconds(n);
    let cp2 = |at| d.device_action_complete_pending(&t, &sid2, Android, "sync", at);
    mk("act-sync-1", &sid2, "sync", s0).await;
    let del = need(sy(&sdev.id, sa(1)).await);
    assert!(
        del.commands
            == vec![Command::Sync {
                id: CommandId::new("act-sync-1")
            }]
    );
    let act = gact(d, &t, &sid2, "act-sync-1").await;
    assert_eq!((act.delivered_at, act.completed_at), (Some(sa(1)), None));
    ok(ak(&sdev.id, sa(2), vec![ack("act-sync-1", CC, None)]).await);
    let act = gact(d, &t, &sid2, "act-sync-1").await;
    assert!((act.completed_at, act.acknowledged_at) == (Some(sa(2)), Some(sa(2))));
    mk("act-sync-2", &sid2, "sync", sa(2)).await;
    let cp = ok(cp2(sa(3)).await);
    assert!((cp.len(), cp[0].id.as_str(), cp[0].completed_at) == (1, "act-sync-2", Some(sa(3))));
    mk("act-sync-3", &sid2, "sync", sa(4)).await;
    let marked = need(
        d.device_action_mark_delivered(&t, &sid2, "act-sync-3", sa(5))
            .await,
    );
    assert!((marked.delivered_at, marked.completed_at) == (Some(sa(5)), None));
    ok(cp2(sa(5)).await);
    mk("act-sync-4", &sid2, "sync", sa(6)).await;
    let failed = need(
        d.device_action_fail(&t, &sid2, "act-sync-4", "no push token", sa(7))
            .await,
    );
    assert!((failed.failed_at, failed.error.as_deref()) == (Some(sa(7)), Some("no push token")));
    let unchanged = need(
        d.device_action_fail(&t, &sid2, "act-sync-3", "too late", sa(8))
            .await,
    );
    assert!((unchanged.failed_at, unchanged.completed_at) == (None, Some(sa(5))));
    // User/report unenroll completes the matching action and sets the state.
    for (id, method) in [("user", "user"), ("report", "report")] {
        let device = edev(d, &t, WP).await.0;
        let device_id = device.id.to_string();
        let base = ts();
        let action_id = format!("act-{id}-1");
        caa(d, &t, &action_id, &device_id, "unenroll", base, &a).await;
        let updated = if method == "user" {
            need(
                d.device_user_unenroll(&t, &device.id, Some("user-requested"), base.add_seconds(1))
                    .await,
            )
        } else {
            need(
                d.device_report_unenrolled(
                    &t,
                    &device.id,
                    Some("profile-gone"),
                    base.add_seconds(1),
                )
                .await,
            )
        };
        assert_eq!(updated.state, DU);
        let r = gact(d, &t, &device_id, &action_id).await;
        assert_eq!(r.completed_at, Some(base.add_seconds(1)));
    }
    let (ud, _) = edev(d, &t, WP).await;
    let uid = ud.id.to_string();
    let base = ts();
    let unconfirmed_ack = |outcome, detail| ack("act-unconfirmed-1", outcome, detail);
    mk("act-unconfirmed-1", &uid, "unenroll", base).await;
    ok(sy(&ud.id, base.add_seconds(1)).await);
    ok(ak(&ud.id, base.add_seconds(2), vec![unconfirmed_ack(CR, None)]).await);
    ok(
        d.android_cleanup(base.add_days(1), base.add_days(1), base.add_seconds(3))
            .await,
    );
    assert_eq!(need(d.device_get(&t, &ud.id).await).state, DUC);
    // Apple actions are linked to apple_commands by the shared action id.
    let an = ts();
    let aa = |n: i64| an.add_seconds(n);
    let auth = |id, udid, cert, n| d.apple_device_authenticate(aauth(&t, id, udid, cert, n));
    let ap = ok(auth("apple-action-device", "UDID-ACTION", "cert-action", an).await);
    let q = |id, ty, at| d.apple_command_queue(acmd(&t, ap.id.clone(), id, ty, at));
    let nx = |at| d.apple_command_next(&t, &ap.id, at);
    let comp = |id, out, res, at| d.apple_command_complete(&t, id, out, res, at);
    let ga = |id| gact(d, &t, &ap.id, id);
    let ma = |id, ty, at| cap(d, &t, id, &ap.id, ty, at, &a);
    let w = "act-apple-wipe";
    ma(w, "wipe", an).await;
    ok(q(w, "wipe", an).await);
    let r = need(nx(aa(1)).await);
    assert_eq!(r.id, w);
    let a1 = ga(w).await;
    assert_eq!(a1.delivered_at, Some(aa(1)));
    ok(comp(w, "Acknowledged", Some("{}"), aa(2)).await);
    let a1 = ga(w).await;
    assert!((a1.acknowledged_at, a1.completed_at) == (Some(aa(2)), Some(aa(2))));
    let e = "act-apple-error";
    ma(e, "restart", aa(3)).await;
    ok(q(e, "restart", aa(3)).await);
    ok(nx(aa(4)).await);
    ok(comp(e, "Error", Some("nope"), aa(5)).await);
    let ae = ga(e).await;
    assert!((ae.failed_at, ae.error.as_deref()) == (Some(aa(5)), Some("nope")));
    let c = "act-apple-cancel";
    ma(c, "lock", aa(6)).await;
    ok(q(c, "lock", aa(6)).await);
    assert!(matches!(
        ok(cancel(&ap.id, c, aa(7)).await),
        Cancel::Cancelled(_)
    ));
    assert!(ok(nx(aa(8)).await).is_none());
}

async fn test_device_delete(d: &dyn Depot) {
    use crate::DeviceDeleteOutcome as Outcome;
    let t = create_test_tenant(d, "Device Delete").await;
    let a = account(&email("delete-actor"));
    let (android, certificate) = edev(d, &t, WP).await;
    let aid = android.id.as_str();
    assert!(ok(d.device_delete(&t, Android, aid).await) == Outcome::StillManaged);
    let now = ts();
    caa(d, &t, "act-del", aid, "unenroll", now, &a).await;
    ok(
        d.device_user_unenroll(&t, &android.id, None, now.add_seconds(1))
            .await,
    );
    assert!(ok(d.device_delete(&t, Android, aid).await) == Outcome::Deleted);
    assert_eq!(ok(d.device_get(&t, &android.id).await), None);
    assert!(ok(d.device_action_list(&t, aid).await).is_empty());
    assert_eq!(ok(d.certificate_get(&t, &certificate.id).await), None);
    assert!(ok(d.device_delete(&t, Android, aid).await) == Outcome::NotFound);
    let enrolling = ok(d
        .apple_device_authenticate(aauth(&t, "enr-del", "u1", "c1", now))
        .await);
    assert!(ok(d.device_delete(&t, Apple, &enrolling.id).await) == Outcome::Deleted);
    assert_eq!(ok(d.apple_device_get(&t, &enrolling.id).await), None);
    let apple = ok(d
        .apple_device_authenticate(aauth(&t, "enr-del2", "u2", "c2", now))
        .await);
    let token = atok(
        "com.apple.mgmt.test",
        vec![1, 2, 3],
        "magic",
        now.add_seconds(1),
    );
    ok(d.apple_device_token_update(&t, &apple.id, token).await);
    assert!(ok(d.device_delete(&t, Apple, &apple.id).await) == Outcome::StillManaged);
    ok(d.apple_device_checkout(&t, &apple.id, now.add_seconds(2))
        .await);
    assert!(ok(d.device_delete(&t, Apple, &apple.id).await) == Outcome::Deleted);
    assert_eq!(ok(d.apple_device_get(&t, &apple.id).await), None);
    assert!(ok(d.apple_command_list(&t, &apple.id).await).is_empty());
}

async fn test_android_certificates(d: &dyn Depot) {
    use crate::{CertificateActivate as Act, CertificatePending as Pending};
    let t = create_test_tenant(d, "Android Certificates").await;
    let (dev, current) = edev(d, &t, WP).await;
    let r = ok(d
        .certificate_lookup(&current.issuer_id, &current.serial)
        .await);
    assert_eq!(r, CertificateLookup::Found(current.clone()));
    let r = ok(d
        .certificate_lookup(&current.issuer_id, "missing-serial")
        .await);
    assert_eq!(r, CertificateLookup::NotFound);
    assert!(ok(d.certificate_get(&t, &current.id).await) == Some(current.clone()));
    assert_eq!(ok(d.certificate_get(&t, &cid()).await), None);
    let now = ts();
    let cert = |csr: &'static str, at| dcert(&t, &dev.id, csr, at);
    let set_pending = |csr: &'static str, at: Timestamp| {
        d.certificate_set_pending(&t, &dev.id, cert(csr, at), at)
    };
    let pending2 = match ok(set_pending("csr-2", now).await) {
        Pending::Set(certificate) => certificate,
        other => panic!("unexpected set pending outcome: {other:?}"),
    };
    assert_eq!(pending2.kind, CertificateKind::PendingDevice);
    assert_eq!((pending2.activated_at, pending2.retired_at), (None, None));
    assert_eq!(pending2.device_id.as_ref(), Some(&dev.id));
    assert!(ok(d.certificate_get(&t, &pending2.id).await) == Some(pending2.clone()));
    let reloaded = need(d.device_get(&t, &dev.id).await);
    assert_eq!(
        (
            reloaded.pending_certificate_id.clone(),
            reloaded.current_certificate_id.clone()
        ),
        (Some(pending2.id.clone()), Some(current.id.clone()))
    );
    let now1 = now.add_seconds(1);
    let pending3 = match ok(set_pending("csr-3", now1).await) {
        Pending::Set(certificate) => certificate,
        other => panic!("unexpected set pending outcome: {other:?}"),
    };
    assert!(need(d.certificate_get(&t, &pending2.id).await).retired_at == Some(now1));
    let r = need(d.device_get(&t, &dev.id).await).pending_certificate_id;
    assert_eq!(r, Some(pending3.id.clone()));
    let now2 = now.add_seconds(2);
    let r = ok(d
        .certificate_activate(&t, &dev.id, &pending2.id, now2)
        .await);
    assert_eq!(r, Act::InvalidState);
    let activated = match ok(d
        .certificate_activate(&t, &dev.id, &pending3.id, now2)
        .await)
    {
        Act::Activated(certificate) => certificate,
        other => panic!("unexpected activate outcome: {other:?}"),
    };
    assert_eq!(activated.kind, CertificateKind::Device);
    assert_eq!(activated.activated_at, Some(now2));
    assert_eq!(activated.retired_at, None);
    assert!(need(d.certificate_get(&t, &current.id).await).retired_at == Some(now2));
    let activated_device = need(d.device_get(&t, &dev.id).await);
    assert_eq!(
        (
            activated_device.current_certificate_id.clone(),
            activated_device.pending_certificate_id
        ),
        (Some(pending3.id.clone()), None)
    );
    let r = ok(d
        .certificate_lookup(&pending3.issuer_id, &pending3.serial)
        .await);
    assert_eq!(r, CertificateLookup::Found(activated.clone()));
    let r = ok(d
        .certificate_activate(&t, &dev.id, &pending3.id, now.add_seconds(3))
        .await);
    assert_eq!(r, Act::AlreadyActive(activated));
    let r = ok(d
        .certificate_activate(&t, &dev.id, &cid(), now.add_seconds(4))
        .await);
    assert_eq!(r, Act::NotFound);
    let missing_dev = dev_id();
    let missing_cert = dcert(&t, &missing_dev, "csr-missing", now);
    let r = ok(d
        .certificate_set_pending(&t, &missing_dev, missing_cert, now)
        .await);
    assert_eq!(r, Pending::NotFound);
    ok(
        d.device_user_unenroll(&t, &dev.id, None, now.add_seconds(5))
            .await,
    );
    let r = ok(d
        .certificate_set_pending(&t, &dev.id, cert("csr-unenrolled", now), now)
        .await);
    assert_eq!(r, Pending::InvalidState);
}

async fn test_android_pki_and_leases(d: &dyn Depot) {
    let key = format!("pki-{}", tid());
    let now = ts();
    assert_eq!(ok(d.pki_state_get(&key).await), None);
    ok(d.pki_state_put(&key, "value-1", now).await);
    let record = need(d.pki_state_get(&key).await);
    assert_eq!(&record.key, &key);
    assert_eq!(record.value.as_str(), "value-1");
    assert_eq!(record.updated_at, now);
    let now2 = now.add_seconds(1);
    ok(d.pki_state_put(&key, "value-2", now2).await);
    let record = need(d.pki_state_get(&key).await);
    assert_eq!(record.value.as_str(), "value-2");
    assert_eq!(record.updated_at, now2);
    assert_eq!(ok(d.pki_state_get(&format!("{key}-missing")).await), None);
    let name = format!("lease-{}", tid());
    let at = |s: i64| now.add_seconds(s);
    assert!(ok(d.lease_acquire(&name, "holder-a", now, at(60)).await));
    assert!(ok(d
        .lease_acquire(&name, "holder-a", at(10), at(120))
        .await));
    assert!(!ok(d
        .lease_acquire(&name, "holder-b", at(20), at(180))
        .await));
    assert!(ok(d
        .lease_acquire(&name, "holder-b", at(121), at(240))
        .await));
    assert!(!ok(d
        .lease_acquire(&name, "holder-a", at(122), at(300))
        .await));
    assert!(!ok(d.lease_release(&name, "holder-a").await));
    assert!(ok(d.lease_release(&name, "holder-b").await));
    assert!(!ok(d.lease_release(&name, "holder-b").await));
    assert!(ok(d
        .lease_acquire(&name, "holder-a", at(123), at(400))
        .await));
    assert!(ok(d.lease_release(&name, "holder-a").await));
}

async fn test_android_wake_rows(d: &dyn Depot) {
    let t = create_test_tenant(d, "Android Wake Rows").await;
    let a = Actor::Account {
        email: email("wake-actor"),
    };
    let (dev, _) = edev(d, &t, WP).await;
    let before = ok(d.wake_latest_id().await);
    let now = ts();
    let mut times = Vec::new();
    for offset in 0..3 {
        let at = now.add_seconds(offset);
        let id = format!("act-wake-{offset}");
        caa(d, &t, &id, dev.id.as_str(), "unenroll", at, &a).await;
        let r = ok(d
            .device_action_cancel(&t, dev.id.as_str(), &id, at.add_seconds(1))
            .await);
        assert!(matches!(r, DeviceActionCancelOutcome::Cancelled(_)));
        times.push(at);
    }
    let rows = ok(d.wake_list_after(&dev.id, before, 10).await);
    assert_eq!(rows.len(), 3);
    for row in &rows {
        assert_eq!((&row.device_id, &row.tenant_id), (&dev.id, &t));
        assert_eq!(&row.reason, &CQ);
    }
    assert!(rows[0].id < rows[1].id && rows[1].id < rows[2].id);
    assert_eq!(rows.iter().map(|r| r.created_at).collect::<Vec<_>>(), times);
    assert!(ok(d.wake_latest_id().await) >= rows[2].id);
    let limited = ok(d.wake_list_after(&dev.id, before, 1).await);
    assert_eq!(limited.len(), 1);
    assert_eq!(limited[0].id, rows[0].id);
    let after = ok(d.wake_list_after(&dev.id, rows[0].id, 10).await);
    assert!(after.iter().map(|r| r.id).collect::<Vec<_>>() == vec![rows[1].id, rows[2].id]);
}

async fn test_android_cleanup(d: &dyn Depot) {
    let t = create_test_tenant(d, "Android Cleanup").await;
    let now = ts();
    let (dev, _) = edev(d, &t, WP).await;
    let mk = |token, mode, exp, at| d.enrollment_token_create(etok(&t, token, mode, exp, at));
    let et = ubytes();
    ok(mk(et, None, now.add_seconds(-1), now.add_minutes(-10)).await);
    let lt = ubytes();
    let owner = Some(DO);
    ok(mk(lt, owner, now.add_days(1), now).await);
    let ct = ubytes();
    ok(mk(ct, owner, now.add_days(1), now).await);
    edev_tok(d, &t, DO, Some(ct)).await;
    assert!(
        need(d.enrollment_token_get(&ct).await)
            .consumed_at
            .is_some()
    );
    let es = esid();
    let ls = esid();
    let old = now.add_seconds(-1);
    let oldc = now.add_minutes(-10);
    for (id, exp, cr) in [(es.clone(), old, oldc), (ls.clone(), now.add_days(1), now)] {
        let csr = format!("csr-{}", esid());
        ok(d.enrollment_session_create(NewEnrollmentSession {
            expires_at: exp,
            ..esess(&t, id, WP, csr, cr)
        })
        .await);
    }
    let sp = |x| d.certificate_set_pending(&t, &dev.id, x, now);
    let pending = match ok(sp(dcert(&t, &dev.id, "csr-cleanup", now.add_minutes(-5))).await) {
        CertificatePending::Set(c) => c,
        other => panic!("unexpected set pending outcome: {other:?}"),
    };
    let manifest_for = |tag: &str| {
        Manifest::from_declarations(&[Declaration::activation(dclid(tag), None, Vec::new())])
    };
    let (m0, m1, m2) = (
        manifest_for("cleanup-unref"),
        manifest_for("cleanup-deployment"),
        manifest_for("cleanup-device"),
    );
    for m in [&m0, &m1, &m2] {
        ok(d.manifest_put(&t, m).await);
    }
    let o = email("android-cleanup-actor");
    let inp = dn("android-cleanup-config", &[o.clone()]);
    let dep = cdep(d, &t, inp, &account(&o)).await;
    let dv = dep.version;
    ok(d.deployment_manifest_set(&t, dv, &m1.token).await);
    ok(d.device_sync(su(&t, &dev.id, ts()).manifest(&m2.token))
        .await);
    let counts = ok(d
        .android_cleanup(now, now.add_days(1), now.add_days(-1))
        .await);
    assert!(counts.enrollment_sessions >= 1 && counts.enrollment_tokens >= 2);
    assert!(counts.pending_certificates >= 1 && counts.manifests >= 1);
    assert_eq!(ok(d.enrollment_token_get(&et).await), None);
    assert_eq!(ok(d.enrollment_token_get(&ct).await), None);
    assert!(ok(d.enrollment_token_get(&lt).await).is_some());
    assert_eq!(ok(d.enrollment_session_get(&es).await), None);
    assert!(ok(d.enrollment_session_get(&ls).await).is_some());
    assert_eq!(ok(d.manifest_get(&t, &m0.token).await), None);
    assert!(ok(d.manifest_get(&t, &m1.token).await) == Some(m1));
    assert!(ok(d.manifest_get(&t, &m2.token).await) == Some(m2.clone()));
    assert!(need(d.certificate_get(&t, &pending.id).await).retired_at == Some(now));
    let cleaned = need(d.device_get(&t, &dev.id).await);
    assert!(cleaned.pending_certificate_id.is_none());
    assert_eq!(cleaned.manifest_token.as_ref(), Some(&m2.token));
}

async fn test_android_deployment_wakes(d: &dyn Depot) {
    use crate::{DeploymentApprove as DA, DeploymentPromote as DP};
    let t = create_test_tenant(d, "Android Deployment Wakes").await;
    let (device_a, _) = edev(d, &t, WP).await;
    let (device_b, _) = edev(d, &t, DO).await;
    let o = email("android-deployment-wakes");
    let a = account(&o);
    let dep1 = cdep(d, &t, dn("android-wake-1", &[o.clone()]), &a).await;
    let dep2 = cdep(d, &t, dn("android-wake-2", &[o.clone()]), &a).await;
    let base = ok(d.wake_latest_id().await);
    let wakes = |a: bool, after: i64| {
        let device = if a { &device_a.id } else { &device_b.id };
        d.wake_list_after(device, after, 200)
    };
    let expect_wake = |w: &[WakeRow]| {
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].reason, DSC);
    };
    let mut previous = (base, base);
    let r = ok(d.deployment_approve(&t, dep1.version, false, &a).await);
    assert!(matches!(r, DA::Approved(_)));
    let (wa, wb) = (
        ok(wakes(true, previous.0).await),
        ok(wakes(false, previous.1).await),
    );
    expect_wake(&wa);
    expect_wake(&wb);
    previous = (wa[0].id, wb[0].id);
    let r = ok(d.deployment_approve(&t, dep2.version, true, &a).await);
    assert!(matches!(r, DA::Approved(_)));
    let (wa, wb) = (
        ok(wakes(true, previous.0).await),
        ok(wakes(false, previous.1).await),
    );
    expect_wake(&wa);
    expect_wake(&wb);
    previous = (wa[0].id, wb[0].id);
    let r = ok(d.deployment_promote(&t, dep1.version).await);
    assert!(matches!(r, DP::Promoted(_)));
    let (wa, wb) = (
        ok(wakes(true, previous.0).await),
        ok(wakes(false, previous.1).await),
    );
    expect_wake(&wa);
    expect_wake(&wb);
    // Promoting the already-active deployment does not wake again.
    let r = ok(d.deployment_promote(&t, dep1.version).await);
    assert!((matches!(r, DP::Promoted(_))) && (ok(wakes(true, wa[0].id).await).is_empty()));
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
    let now = tsp("2026-03-01T00:00:00Z");
    let at = |m: i64| now.add_minutes(m);
    let cc = |c| d.apple_certificate_create(c);
    let cert = ok(cc(NewAppleIssuedCertificate {
        id: "apple-cert-device-1".into(),
        tenant_id: t.clone(),
        device_id: None,
        serial: format!("apple-serial-{}", tid()),
        issuer_id: "apple-issuer".into(),
        certificate_chain_pem: "-----BEGIN CERTIFICATE-----\ntest\n-----END CERTIFICATE-----"
            .into(),
        issued_at: now,
        expires_at: now.add_days(365),
    })
    .await);
    assert!(cert.device_id.is_none() && cert.revoked_at.is_none());
    let auth = |id: &str, udid: &str, cert: &str, at| AppleAuthenticateInput {
        enrollment_id: Some("enroll-1".into()),
        device_name: Some("Bob iPad".into()),
        model: Some("iPad14,3".into()),
        model_identifier: Some("iPad14,3".into()),
        product_name: Some("iPad Pro".into()),
        os_version: Some("18.1".into()),
        build_version: Some("22B83".into()),
        serial_number: Some("SER-ONE".into()),
        ..aauth(&t, id, udid, cert, at)
    };
    let au = |c| d.apple_device_authenticate(c);
    let d1 = "apple-dev-1";
    let d2 = "apple-dev-2";
    let first = ok(au(auth(d1, "UDID-APPLE-1", &cert.id, now)).await);
    assert!(first.id == d1 && first.tenant_id == t);
    assert!(first.udid == "UDID-APPLE-1" && first.enrollment_id.as_deref() == Some("enroll-1"));
    assert!(first.serial_number.as_deref() == Some("SER-ONE"));
    assert!(first.device_name.as_deref() == Some("Bob iPad"));
    assert!(first.model.as_deref() == Some("iPad14,3"));
    assert!(first.model_identifier.as_deref() == Some("iPad14,3"));
    assert!(first.product_name.as_deref() == Some("iPad Pro"));
    assert!(first.os_version.as_deref() == Some("18.1"));
    assert!(first.build_version.as_deref() == Some("22B83") && first.supervised.is_none());
    assert_eq!(
        (
            first.state,
            first.certificate_id.as_ref(),
            first.facts.as_str()
        ),
        (AE, Some(&cert.id), "{}")
    );
    assert!(first.topic.is_none() && first.push_token.is_none() && first.push_magic.is_none());
    assert!(first.unlock_token.is_none() && first.bootstrap_token.is_none());
    assert!(first.manifest_token.is_none() && first.last_check_in_at == Some(now));
    assert!((first.enrolled_at.is_none()) && (first.unenrolled_at.is_none()));
    assert!(first.created_at == now);
    // Authenticate binds an existing issued certificate to the device.
    let bound = need(d.apple_certificate_get(&t, &cert.id).await);
    assert_eq!(bound.device_id.as_deref(), Some(d1));
    let get = |id: &'static str| d.apple_device_get(&t, id);
    let by_udid = |udid: &'static str| d.apple_device_get_by_udid(&t, udid);
    let get_dev = async |id: &'static str| need(d.apple_device_get(&t, id).await);
    assert_eq!(ok(get(d1).await), Some(first.clone()));
    assert_eq!(ok(by_udid("UDID-APPLE-1").await), Some(first.clone()));
    assert!(ok(d.apple_device_get_by_certificate(&cert.id).await) == Some(first.clone()));
    assert_eq!(ok(get("missing").await), None);
    assert_eq!(ok(by_udid("MISSING").await), None);
    let set_supervised = |id, v, at| d.apple_device_set_supervised(&t, id, v, at);
    let set_bootstrap = |id, token, at| d.apple_device_set_bootstrap_token(&t, id, token, at);
    let token_update = |id, input| d.apple_device_token_update(&t, id, input);
    let now2 = at(1);
    let input = AppleTokenUpdateInput {
        unlock_token: Some(vec![9, 9, 9]),
        awaiting_configuration: Some(false),
        ..atok(
            "com.apple.mgmt.External.topic",
            vec![1, 2, 3, 4],
            "magic-1",
            now2,
        )
    };
    let en = need(token_update(d1, input).await);
    assert!(en.state == AED && en.enrolled_at == Some(now2));
    assert!(en.last_check_in_at == Some(now2) && en.supervised.is_none());
    assert_eq!(en.topic.as_deref(), Some("com.apple.mgmt.External.topic"));
    assert!(en.push_token.as_deref() == Some(&[1u8, 2, 3, 4][..]));
    assert!(en.push_magic.as_deref() == Some("magic-1"));
    assert_eq!(en.unlock_token.as_deref(), Some([9u8, 9, 9].as_slice()));
    let now_s = now2.add_seconds(1);
    assert!(ok(set_supervised(d1, true, now_s).await));
    let s = get_dev(d1).await;
    assert!(s.supervised == Some(true) && s.last_check_in_at == Some(now_s));
    assert!(ok(set_supervised(d1, false, now_s).await));
    assert_eq!(get_dev(d1).await.supervised, Some(false));
    assert!(!ok(set_supervised("missing", true, now_s).await));
    let mu = atok("topic", vec![1], "magic", now2);
    assert_eq!(ok(token_update("missing", mu).await), None);
    let second = ok(au(AppleAuthenticateInput {
        enrollment_id: Some("enroll-2".into()),
        device_name: Some("Alice iPhone".into()),
        model: Some("iPhone15,2".into()),
        product_name: Some("iPhone".into()),
        os_version: Some("18.0".into()),
        serial_number: Some("SER-ABC".into()),
        ..aauth(&t, d2, "UDID-APPLE-2", "cert-other", now2)
    })
    .await);
    assert!(second.id == d2 && second.state == AE);
    assert_eq!(ok(d.apple_device_count(&t).await), 2);
    let list = |state, search, limit, cursor| {
        d.apple_device_list(
            &t,
            AppleDeviceFilter {
                state,
                search,
                limit,
                cursor,
            },
        )
    };
    let page1 = ok(list(None, None, 1, None).await);
    assert!(page1.items.len() == 1 && page1.items[0].id == d1);
    assert_eq!(page1.next_cursor.as_deref(), Some(d1));
    let page2 = ok(list(None, None, 1, page1.next_cursor.clone()).await);
    assert!((page2.items.len() == 1 && page2.items[0].id == d2) && (page2.next_cursor.is_none()));
    for search in ["aLiCe", "ser-abc"] {
        let p = ok(list(None, Some(search.into()), 10, None).await);
        assert!(p.items.len() == 1 && p.items[0].id == d2);
    }
    for (state, expected) in [(AE, d2), (AED, d1)] {
        let p = ok(list(Some(state), None, 10, None).await);
        assert_eq!((p.items.len(), p.items[0].id.as_str()), (1, expected));
    }
    let now3 = at(3);
    assert!(ok(set_bootstrap(d1, Some(vec![7, 8]), now3).await));
    let u = get_dev(d1).await;
    assert!(u.bootstrap_token.as_deref() == Some([7u8, 8].as_slice()));
    assert!(u.last_check_in_at == Some(now3));
    assert!(!ok(set_bootstrap("missing", Some(vec![7]), now3).await));
    assert!(ok(set_bootstrap(d1, None, now3).await));
    assert_eq!(get_dev(d1).await.bootstrap_token, None);
    let now4 = at(4);
    let manifest = sha("apple-manifest-1");
    assert!(ok(d
        .apple_device_set_facts(&t, d1, "{\"os\":\"18.1\"}", Some(&manifest), now4)
        .await));
    let u = get_dev(d1).await;
    assert!(u.facts == "{\"os\":\"18.1\"}" && u.manifest_token == Some(manifest));
    assert_eq!(u.last_check_in_at, Some(now4));
    assert!(!ok(d
        .apple_device_set_facts(&t, "missing", "{}", None, now4)
        .await));
    let now5 = at(5);
    let manifest2 = sha("apple-manifest-2");
    assert!(ok(d
        .apple_device_set_manifest(&t, d1, &manifest2, now5)
        .await));
    assert_eq!(get_dev(d1).await.manifest_token, Some(manifest2.clone()));
    assert!(!ok(d
        .apple_device_set_manifest(&t, "missing", &manifest2, now5)
        .await));
    let now6 = at(6);
    assert!(ok(d.apple_device_touch(&t, d1, now6).await));
    assert_eq!(get_dev(d1).await.last_check_in_at, Some(now6));
    assert!(!ok(d.apple_device_touch(&t, "missing", now6).await));
    assert!(ok(d.apple_device_clear_push(&t, d1).await));
    let c = get_dev(d1).await;
    assert!(c.topic.is_none() && c.push_token.is_none() && c.push_magic.is_none());
    assert_eq!(c.unlock_token.as_ref(), Some(&vec![9, 9, 9]));
    assert!(!ok(d.apple_device_clear_push(&t, "missing").await));
    // State transitions and checkout.
    let set_state = |id, state, at| d.apple_device_set_state(&t, id, state, at);
    let now7 = at(7);
    let unr = need(set_state(d1, AU, now7).await);
    assert!(unr.state == AU && unr.unenrolled_at.is_none());
    let now8 = at(8);
    let un = need(set_state(d1, AUN, now8).await);
    assert!(un.state == AUN && un.unenrolled_at == Some(now8));
    assert_eq!(ok(set_state("missing", AR, now8).await), None);
    let checkout = |id, at| d.apple_device_checkout(&t, id, at);
    let co = need(checkout(d2, now8).await);
    assert!(co.state == AUN && co.unenrolled_at == Some(now8));
    assert!(co.last_check_in_at == Some(now8) && co.topic.is_none());
    assert_eq!(ok(d.apple_device_count(&t).await), 0);
    assert_eq!(ok(checkout("missing", now8).await), None);
    // Re-authentication resets enrollment state but preserves id and created_at.
    let now9 = at(9);
    let rea = AppleAuthenticateInput {
        enrollment_id: Some("enroll-1b".into()),
        device_name: Some("Bob iPad 2".into()),
        model: Some("iPad14,3".into()),
        os_version: Some("18.2".into()),
        serial_number: Some("SER-ONE".into()),
        ..aauth(
            &t,
            "should-not-be-used",
            "UDID-APPLE-1",
            "cert-reenroll",
            now9,
        )
    };
    let re = ok(au(rea).await);
    assert!(re.id == d1 && re.created_at == now && re.state == AE);
    assert!(re.certificate_id.as_deref() == Some("cert-reenroll"));
    assert!(re.enrollment_id.as_deref() == Some("enroll-1b"));
    assert!(re.device_name.as_deref() == Some("Bob iPad 2"));
    assert!(re.os_version.as_deref() == Some("18.2"));
    assert!(re.model_identifier.is_none() && re.product_name.is_none() && re.facts == "{}");
    assert!(re.manifest_token.is_none() && re.topic.is_none() && re.push_token.is_none());
    assert!(re.push_magic.is_none() && re.unlock_token.is_none() && re.bootstrap_token.is_none());
    assert!((re.enrolled_at.is_none()) && (re.unenrolled_at.is_none()));
    assert!(re.last_check_in_at == Some(now9));
    assert_eq!(need(checkout(d1, at(10)).await).state, AUN);
    // User channels.
    let ct = at(20);
    let uc = |c| d.apple_user_channel_upsert(c);
    let channel = ok(uc(NewAppleUserChannel {
        enrollment_id: Some("enroll-1".into()),
        user_short_name: Some("bob".into()),
        user_long_name: Some("Bob iPad".into()),
        topic: Some("com.apple.mgmt.User.topic".into()),
        push_token: Some(vec![5, 6]),
        push_magic: Some("user-magic".into()),
        ..achan(&t, d1, "user-1", ct)
    })
    .await);
    assert!(channel.tenant_id == t && channel.device_id == d1 && channel.user_id == "user-1");
    assert!(channel.enrollment_id.as_deref() == Some("enroll-1"));
    assert!(channel.user_short_name.as_deref() == Some("bob"));
    assert!(channel.user_long_name.as_deref() == Some("Bob iPad") && channel.configured == false);
    assert_eq!(channel.topic.as_deref(), Some("com.apple.mgmt.User.topic"));
    assert!(channel.push_token.as_ref() == Some(&vec![5, 6]));
    assert!(channel.push_magic.as_deref() == Some("user-magic"));
    assert!(channel.updated_at == ct && channel.created_at == ct);
    let ct2 = ct.add_minutes(1);
    let updated = ok(uc(NewAppleUserChannel {
        enrollment_id: Some("enroll-1b".into()),
        user_short_name: Some("bobby".into()),
        user_long_name: Some("Bob iPad 2".into()),
        topic: Some("com.apple.mgmt.User.topic2".into()),
        push_token: Some(vec![5, 6, 7]),
        push_magic: Some("user-magic-2".into()),
        configured: true,
        ..achan(&t, d1, "user-1", ct2)
    })
    .await);
    let ch = &updated;
    assert!(ch.created_at == ct && ch.updated_at == ct2 && ch.configured);
    assert!(ch.enrollment_id.as_deref() == Some("enroll-1b"));
    assert!(ch.user_short_name.as_deref() == Some("bobby"));
    assert!(ch.user_long_name.as_deref() == Some("Bob iPad 2"));
    assert!(ch.topic.as_deref() == Some("com.apple.mgmt.User.topic2"));
    assert!(ch.push_token.as_ref() == Some(&vec![5, 6, 7]));
    assert!(ch.push_magic.as_deref() == Some("user-magic-2"));
    let sc = NewAppleUserChannel {
        user_short_name: Some("alice".into()),
        ..achan(&t, d1, "user-2", ct2)
    };
    ok(uc(sc).await);
    let channels = ok(d.apple_user_channel_list(&t, d1).await);
    assert!(channels.len() == 2 && channels[0].user_id == "user-1");
    assert_eq!(channels[1].user_id, "user-2");
    let get_channel = |user: &'static str| d.apple_user_channel_get(&t, d1, user);
    assert_eq!(ok(get_channel("user-1").await), Some(updated));
    assert_eq!(ok(get_channel("missing").await), None);
    assert!(ok(d.apple_user_channel_clear_push(&t, d1, "user-1").await));
    let c = need(get_channel("user-1").await);
    assert!(c.topic.is_none() && c.push_token.is_none() && c.push_magic.is_none() && c.configured);
    assert!(!ok(d
        .apple_user_channel_clear_push(&t, d1, "missing")
        .await));
}

async fn test_apple_enrollment_scep(d: &dyn Depot) {
    let t = create_test_tenant(d, "Apple Enrollment").await;
    let n = tsp("2026-03-02T00:00:00Z");
    let tk = ubytes();
    let ec = |x| d.apple_enrollment_create(x);
    let eg = |x| d.apple_enrollment_get_by_token(x);
    let ed = || d.apple_enrollment_delete(&t, "apple-enrollment-1");
    let en = ok(ec(aenr(
        &t,
        "apple-enrollment-1",
        tk,
        n.add_days(7),
        Some(25),
        n,
    ))
    .await);
    assert!(en.id == "apple-enrollment-1" && en.tenant_id == t);
    assert_eq!(en.token_sha256.as_slice(), tk.as_slice());
    assert_eq!((en.expires_at, en.max_devices), (n.add_days(7), Some(25)));
    assert_eq!(en.created_at, n);
    assert_eq!(ok(eg(&tk).await), Some(en));
    let missing = ubytes();
    assert_eq!(ok(eg(&missing).await), None);
    assert!((ok(ed().await)) && (!ok(ed().await)));
    assert_eq!(ok(eg(&tk).await), None);
    let sc = |x| d.apple_scep_challenge_create(x);
    let sg = |c, at| d.apple_scep_challenge_consume(c, at);
    let challenge = ubytes();
    let ex = n.add_minutes(10);
    ok(sc(ascep(&t, challenge, "apple-enrollment-1", ex, n)).await);
    let r = need(sg(&challenge, n).await);
    assert_eq!(r.challenge_sha256.as_slice(), challenge.as_slice());
    assert!(r.tenant_id == t && r.enrollment_id == "apple-enrollment-1");
    assert_eq!((r.expires_at, r.consumed_at), (ex, Some(n)));
    assert_eq!(r.created_at, n);
    assert_eq!(ok(sg(&challenge, n.add_seconds(1)).await), None);
    let expired = ubytes();
    ok(sc(ascep(
        &t,
        expired,
        "apple-enrollment-1",
        n.add_minutes(-1),
        n.add_minutes(-2),
    ))
    .await);
    assert_eq!(ok(sg(&expired, n).await), None);
    let unknown = ubytes();
    assert_eq!(ok(sg(&unknown, n).await), None);
}

async fn test_apple_ca_certs(d: &dyn Depot) {
    let t = create_test_tenant(d, "Apple CA").await;
    let n = tsp("2026-03-03T00:00:00Z");
    assert_eq!(ok(d.apple_ca_current(&t).await), None);
    assert!(ok(d.apple_ca_history(&t).await).is_empty());
    let ac = |x| d.apple_ca_add(x);
    let first = ok(ac(aca(
        &t,
        "issuer-1",
        1,
        "-----BEGIN CERTIFICATE-----\nca1\n-----END CERTIFICATE-----",
        "apple-ca-key-1",
        n,
        n.add_days(365),
    ))
    .await);
    assert!((first.generation, first.is_current, first.retired_at) == (1, true, None));
    assert_eq!(ok(d.apple_ca_current(&t).await), Some(first));
    let n2 = n.add_days(30);
    let second = ok(ac(aca(
        &t,
        "issuer-2",
        2,
        "-----BEGIN CERTIFICATE-----\nca2\n-----END CERTIFICATE-----",
        "apple-ca-key-2",
        n2,
        n2.add_days(365),
    ))
    .await);
    assert!((second.generation, second.is_current, second.retired_at) == (2, true, None));
    assert_eq!(ok(d.apple_ca_current(&t).await), Some(second.clone()));
    let h = ok(d.apple_ca_history(&t).await);
    assert_eq!(h.len(), 2);
    assert_eq!(h[0], second);
    assert!((h[1].generation, h[1].is_current, h[1].retired_at) == (1, false, Some(n2)));
    let serial = format!("apple-cert-serial-{}", tid());
    let c = ok(d
        .apple_certificate_create(NewAppleIssuedCertificate {
            id: "apple-cert-1".into(),
            tenant_id: t.clone(),
            device_id: None,
            serial: serial.clone(),
            issuer_id: "issuer-2".into(),
            certificate_chain_pem: "-----BEGIN CERTIFICATE-----\ndev\n-----END CERTIFICATE-----"
                .to_owned(),
            issued_at: n2,
            expires_at: n2.add_days(90),
        })
        .await);
    assert!(c.device_id.is_none() && c.revoked_at.is_none());
    assert!(ok(d.apple_certificate_find_by_serial(&serial).await) == Some(c.clone()));
    assert!(ok(d.apple_certificate_find_by_serial("missing-serial").await) == None);
    assert!(ok(d.apple_certificate_get(&t, "apple-cert-1").await) == Some(c));
    assert_eq!(ok(d.apple_certificate_get(&t, "missing").await), None);
    let bind = |id, dev| d.apple_certificate_bind_device(&t, id, dev);
    assert!(ok(bind("apple-cert-1", "apple-device-a").await));
    assert_eq!(
        need(d.apple_certificate_get(&t, "apple-cert-1").await).device_id,
        Some("apple-device-a".into())
    );
    assert!(!ok(bind("missing", "apple-device-a").await));
    let n3 = n2.add_days(1);
    let revoke = |dev| d.apple_certificate_revoke_for_device(&t, dev, n3);
    assert_eq!(ok(revoke("apple-device-a").await), 1);
    assert_eq!(ok(revoke("apple-device-a").await), 0);
    assert!(need(d.apple_certificate_get(&t, "apple-cert-1").await).revoked_at == Some(n3));
    assert_eq!(ok(revoke("other-device").await), 0);
}

async fn test_apple_commands(d: &dyn Depot) {
    let t = create_test_tenant(d, "Apple Commands").await;
    let n = tsp("2026-03-04T00:00:00Z");
    let did = "apple-device-commands";
    let q = |c| d.apple_command_queue(c);
    let nx = |at| d.apple_command_next(&t, did, at);
    let cmp = |id, out, res, at| d.apple_command_complete(&t, id, out, res, at);
    let first = ok(q(acmd(&t, did, "apple-cmd-1", "InstalledApplicationList", n)).await);
    assert!(first.state == "queued" && first.delivered_at.is_none());
    assert!(first.acknowledged_at.is_none() && first.result.is_none());
    let mut user = acmd(&t, did, "apple-cmd-user", "UserList", n.add_seconds(-1));
    user.user_id = Some("user-1".into());
    let uc = ok(q(user).await);
    assert_eq!(uc.user_id.as_deref(), Some("user-1"));
    let mut second = acmd(
        &t,
        did,
        "apple-cmd-2",
        "DeviceInformation",
        n.add_seconds(1),
    );
    second.payload = "{\"queries\":[]}".into();
    assert_eq!(ok(q(second).await).id, "apple-cmd-2");
    let n2 = n.add_minutes(1);
    let del = need(nx(n2).await);
    assert!(del.id == "apple-cmd-1" && del.state == "delivered");
    assert!(del.delivered_at == Some(n2) && del.acknowledged_at.is_none());
    assert_eq!(ok(nx(n2).await).map(|c| c.id), Some("apple-cmd-2".into()));
    assert_eq!(ok(nx(n2).await), None);
    let n3 = n.add_minutes(2);
    assert!(ok(cmp(
        "apple-cmd-1",
        "acknowledged",
        Some("{\"ok\":true}"),
        n3
    )
    .await));
    assert!(!ok(cmp(
        "apple-cmd-1",
        "acknowledged",
        Some("{\"ok\":true}"),
        n3
    )
    .await));
    assert!(!ok(cmp("missing", "acknowledged", None, n3).await));
    let listed = ok(d.apple_command_list(&t, did).await);
    assert_eq!(
        listed.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        vec!["apple-cmd-user", "apple-cmd-1", "apple-cmd-2"]
    );
    let done = &listed[1];
    assert!(done.state == "acknowledged" && done.acknowledged_at == Some(n3));
    assert_eq!(done.result.as_deref(), Some("{\"ok\":true}"));
    assert_eq!(listed[2].state, "delivered");
}

async fn test_apple_command_not_now(d: &dyn Depot) {
    let t = create_test_tenant(d, "Apple Command NotNow").await;
    let a = Actor::Account {
        email: email("notnow-actor"),
    };
    let n = ts();
    let id = "act-apple-notnow";
    let ap = ok(d
        .apple_device_authenticate(aauth(
            &t,
            "apple-notnow-device",
            "UDID-NOTNOW",
            "cert-notnow",
            n,
        ))
        .await);
    cap(d, &t, id, &ap.id, "restart", n, &a).await;
    ok(
        d.apple_command_queue(acmd(&t, ap.id.clone(), id, "restart", n))
            .await,
    );
    let nx = |at| d.apple_command_next(&t, &ap.id, at);
    let cmp = |o, r, at| d.apple_command_complete(&t, id, o, r, at);
    let del = need(nx(n.add_seconds(1)).await);
    assert_eq!(del.state, "delivered");
    assert!(ok(cmp("NotNow", Some("[]"), n.add_seconds(2)).await));
    let cmds = ok(d.apple_command_list(&t, &ap.id).await);
    let cmd = cmds
        .into_iter()
        .find(|c| c.id == id)
        .expect("NotNow command");
    assert!(cmd.state == "queued" && cmd.acknowledged_at.is_none() && cmd.result.is_none());
    let act = gact(d, &t, &ap.id, id).await;
    assert!(act.delivered_at == Some(n.add_seconds(1)));
    assert!(act.acknowledged_at.is_none() && act.completed_at.is_none());
    assert!(act.failed_at.is_none() && act.error.is_none());
    let re = need(nx(n.add_seconds(3)).await);
    assert!(re.id == id && re.state == "delivered" && re.delivered_at == Some(n.add_seconds(3)));
    assert!(ok(cmp("Acknowledged", Some("{}"), n.add_seconds(4)).await));
    let act = gact(d, &t, &ap.id, id).await;
    assert!(act.acknowledged_at == Some(n.add_seconds(4)));
    assert!((act.completed_at == Some(n.add_seconds(4))) && (act.failed_at.is_none()));
}

async fn test_apple_apns_requests(d: &dyn Depot) {
    let t = create_test_tenant(d, "Apple APNs").await;
    let n = tsp("2026-03-05T00:00:00Z");
    let creator = account(&email("apple-apns-creator"));
    let ac = |x| d.apple_apns_request_create(x);
    let ag = |id| d.apple_apns_request_get(&t, id);
    let st = |id, s, pl, at| d.apple_apns_request_set_state(&t, id, s, pl, at);
    let cmp = |id, im| d.apple_apns_request_complete(&t, id, im);
    let created = ok(ac(NewAppleApnsRequest {
        csr_der: Some(vec![0x30, 0x82, 0x01]),
        link_id: Some("link-1".into()),
        poll_token: Some("poll-1".into()),
        verification_url: Some("https://example.test/verify".into()),
        ..apns(
            &t,
            "apple-apns-1",
            "apple-id-1",
            "encrypted-key",
            &creator,
            n,
        )
    })
    .await);
    assert!((created.state == "pending") && (created.created_by == creator));
    assert!(created.imported_by.is_none());
    assert_eq!(ok(ag("apple-apns-1").await), Some(created));
    assert_eq!(ok(ag("missing").await), None);
    assert!(ok(d.apple_apns_request_get(&tid(), "apple-apns-1").await) == None);
    let n2 = n.add_minutes(1);
    let wl = ok(ac(apns(
        &t,
        "apple-apns-2",
        "apple-id-2",
        "encrypted-key-2",
        &creator,
        n2,
    ))
    .await);
    assert_eq!(ok(ag("apple-apns-2").await), Some(wl));
    let listed = ok(d.apple_apns_request_list(&t).await);
    assert_eq!(
        listed.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        vec!["apple-apns-2", "apple-apns-1"]
    );
    let n3 = n.add_minutes(2);
    let plist = vec![0x3c, 0x70, 0x6c, 0x69, 0x73, 0x74, 0x2f, 0x3e];
    assert!(ok(st("apple-apns-1", "signed", Some(&plist), n3).await));
    assert!(!ok(st("missing", "denied", None, n3).await));
    let u = need(ag("apple-apns-1").await);
    assert!(u.state == "signed" && u.updated_at == n3);
    assert_eq!(u.plist.as_deref(), Some(plist.as_slice()));
    let n4 = n.add_minutes(3);
    let importer = account(&email("apple-apns-importer"));
    let import = AppleApnsImport {
        certificate_pem: "-----BEGIN CERTIFICATE-----".into(),
        topic: "com.apple.mgmt.External.topic".into(),
        fingerprint: "fingerprint-1".into(),
        not_before: n4.add_days(-1),
        not_after: n4.add_days(364),
        imported_by: importer.clone(),
        imported_at: n4,
    };
    assert!(ok(cmp("apple-apns-1", import.clone()).await));
    assert!(!ok(cmp("missing", import.clone()).await));
    let done = need(ag("apple-apns-1").await);
    assert_eq!(done.state, "imported");
    assert_eq!(
        (done.certificate_pem.as_ref(), done.topic.as_ref()),
        (Some(&import.certificate_pem), Some(&import.topic))
    );
    assert_eq!(done.fingerprint.as_ref(), Some(&import.fingerprint));
    assert!((done.not_before, done.not_after) == (Some(import.not_before), Some(import.not_after)));
    assert!((done.imported_by.as_ref() == Some(&importer)) && (done.completed_at == Some(n4)));
    assert!(done.updated_at == n4);
}

async fn test_apple_purge(d: &dyn Depot) {
    let o = email("apple-purge-owner");
    let t = tid();
    let n = ts();
    ok(d.tenant_create(tn(t.clone(), "Apple Purge", n), &o).await);
    let tk = ubytes();
    let ch = ubytes();
    let cert = ok(d
        .apple_certificate_create(NewAppleIssuedCertificate {
            id: "apple-purge-cert".into(),
            tenant_id: t.clone(),
            device_id: None,
            serial: format!("apple-purge-serial-{}", tid()),
            issuer_id: "apple-purge-issuer".into(),
            certificate_chain_pem: "chain".into(),
            issued_at: n,
            expires_at: n.add_days(30),
        })
        .await);
    let dev = "apple-purge-device";
    let enr = "apple-purge-enrollment";
    let mut au = aauth(&t, dev, "apple-purge-udid", cert.id.clone(), n);
    au.enrollment_id = Some(enr.into());
    au.device_name = Some("Purge Device".into());
    ok(d.apple_device_authenticate(au).await);
    let mut c = achan(&t, dev, "u", n);
    c.enrollment_id = Some(enr.into());
    c.user_short_name = Some("purge".into());
    c.topic = Some("topic".into());
    c.push_token = Some(vec![1]);
    c.push_magic = Some("magic".into());
    c.configured = true;
    ok(d.apple_user_channel_upsert(c).await);
    let ee = |x| d.apple_enrollment_create(x);
    let ss = |x| d.apple_scep_challenge_create(x);
    let ca = |x| d.apple_ca_add(x);
    let cq = |x| d.apple_command_queue(x);
    let ac = |x| d.apple_apns_request_create(x);
    ok(ee(aenr(&t, enr, tk, n.add_days(7), None, n)).await);
    ok(ss(ascep(&t, ch, enr, n.add_minutes(10), n)).await);
    let exp = n.add_days(365);
    ok(ca(aca(&t, "ca", 1, "ca-pem", "ca-key", n, exp)).await);
    ok(cq(acmd(&t, dev, "cmd", "DeviceInformation", n)).await);
    ok(ac(apns(&t, "apns", "id", "key", &account(&o), n)).await);
    assert!(matches!(
        ok(d.tenant_delete(&t, &o).await),
        TenantDelete::Deleted(_)
    ));
    let future = ts().add_days(31);
    assert!(ok(d.tenant_claim_purge(future, 10_000).await).contains(&t));
    assert!(ok(d.tenant_purge_finish(&t).await));
    assert_eq!(ok(d.apple_device_get(&t, dev).await), None);
    assert!(ok(d.apple_device_get_by_udid(&t, "apple-purge-udid").await) == None);
    let f = AppleDeviceFilter {
        state: None,
        search: None,
        limit: 10,
        cursor: None,
    };
    assert!(ok(d.apple_device_list(&t, f).await).items.is_empty());
    assert_eq!(ok(d.apple_device_count(&t).await), 0);
    assert!(ok(d.apple_user_channel_list(&t, dev).await).is_empty());
    assert_eq!(ok(d.apple_enrollment_get_by_token(&tk).await), None);
    assert_eq!(ok(d.apple_scep_challenge_consume(&ch, n).await), None);
    assert_eq!(ok(d.apple_ca_current(&t).await), None);
    assert_eq!(ok(d.apple_ca_history(&t).await), Vec::new());
    assert_eq!(ok(d.apple_certificate_get(&t, &cert.id).await), None);
    assert!(ok(d.apple_command_list(&t, dev).await).is_empty());
    assert!(ok(d.apple_apns_request_list(&t).await).is_empty());
}
