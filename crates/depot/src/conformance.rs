//! Shared conformance suite for every `Depot` backend.
//!
//! SQLite runs this in memory and MySQL runs it when `MATTRAX_TEST_MYSQL_URL`
//! is configured. Each case creates fresh unique identifiers so the suite can
//! be run repeatedly against the same database.

mod auth;
mod concurrency;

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
    Actor, Clock, Deployment, DeploymentStatus, DeploymentVersion, Email, Envelope, FileInfo,
    Identifier, Issue, LoginId, SecretName, SecretRef, SessionId, SessionKind, SessionPrincipal,
    Sha256, SystemClock, SystemEntropy, TenantId, Timestamp, TokenId,
};

use crate::apple::{
    AppleApnsImport, AppleAuthenticateInput, AppleAuthenticateOutcome, AppleCertificateBinding,
    AppleDeviceFilter, AppleDeviceRecord, AppleDeviceState, AppleDeviceStateUpdate,
    AppleTokenUpdateInput, NewAppleApnsRequest, NewAppleCa, NewAppleCommand, NewAppleEnrollment,
    NewAppleIssuedCertificate, NewAppleScepChallenge, NewAppleUserChannel,
};
use crate::services::{
    NewServiceOutboxRow, ServiceOutboxKind, ServiceOutboxState, TenantServiceLink,
    TenantServiceLinkStatus,
};
use crate::{
    Caller, CertificateActivate, CertificateKind, CertificateLookup, CertificatePending,
    DeploymentApprove, DeploymentCreate, DeploymentPromote, Depot, DeviceActionCancelOutcome,
    DeviceActionCreateOutcome, DeviceDeleteOutcome, DeviceFilter, DevicePlatform, DeviceRecord,
    DeviceState, DeviceSyncUpdate, EnrollmentCompleteOutcome, EnrollmentCompletion, LoginVerify,
    NewDeployment, NewDeviceAction, NewEnrollmentSession, NewEnrollmentToken, NewIssuedCertificate,
    NewLogin, NewSession, NewTenant, NextSessionTokens, Page, RefreshProof, SessionRefresh,
    TenantCreate, TenantDelete, TenantRestore,
};

fn test_now() -> Timestamp {
    SystemClock.now()
}

pub(super) fn new_id<T: Identifier>() -> T {
    T::generate(&SystemClock, &SystemEntropy)
}

fn ok<T, E: fmt::Debug>(result: Result<T, E>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!("depot call failed: {error:?}"),
    }
}

fn some<T>(value: Option<T>, what: &str) -> T {
    match value {
        Some(value) => value,
        None => panic!("expected Some: {what}"),
    }
}

fn email(tag: &str) -> Email {
    let unique = new_id::<TenantId>();
    match Email::parse(format!("{tag}-{unique}@example.test")) {
        Ok(email) => email,
        Err(error) => panic!("invalid test email: {error}"),
    }
}

fn secret(name: &str) -> SecretName {
    match SecretName::parse(name) {
        Ok(name) => name,
        Err(error) => panic!("invalid test secret name: {error}"),
    }
}

fn sha(tag: &str) -> Sha256 {
    Sha256::from_bytes(tag.as_bytes())
}

fn version(value: u32) -> DeploymentVersion {
    match DeploymentVersion::new(value) {
        Ok(version) => version,
        Err(error) => panic!("invalid test deployment version: {error}"),
    }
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

/// Run every backend-independent depot test against `depot`.
pub async fn run(depot: &dyn Depot) {
    ok(depot.health().await);
    assert!(!depot.kind().is_empty());

    test_tenants(depot).await;
    test_tenant_list_active(depot).await;
    test_tenant_lifecycle(depot).await;
    test_tenant_email_limit(depot).await;
    test_login(depot).await;
    test_sessions(depot).await;
    test_deployments(depot).await;
    test_secret_versions_are_never_reused(depot).await;
    test_android_policies_and_domains(depot).await;
    test_tenant_sso_domains(depot).await;
    test_android_enrollment(depot).await;
    test_android_devices(depot).await;
    test_device_actions(depot).await;
    test_device_delete(depot).await;
    test_android_certificates(depot).await;
    test_android_pki_and_leases(depot).await;
    test_android_wake_rows(depot).await;
    test_android_cleanup(depot).await;
    test_android_deployment_wakes(depot).await;
    test_apple(depot).await;
    test_tenant_services(depot).await;
    test_tenant_active_device_count(depot).await;
    test_ephemeral_values(depot).await;
    auth::run(depot).await;
    concurrency::run(depot).await;
}

async fn test_tenants(depot: &dyn Depot) {
    let owner = email("tenant-owner");
    let other = email("tenant-other");
    let id = new_id::<TenantId>();
    let created_at = match Timestamp::parse("2026-01-02T03:04:05Z") {
        Ok(timestamp) => timestamp,
        Err(error) => panic!("invalid test timestamp: {error}"),
    };

    let created = ok(depot
        .tenant_create(
            NewTenant {
                id: id.clone(),
                name: "Acme".to_owned(),
                created_at,
            },
            &owner,
        )
        .await);
    let tenant = match created {
        TenantCreate::Created { tenant } => tenant,
        TenantCreate::EmailLimitReached { max } => panic!("unexpected limit: {max}"),
    };
    assert_eq!(tenant.id, id);
    assert_eq!(tenant.name, "Acme");
    assert_eq!(tenant.created_at, created_at);
    assert_eq!(tenant.active_deployment, None);
    assert_eq!(tenant.deleted_at, None);
    assert_eq!(tenant.restore_by, None);

    assert_eq!(ok(depot.tenant_get(&id).await), Some(tenant.clone()));
    assert_eq!(ok(depot.tenant_get_for(&owner, &id).await), Some(tenant));
    assert_eq!(ok(depot.tenant_get_for(&other, &id).await), None);
    let listed = ok(depot.tenant_list_for(&owner, false).await);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, id);
    assert!(ok(depot.tenant_list_for(&other, false).await).is_empty());
}

async fn test_tenant_list_active(depot: &dyn Depot) {
    let owner = email("active-list-owner");
    let id = new_id::<TenantId>();
    ok(depot
        .tenant_create(
            NewTenant {
                id: id.clone(),
                name: "Active List".to_owned(),
                created_at: test_now(),
            },
            &owner,
        )
        .await);
    let listed = ok(depot.tenant_list_active().await);
    assert!(listed.iter().any(|tenant| tenant.id == id));
    ok(depot.tenant_delete(&id, &owner).await);
    let listed = ok(depot.tenant_list_active().await);
    assert!(!listed.iter().any(|tenant| tenant.id == id));
}

async fn test_tenant_lifecycle(depot: &dyn Depot) {
    let owner = email("lifecycle-owner");
    let other = email("lifecycle-other");
    let id = new_id::<TenantId>();
    let now = test_now();
    ok(depot
        .tenant_create(
            NewTenant {
                id: id.clone(),
                name: "Lifecycle".to_owned(),
                created_at: now,
            },
            &owner,
        )
        .await);

    assert_eq!(
        ok(depot.tenant_delete(&id, &other).await),
        TenantDelete::NotFound
    );

    let deleted = match ok(depot.tenant_delete(&id, &owner).await) {
        TenantDelete::Deleted(tenant) => tenant,
        TenantDelete::NotFound => panic!("tenant should have been deleted"),
    };
    let deleted_at = some(deleted.deleted_at, "deleted_at");
    assert_eq!(deleted.restore_by, Some(deleted_at.add_days(30)));
    assert_eq!(deleted.id, id);

    assert_eq!(ok(depot.tenant_get(&id).await), None);
    assert_eq!(ok(depot.tenant_get_for(&owner, &id).await), None);
    assert!(ok(depot.tenant_list_for(&owner, false).await).is_empty());
    let with_deleted = ok(depot.tenant_list_for(&owner, true).await);
    assert_eq!(with_deleted.len(), 1);
    assert_eq!(with_deleted[0].id, id);
    assert_eq!(with_deleted[0].deleted_at, Some(deleted_at));
    assert_eq!(with_deleted[0].restore_by, Some(deleted_at.add_days(30)));

    assert_eq!(
        ok(depot.tenant_delete(&id, &owner).await),
        TenantDelete::NotFound
    );
    assert_eq!(
        ok(depot.tenant_restore(&id, &other).await),
        TenantRestore::NotFound
    );

    let restored = match ok(depot.tenant_restore(&id, &owner).await) {
        TenantRestore::Restored(tenant) => tenant,
        other => panic!("unexpected restore outcome: {other:?}"),
    };
    assert_eq!(restored.deleted_at, None);
    assert_eq!(restored.restore_by, None);
    assert_eq!(ok(depot.tenant_get(&id).await), Some(restored.clone()));
    assert_eq!(ok(depot.tenant_get_for(&owner, &id).await), Some(restored));
    assert_eq!(
        ok(depot.tenant_restore(&id, &owner).await),
        TenantRestore::NotDeleted
    );

    let purged = match ok(depot.tenant_delete(&id, &owner).await) {
        TenantDelete::Deleted(tenant) => tenant,
        TenantDelete::NotFound => panic!("tenant should have been deleted again"),
    };
    assert!(purged.deleted_at.is_some());
    let future = test_now().add_days(31);
    let claimed = ok(depot.tenant_claim_purge(future, 10_000).await);
    assert!(claimed.contains(&id));
    assert_eq!(
        ok(depot.tenant_restore(&id, &owner).await),
        TenantRestore::Expired
    );
    let claimed_again = ok(depot.tenant_claim_purge(future, 10_000).await);
    assert!(!claimed_again.contains(&id));
    assert!(ok(depot.tenant_purge_finish(&id).await));
    assert!(!ok(depot.tenant_purge_finish(&id).await));
    assert_eq!(ok(depot.tenant_get(&id).await), None);
    assert_eq!(ok(depot.tenant_get_for(&owner, &id).await), None);
    assert_eq!(
        ok(depot.tenant_restore(&id, &owner).await),
        TenantRestore::NotFound
    );
    assert!(
        ok(depot.tenant_list_for(&owner, true).await)
            .iter()
            .all(|tenant| tenant.id != id)
    );
}

async fn test_tenant_email_limit(depot: &dyn Depot) {
    let owner = email("limit-owner");
    let now = test_now();
    let mut created_ids = Vec::new();
    for index in 0..5 {
        let id = new_id::<TenantId>();
        let outcome = ok(depot
            .tenant_create(
                NewTenant {
                    id: id.clone(),
                    name: format!("Limit {index}"),
                    created_at: now,
                },
                &owner,
            )
            .await);
        assert!(matches!(outcome, TenantCreate::Created { .. }));
        created_ids.push(id);
    }
    let sixth = new_id::<TenantId>();
    assert_eq!(
        ok(depot
            .tenant_create(
                NewTenant {
                    id: sixth,
                    name: "Limit 5".to_owned(),
                    created_at: now,
                },
                &owner
            )
            .await),
        TenantCreate::EmailLimitReached { max: 5 }
    );

    assert!(matches!(
        ok(depot.tenant_delete(&created_ids[0], &owner).await),
        TenantDelete::Deleted(_)
    ));
    let seventh = new_id::<TenantId>();
    assert!(matches!(
        ok(depot
            .tenant_create(
                NewTenant {
                    id: seventh.clone(),
                    name: "Limit 6".to_owned(),
                    created_at: now,
                },
                &owner
            )
            .await),
        TenantCreate::Created { .. }
    ));
    assert_eq!(ok(depot.tenant_list_for(&owner, false).await).len(), 5);
    assert_eq!(ok(depot.tenant_list_for(&owner, true).await).len(), 6);
}

async fn test_login(depot: &dyn Depot) {
    let now = test_now();
    let address = email("login");
    let id = new_id::<LoginId>();
    ok(depot
        .login_create(NewLogin {
            id: id.clone(),
            email: address.clone(),
            code_hmac: [1; 32],
            created_at: now,
            expires_at: now.add_minutes(10),
        })
        .await);
    assert_eq!(
        ok(depot.login_verify(&id, &[2; 32]).await),
        LoginVerify::WrongCode { attempts_left: 4 }
    );
    assert_eq!(
        ok(depot.login_verify(&id, &[1; 32]).await),
        LoginVerify::Verified {
            email: address.clone(),
        }
    );
    assert_eq!(
        ok(depot.login_verify(&id, &[1; 32]).await),
        LoginVerify::Gone
    );

    let attempts_id = new_id::<LoginId>();
    ok(depot
        .login_create(NewLogin {
            id: attempts_id.clone(),
            email: email("login-attempts"),
            code_hmac: [3; 32],
            created_at: now,
            expires_at: now.add_minutes(10),
        })
        .await);
    for expected in [4u8, 3, 2, 1, 0] {
        assert_eq!(
            ok(depot.login_verify(&attempts_id, &[4; 32]).await),
            LoginVerify::WrongCode {
                attempts_left: expected,
            }
        );
    }
    assert_eq!(
        ok(depot.login_verify(&attempts_id, &[3; 32]).await),
        LoginVerify::Gone
    );

    let expired_id = new_id::<LoginId>();
    ok(depot
        .login_create(NewLogin {
            id: expired_id.clone(),
            email: email("login-expired"),
            code_hmac: [5; 32],
            created_at: now.add_minutes(-11),
            expires_at: now.add_minutes(-1),
        })
        .await);
    assert_eq!(
        ok(depot.login_verify(&expired_id, &[5; 32]).await),
        LoginVerify::Gone
    );
    assert_eq!(
        ok(depot.login_verify(&new_id::<LoginId>(), &[5; 32]).await),
        LoginVerify::Gone
    );
}

async fn test_sessions(depot: &dyn Depot) {
    let now = test_now();
    let address = email("session");
    let session_id = new_id::<SessionId>();
    let refresh_id = new_id::<TokenId>();
    let access_id = new_id::<TokenId>();
    let refresh_secret = [10u8; 32];
    let access_secret = [11u8; 32];
    let session_expires = now.add_days(30);
    ok(depot
        .session_create(NewSession {
            email: address.clone(),
            kind: SessionKind::OAuth,
            principal: SessionPrincipal::Account,
            client_id: "mttx-cli".to_owned(),
            scopes: String::new(),
            idp: None,
            session_id: session_id.clone(),
            refresh_id: Some(refresh_id.clone()),
            refresh_secret_sha256: Some(refresh_secret),
            access_id: Some(access_id.clone()),
            access_secret_sha256: Some(access_secret),
            created_at: now,
            session_expires_at: session_expires,
            access_expires_at: Some(now.add_minutes(15)),
        })
        .await);
    let access_info = some(ok(depot.token_get(&access_id).await), "access token info");
    assert_eq!(access_info.id, access_id);
    assert_eq!(
        some(
            ok(depot.token_authenticate(&access_id, &access_secret).await),
            "access token"
        ),
        Caller {
            email: address.clone(),
            session: session_id.clone(),
            scopes: Vec::new(),
        }
    );
    assert_eq!(
        ok(depot.token_authenticate(&access_id, &[99; 32]).await),
        None
    );

    let refresh_time = now.add_seconds(1);
    let next_refresh_id = new_id::<TokenId>();
    let next_refresh_secret = [12u8; 32];
    let next_access_id = new_id::<TokenId>();
    let next_access_secret = [13u8; 32];
    let proof = RefreshProof {
        refresh_id: refresh_id.clone(),
        secret_sha256: refresh_secret,
        now: refresh_time,
    };
    let next = NextSessionTokens {
        next_refresh_id: next_refresh_id.clone(),
        next_refresh_secret_sha256: next_refresh_secret,
        next_refresh_expires_at: session_expires,
        next_access_id: next_access_id.clone(),
        next_access_secret_sha256: next_access_secret,
        next_access_expires_at: refresh_time.add_minutes(15),
        now: refresh_time,
    };
    assert_eq!(
        ok(depot.session_refresh(proof.clone(), next).await),
        SessionRefresh::Rotated {
            email: address.clone(),
            session_id: session_id.clone(),
        }
    );
    assert_eq!(
        some(
            ok(depot
                .token_authenticate(&next_access_id, &next_access_secret)
                .await),
            "refreshed access token"
        ),
        Caller {
            email: address.clone(),
            session: session_id.clone(),
            scopes: Vec::new(),
        }
    );

    let reuse_proof = RefreshProof {
        refresh_id: refresh_id.clone(),
        secret_sha256: refresh_secret,
        now: refresh_time,
    };
    let dummy_next = NextSessionTokens {
        next_refresh_id: new_id::<TokenId>(),
        next_refresh_secret_sha256: [14; 32],
        next_refresh_expires_at: session_expires,
        next_access_id: new_id::<TokenId>(),
        next_access_secret_sha256: [15; 32],
        next_access_expires_at: refresh_time.add_minutes(15),
        now: refresh_time,
    };
    assert_eq!(
        ok(depot
            .session_refresh(reuse_proof.clone(), dummy_next.clone())
            .await),
        SessionRefresh::Reused
    );
    assert_eq!(
        ok(depot
            .token_authenticate(&next_access_id, &next_access_secret)
            .await),
        None
    );
    assert_eq!(
        ok(depot.token_authenticate(&access_id, &access_secret).await),
        None
    );
    assert_eq!(
        ok(depot
            .session_refresh(
                RefreshProof {
                    refresh_id: next_refresh_id,
                    secret_sha256: next_refresh_secret,
                    now: refresh_time,
                },
                dummy_next.clone(),
            )
            .await),
        SessionRefresh::Invalid
    );

    let revoke_session = new_id::<SessionId>();
    let revoke_refresh = new_id::<TokenId>();
    let revoke_access = new_id::<TokenId>();
    ok(depot
        .session_create(NewSession {
            email: address.clone(),
            kind: SessionKind::OAuth,
            principal: SessionPrincipal::Account,
            client_id: "mttx-cli".to_owned(),
            scopes: String::new(),
            idp: None,
            session_id: revoke_session.clone(),
            refresh_id: Some(revoke_refresh.clone()),
            refresh_secret_sha256: Some([20; 32]),
            access_id: Some(revoke_access.clone()),
            access_secret_sha256: Some([21; 32]),
            created_at: now,
            session_expires_at: session_expires,
            access_expires_at: Some(now.add_minutes(15)),
        })
        .await);
    assert!(!ok(depot
        .session_revoke(RefreshProof {
            refresh_id: revoke_refresh.clone(),
            secret_sha256: [22; 32],
            now,
        })
        .await));
    assert!(ok(depot.token_authenticate(&revoke_access, &[21; 32]).await).is_some());
    assert!(ok(depot
        .session_revoke(RefreshProof {
            refresh_id: revoke_refresh.clone(),
            secret_sha256: [20; 32],
            now,
        })
        .await));
    assert!(ok(depot
        .session_revoke(RefreshProof {
            refresh_id: revoke_refresh,
            secret_sha256: [20; 32],
            now,
        })
        .await));
    assert_eq!(
        ok(depot.token_authenticate(&revoke_access, &[21; 32]).await),
        None
    );

    let bad_secret_id = new_id::<TokenId>();
    let bad_secret_session = new_id::<SessionId>();
    ok(depot
        .session_create(NewSession {
            email: address.clone(),
            kind: SessionKind::OAuth,
            principal: SessionPrincipal::Account,
            client_id: "mttx-cli".to_owned(),
            scopes: String::new(),
            idp: None,
            session_id: bad_secret_session,
            refresh_id: Some(bad_secret_id.clone()),
            refresh_secret_sha256: Some([30; 32]),
            access_id: Some(new_id::<TokenId>()),
            access_secret_sha256: Some([31; 32]),
            created_at: now,
            session_expires_at: session_expires,
            access_expires_at: Some(now.add_minutes(15)),
        })
        .await);
    assert_eq!(
        ok(depot
            .session_refresh(
                RefreshProof {
                    refresh_id: bad_secret_id,
                    secret_sha256: [32; 32],
                    now,
                },
                dummy_next.clone(),
            )
            .await),
        SessionRefresh::Invalid
    );
    let expired_id = new_id::<TokenId>();
    ok(depot
        .session_create(NewSession {
            email: address.clone(),
            kind: SessionKind::OAuth,
            principal: SessionPrincipal::Account,
            client_id: "mttx-cli".to_owned(),
            scopes: String::new(),
            idp: None,
            session_id: new_id::<SessionId>(),
            refresh_id: Some(expired_id.clone()),
            refresh_secret_sha256: Some([33; 32]),
            access_id: Some(new_id::<TokenId>()),
            access_secret_sha256: Some([34; 32]),
            created_at: now.add_days(-31),
            session_expires_at: now.add_days(-1),
            access_expires_at: Some(now.add_days(-31)),
        })
        .await);
    assert_eq!(
        ok(depot
            .session_refresh(
                RefreshProof {
                    refresh_id: expired_id,
                    secret_sha256: [33; 32],
                    now,
                },
                dummy_next,
            )
            .await),
        SessionRefresh::Invalid
    );
}

async fn test_deployments(depot: &dyn Depot) {
    let owner = email("deploy-owner");
    let other = email("deploy-other");
    let tenant_id = new_id::<TenantId>();
    let now = test_now();
    ok(depot
        .tenant_create(
            NewTenant {
                id: tenant_id.clone(),
                name: "Deployments".to_owned(),
                created_at: now,
            },
            &owner,
        )
        .await);

    let file1 = sha("file-1");
    let file2 = sha("file-2");
    ok(depot
        .file_record(
            &tenant_id,
            &FileInfo {
                sha256: file1.clone(),
                size: 10,
            },
        )
        .await);
    ok(depot
        .file_record(
            &tenant_id,
            &FileInfo {
                sha256: file2.clone(),
                size: 20,
            },
        )
        .await);
    let missing_file = sha("missing-file");
    assert_eq!(
        ok(depot
            .missing_files(&tenant_id, &[file1.clone(), missing_file.clone()])
            .await),
        vec![missing_file.clone()]
    );
    assert!(ok(depot.missing_files(&tenant_id, &[]).await).is_empty());

    let secret1 = secret("secret-one");
    let secret2 = secret("secret-two");
    let envelope1 = envelope("cipher-1");
    let envelope2 = envelope("cipher-2");
    let envelope3 = envelope("cipher-3");
    let ref1 = SecretRef {
        name: secret1.clone(),
        version: 1,
    };
    let ref2 = SecretRef {
        name: secret2.clone(),
        version: 1,
    };
    let info1 = ok(depot.secret_create(&tenant_id, &secret1, &envelope1).await);
    assert_eq!(info1.name, secret1);
    assert_eq!(info1.version, 1);
    let info2 = ok(depot.secret_create(&tenant_id, &secret2, &envelope2).await);
    assert_eq!(info2.name, secret2);
    assert_eq!(info2.version, 1);
    let listed = ok(depot.secret_list(&tenant_id, false).await);
    assert_eq!(listed.len(), 2);
    assert!(
        listed
            .iter()
            .all(|info| info.latest_version == 1 && info.deleted_at.is_none())
    );

    let actor_owner = account(&owner);
    let actor_other = account(&other);

    let missing_secret = secret("missing-secret");
    let missing_ref = SecretRef {
        name: missing_secret,
        version: 1,
    };
    assert_eq!(
        ok(depot
            .deployment_create(
                &tenant_id,
                NewDeployment {
                    config: sha("config-bad-secret"),
                    message: Some("bad".to_owned()),
                    secrets: vec![ref1.clone(), missing_ref.clone()],
                    files: vec![file1.clone()],
                    accounts: vec![owner.clone()],
                    warnings: vec![],
                },
                &actor_owner,
            )
            .await),
        DeploymentCreate::MissingSecrets(vec![missing_ref])
    );

    let missing_a = sha("missing-a");
    let missing_b = sha("missing-b");
    assert_eq!(
        ok(depot
            .deployment_create(
                &tenant_id,
                NewDeployment {
                    config: sha("config-bad-file"),
                    message: None,
                    secrets: vec![ref1.clone()],
                    files: vec![missing_b.clone(), file1.clone(), missing_a.clone()],
                    accounts: vec![owner.clone()],
                    warnings: vec![],
                },
                &actor_owner,
            )
            .await),
        DeploymentCreate::MissingFiles(vec![missing_a, missing_b])
    );

    let dep1 = match ok(depot
        .deployment_create(
            &tenant_id,
            NewDeployment {
                config: sha("config-1"),
                message: Some("one".to_owned()),
                secrets: vec![ref1.clone()],
                files: vec![file1.clone()],
                accounts: vec![owner.clone(), other.clone()],
                warnings: vec![],
            },
            &actor_owner,
        )
        .await)
    {
        DeploymentCreate::Created(deployment) => deployment,
        other => panic!("unexpected create outcome: {other:?}"),
    };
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

    let detail = some(
        ok(depot.deployment_get(&tenant_id, version(1)).await),
        "deployment 1",
    );
    assert_eq!(detail.deployment, dep1);
    assert_eq!(detail.secrets, vec![ref1.clone()]);
    assert_eq!(
        detail.files,
        vec![FileInfo {
            sha256: file1.clone(),
            size: 10,
        }]
    );
    assert_eq!(
        ok(depot.deployment_secrets(&tenant_id, version(1)).await),
        vec![(ref1.clone(), envelope1.clone())]
    );
    assert_eq!(
        ok(depot.deployment_config(&tenant_id, version(1)).await),
        Some(sha("config-1"))
    );
    assert_eq!(
        ok(depot.deployment_config(&tenant_id, version(99)).await),
        None
    );
    assert_eq!(
        ok(depot.deployment_get(&tenant_id, version(99)).await),
        None
    );
    assert!(ok(depot.deployment_secrets(&tenant_id, version(99)).await).is_empty());

    let info3 = ok(depot.secret_create(&tenant_id, &secret1, &envelope3).await);
    assert_eq!(info3.name, secret1);
    assert_eq!(info3.version, 2);
    assert_eq!(
        ok(depot.secret_version_get(&tenant_id, &secret1, 1).await),
        Some(envelope1.clone())
    );
    assert_eq!(
        ok(depot.secret_version_get(&tenant_id, &secret1, 2).await),
        Some(envelope3.clone())
    );
    assert_eq!(
        ok(depot.secret_version_get(&tenant_id, &secret1, 99).await),
        None
    );
    assert_eq!(
        ok(depot.deployment_secrets(&tenant_id, version(1)).await),
        vec![(ref1.clone(), envelope1.clone())]
    );
    let ref1_v2 = SecretRef {
        name: secret1.clone(),
        version: 2,
    };
    assert_eq!(
        ok(depot
            .deployment_create(
                &tenant_id,
                NewDeployment {
                    config: sha("config-stale"),
                    message: None,
                    secrets: vec![ref1.clone()],
                    files: Vec::new(),
                    accounts: vec![owner.clone()],
                    warnings: vec![],
                },
                &actor_owner,
            )
            .await),
        DeploymentCreate::StaleSecrets(vec![ref1.clone()])
    );
    assert_eq!(
        ok(depot.secret_list(&tenant_id, false).await)
            .into_iter()
            .find(|info| info.name == secret1)
            .map(|info| info.latest_version),
        Some(2)
    );

    let stored_warning = Issue {
        code: "apns-topic-change".to_owned(),
        pointer: "/tenant/apple/apns/certificate".to_owned(),
        message: "the APNs topic changed".to_owned(),
    };
    match ok(depot
        .deployment_create(
            &tenant_id,
            NewDeployment {
                config: sha("config-2"),
                message: Some("two".to_owned()),
                secrets: vec![ref1_v2.clone(), ref2.clone()],
                files: vec![file1.clone(), file2.clone()],
                accounts: vec![owner.clone()],
                warnings: vec![stored_warning.clone()],
            },
            &actor_owner,
        )
        .await)
    {
        DeploymentCreate::Created(deployment) => {
            assert_eq!(deployment.version, version(2));
            assert_eq!(deployment.warnings, vec![stored_warning.clone()]);
        }
        other => panic!("unexpected create outcome: {other:?}"),
    }
    match ok(depot
        .deployment_create(
            &tenant_id,
            NewDeployment {
                config: sha("config-3"),
                message: None,
                secrets: Vec::new(),
                files: Vec::new(),
                accounts: vec![other.clone()],
                warnings: vec![],
            },
            &actor_owner,
        )
        .await)
    {
        DeploymentCreate::Created(deployment) => assert_eq!(deployment.version, version(3)),
        other => panic!("unexpected create outcome: {other:?}"),
    }

    let page1 = ok(depot
        .deployment_list(
            &tenant_id,
            Page {
                limit: 2,
                cursor: None,
            },
        )
        .await);
    assert_eq!(page1.active, None);
    assert_eq!(
        page1
            .items
            .iter()
            .map(|deployment| deployment.version)
            .collect::<Vec<_>>(),
        vec![version(3), version(2)]
    );
    assert_eq!(page1.next_cursor, Some(version(2)));
    let page2 = ok(depot
        .deployment_list(
            &tenant_id,
            Page {
                limit: 2,
                cursor: Some(version(2)),
            },
        )
        .await);
    assert_eq!(page2.active, None);
    assert_eq!(
        page2
            .items
            .iter()
            .map(|deployment| deployment.version)
            .collect::<Vec<_>>(),
        vec![version(1)]
    );
    assert_eq!(page2.next_cursor, None);

    let approved1 = match ok(depot
        .deployment_approve(&tenant_id, version(1), false, &actor_owner)
        .await)
    {
        DeploymentApprove::Approved(deployment) => deployment,
        other => panic!("unexpected approve outcome: {other:?}"),
    };
    assert_eq!(approved1.version, version(1));
    assert_eq!(approved1.status, DeploymentStatus::Approved);
    assert!(approved1.active);
    assert!(approved1.approved_at.is_some());
    assert_eq!(approved1.approved_by, Some(actor_owner.clone()));
    let tenant = some(
        ok(depot.tenant_get_for(&owner, &tenant_id).await),
        "owner tenant",
    );
    assert_eq!(tenant.active_deployment, Some(version(1)));
    assert!(ok(depot.tenant_get_for(&other, &tenant_id).await).is_some());

    match ok(depot
        .deployment_approve(&tenant_id, version(2), false, &actor_owner)
        .await)
    {
        DeploymentApprove::Warnings(warnings) => {
            assert_eq!(warnings.len(), 2);
            assert_eq!(warnings[0], stored_warning);
            assert_eq!(warnings[1].code, "stale-base");
        }
        other => panic!("unexpected approve outcome: {other:?}"),
    }
    let still_pending = some(
        ok(depot.deployment_get(&tenant_id, version(2)).await),
        "deployment 2",
    );
    assert_eq!(still_pending.deployment.status, DeploymentStatus::Pending);
    assert!(!still_pending.deployment.active);
    assert_eq!(
        some(
            ok(depot.tenant_get_for(&other, &tenant_id).await),
            "other still has access"
        )
        .active_deployment,
        Some(version(1))
    );

    let approved2 = match ok(depot
        .deployment_approve(&tenant_id, version(2), true, &actor_owner)
        .await)
    {
        DeploymentApprove::Approved(deployment) => deployment,
        other => panic!("unexpected force approve outcome: {other:?}"),
    };
    assert_eq!(approved2.version, version(2));
    assert!(approved2.active);
    assert_eq!(approved2.base, None);
    assert_eq!(approved2.warnings.len(), 2);
    assert_eq!(approved2.warnings[0], stored_warning);
    assert_eq!(approved2.warnings[1].code, "stale-base");
    assert_eq!(ok(depot.tenant_get_for(&other, &tenant_id).await), None);
    assert_eq!(
        some(
            ok(depot.tenant_get_for(&owner, &tenant_id).await),
            "owner tenant"
        )
        .active_deployment,
        Some(version(2))
    );

    assert_eq!(
        ok(depot
            .deployment_approve(&tenant_id, version(2), false, &actor_owner)
            .await),
        DeploymentApprove::NotPending
    );
    assert_eq!(
        ok(depot
            .deployment_approve(&tenant_id, version(99), false, &actor_owner)
            .await),
        DeploymentApprove::NotFound
    );

    assert_eq!(
        ok(depot.deployment_promote(&tenant_id, version(3)).await),
        DeploymentPromote::NotApproved
    );
    let promoted1 = match ok(depot.deployment_promote(&tenant_id, version(1)).await) {
        DeploymentPromote::Promoted(deployment) => deployment,
        other => panic!("unexpected promote outcome: {other:?}"),
    };
    assert_eq!(promoted1.version, version(1));
    assert!(promoted1.active);
    assert_eq!(promoted1.status, DeploymentStatus::Approved);
    assert!(ok(depot.tenant_get_for(&other, &tenant_id).await).is_some());
    let dep2_after = some(
        ok(depot.deployment_get(&tenant_id, version(2)).await),
        "deployment 2",
    );
    assert!(!dep2_after.deployment.active);
    assert_eq!(dep2_after.deployment.warnings.len(), 2);
    assert_eq!(dep2_after.deployment.warnings[1].code, "stale-base");
    assert_eq!(
        ok(depot.deployment_promote(&tenant_id, version(99)).await),
        DeploymentPromote::NotFound
    );

    let page = ok(depot
        .deployment_list(
            &tenant_id,
            Page {
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert_eq!(page.active, Some(version(1)));
    assert_eq!(page.items.len(), 3);
    assert_eq!(
        page.items
            .iter()
            .find(|deployment| deployment.version == version(1))
            .map(|deployment| deployment.active),
        Some(true)
    );
    assert_eq!(
        page.items
            .iter()
            .find(|deployment| deployment.version == version(2))
            .map(|deployment| deployment.active),
        Some(false)
    );

    let info2_v2 = ok(depot.secret_create(&tenant_id, &secret2, &envelope3).await);
    assert_eq!(info2_v2.version, 2);
    assert!(ok(depot.secret_delete(&tenant_id, &secret2).await));
    assert!(!ok(depot.secret_delete(&tenant_id, &secret2).await));
    assert_eq!(
        ok(depot.secret_version_get(&tenant_id, &secret2, 1).await),
        Some(envelope2.clone())
    );
    let live = ok(depot.secret_list(&tenant_id, false).await);
    assert!(live.iter().all(|info| info.name != secret2));
    let all = ok(depot.secret_list(&tenant_id, true).await);
    let deleted = all
        .iter()
        .find(|info| info.name == secret2)
        .expect("deleted secret is listed when include_deleted is set");
    assert!(deleted.deleted_at.is_some());
    assert_eq!(
        ok(depot.deployment_secrets(&tenant_id, version(2)).await),
        vec![
            (ref1_v2.clone(), envelope3.clone()),
            (ref2.clone(), envelope2.clone())
        ]
    );
    assert_eq!(
        ok(depot
            .deployment_create(
                &tenant_id,
                NewDeployment {
                    config: sha("config-4"),
                    message: None,
                    secrets: vec![ref2.clone()],
                    files: Vec::new(),
                    accounts: vec![owner.clone()],
                    warnings: vec![],
                },
                &actor_owner,
            )
            .await),
        DeploymentCreate::MissingSecrets(vec![ref2])
    );

    let dep4 = match ok(depot
        .deployment_create(
            &tenant_id,
            NewDeployment {
                config: sha("config-warning"),
                message: Some("warning only".to_owned()),
                secrets: Vec::new(),
                files: Vec::new(),
                accounts: vec![owner.clone()],
                warnings: vec![stored_warning.clone()],
            },
            &actor_owner,
        )
        .await)
    {
        DeploymentCreate::Created(deployment) => deployment,
        other => panic!("unexpected create outcome: {other:?}"),
    };
    assert_eq!(dep4.version, version(4));
    assert_eq!(dep4.base, Some(version(1)));
    assert_eq!(
        ok(depot
            .deployment_approve(&tenant_id, version(4), false, &actor_owner)
            .await),
        DeploymentApprove::Warnings(vec![stored_warning.clone()])
    );
    match ok(depot
        .deployment_approve(&tenant_id, version(4), true, &actor_owner)
        .await)
    {
        DeploymentApprove::Approved(deployment) => {
            assert_eq!(deployment.warnings, vec![stored_warning]);
        }
        other => panic!("unexpected force approve outcome: {other:?}"),
    }

    assert_eq!(
        ok(depot
            .deployment_create(
                &new_id::<TenantId>(),
                NewDeployment {
                    config: sha("config-missing-tenant"),
                    message: None,
                    secrets: Vec::new(),
                    files: Vec::new(),
                    accounts: vec![owner.clone()],
                    warnings: vec![],
                },
                &actor_other,
            )
            .await),
        DeploymentCreate::TenantNotFound
    );
}

async fn test_ephemeral_values(depot: &dyn Depot) {
    let now = test_now();
    let later = now.add_seconds(60);
    let kind = format!("test-kind-{}", new_id::<TenantId>());
    let other_kind = format!("other-kind-{}", new_id::<TenantId>());
    let key = format!("key-{}", new_id::<TenantId>());
    let short = format!("short-{}", new_id::<TenantId>());
    let cas = format!("cas-{}", new_id::<TenantId>());
    let taken = format!("taken-{}", new_id::<TenantId>());

    assert!(ok(depot
        .ephemeral_insert(&kind, &key, b"first", later, now)
        .await));
    assert!(!ok(depot
        .ephemeral_insert(&kind, &key, b"second", later, now)
        .await));
    assert_eq!(
        ok(depot.ephemeral_get(&kind, &key, now).await),
        Some(b"first".to_vec())
    );
    assert!(ok(depot
        .ephemeral_insert(&other_kind, &key, b"other", later, now)
        .await));
    assert_eq!(
        ok(depot.ephemeral_get(&other_kind, &key, now).await),
        Some(b"other".to_vec())
    );

    let expires = now.add_seconds(10);
    assert!(ok(depot
        .ephemeral_insert(&kind, &short, b"short", expires, now)
        .await));
    assert_eq!(
        ok(depot.ephemeral_get(&kind, &short, now).await),
        Some(b"short".to_vec())
    );
    assert_eq!(ok(depot.ephemeral_get(&kind, &short, expires).await), None);
    assert!(ok(depot
        .ephemeral_insert(&kind, &short, b"reborn", later, expires)
        .await));
    assert_eq!(
        ok(depot.ephemeral_get(&kind, &short, expires).await),
        Some(b"reborn".to_vec())
    );

    assert!(ok(depot
        .ephemeral_insert(&kind, &cas, b"v1", later, now)
        .await));
    assert!(!ok(depot
        .ephemeral_update(&kind, &cas, &sha("not-v1"), b"v2", now)
        .await));
    assert_eq!(
        ok(depot.ephemeral_get(&kind, &cas, now).await),
        Some(b"v1".to_vec())
    );
    assert!(ok(depot
        .ephemeral_update(&kind, &cas, &Sha256::from_bytes(b"v1"), b"v2", now)
        .await));
    assert!(!ok(depot
        .ephemeral_update(&kind, &cas, &Sha256::from_bytes(b"v1"), b"v3", now)
        .await));
    assert_eq!(
        ok(depot.ephemeral_get(&kind, &cas, now).await),
        Some(b"v2".to_vec())
    );
    assert!(!ok(depot
        .ephemeral_update(
            &kind,
            &short,
            &Sha256::from_bytes(b"reborn"),
            b"late",
            later
        )
        .await));

    assert!(ok(depot
        .ephemeral_insert(&kind, &taken, b"once", later, now)
        .await));
    assert_eq!(
        ok(depot.ephemeral_take(&kind, &taken, now).await),
        Some(b"once".to_vec())
    );
    assert_eq!(ok(depot.ephemeral_take(&kind, &taken, now).await), None);
    assert_eq!(ok(depot.ephemeral_get(&kind, &taken, now).await), None);

    let purged = format!("purged-{}", new_id::<TenantId>());
    assert!(ok(depot
        .ephemeral_insert(&kind, &purged, b"gone", now.add_seconds(15), now)
        .await));
    let purge_at = now.add_seconds(20);
    assert!(ok(depot.ephemeral_purge(purge_at).await) >= 1);
    assert_eq!(ok(depot.ephemeral_get(&kind, &purged, now).await), None);
    assert_eq!(
        ok(depot.ephemeral_get(&kind, &short, purge_at).await),
        Some(b"reborn".to_vec())
    );
    assert_eq!(
        ok(depot.ephemeral_get(&kind, &key, purge_at).await),
        Some(b"first".to_vec())
    );
    assert_eq!(
        ok(depot.ephemeral_get(&kind, &cas, purge_at).await),
        Some(b"v2".to_vec())
    );
}

fn unique_bytes() -> [u8; 32] {
    let digest = Sha256::from_bytes(new_id::<TenantId>().as_str().as_bytes());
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
    match DeclarationId::new(format!("{tag}-{}", new_id::<TenantId>())) {
        Ok(id) => id,
        Err(error) => panic!("invalid test declaration id: {error}"),
    }
}

/// Deleting a secret may remove its version rows, but a later create must
/// not hand out one of their numbers again: \`name@version\` always refers to
/// the same value.
async fn test_secret_versions_are_never_reused(depot: &dyn Depot) {
    let tenant_id = create_test_tenant(depot, "Secret versions").await;
    let name = secret("reused");

    for value in ["one", "two"] {
        ok(depot
            .secret_create(&tenant_id, &name, &envelope(value))
            .await);
    }
    assert!(ok(depot.secret_delete(&tenant_id, &name).await));
    assert_eq!(
        ok(depot.secret_version_get(&tenant_id, &name, 2).await),
        None
    );

    let recreated = ok(depot
        .secret_create(&tenant_id, &name, &envelope("three"))
        .await);
    assert_eq!(recreated.version, 3);
    assert_eq!(
        ok(depot.secret_version_get(&tenant_id, &name, 2).await),
        None
    );
    assert_eq!(
        ok(depot.secret_version_get(&tenant_id, &name, 3).await),
        Some(envelope("three"))
    );

    assert!(ok(depot.secret_delete(&tenant_id, &name).await));
    let again = ok(depot
        .secret_create(&tenant_id, &name, &envelope("four"))
        .await);
    assert_eq!(again.version, 4);
    let listed = ok(depot.secret_list(&tenant_id, false).await);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].latest_version, 4);

    let other = ok(depot
        .secret_create(&tenant_id, &secret("other"), &envelope("x"))
        .await);
    assert_eq!(other.version, 1);
    let other_tenant = create_test_tenant(depot, "Other secret versions").await;
    let elsewhere = ok(depot
        .secret_create(&other_tenant, &name, &envelope("x"))
        .await);
    assert_eq!(elsewhere.version, 1);
}
async fn create_test_tenant(depot: &dyn Depot, name: &str) -> TenantId {
    let owner = email("android-owner");
    let id = new_id::<TenantId>();
    ok(depot
        .tenant_create(
            NewTenant {
                id: id.clone(),
                name: name.to_owned(),
                created_at: test_now(),
            },
            &owner,
        )
        .await);
    id
}

fn new_device_certificate(
    tenant: &TenantId,
    device: &DeviceId,
    csr: &str,
    now: Timestamp,
) -> NewIssuedCertificate {
    NewIssuedCertificate {
        id: CertificateId::generate(&SystemClock, &SystemEntropy),
        tenant_id: tenant.clone(),
        device_id: Some(device.clone()),
        serial: format!(
            "serial-{}",
            CertificateId::generate(&SystemClock, &SystemEntropy)
        ),
        issuer_id: format!("issuer-{}", new_id::<TenantId>()),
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
    depot: &dyn Depot,
    tenant: &TenantId,
    mode: ManagementMode,
    token_sha256: Option<[u8; 32]>,
) -> DeviceRecord {
    let now = test_now();
    let session_id = EnrollmentSessionId::generate(&SystemClock, &SystemEntropy);
    let device_key = format!(
        "spki-{}",
        EnrollmentSessionId::generate(&SystemClock, &SystemEntropy)
    );
    ok(depot
        .enrollment_session_create(NewEnrollmentSession {
            id: session_id.clone(),
            tenant_id: tenant.clone(),
            mode,
            device_public_key_spki: device_key.clone(),
            pkce_challenge: "challenge".to_owned(),
            state: "state".to_owned(),
            token_sha256,
            email: None,
            expires_at: now.add_minutes(10),
            created_at: now,
        })
        .await);
    let device_id = DeviceId::generate(&SystemClock, &SystemEntropy);
    let completion = EnrollmentCompletion {
        session_id,
        device_id,
        mode,
        device_public_key_spki: device_key,
        approved_by: None,
        token_sha256,
        now,
    };
    match ok(depot.enrollment_complete(completion).await) {
        EnrollmentCompleteOutcome::Enrolled { device } => device,
        other => panic!("unexpected enrollment outcome: {other:?}"),
    }
}

async fn create_enrolled_device(
    depot: &dyn Depot,
    tenant: &TenantId,
    mode: ManagementMode,
) -> DeviceRecord {
    create_enrolled_device_with_token(depot, tenant, mode, None).await
}

async fn test_android_policies_and_domains(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Android Policies").await;
    let source_key = format!("mdm/policies/{}.yaml", new_id::<TenantId>());
    assert_eq!(
        ok(depot.policy_mapping_get(&tenant, &source_key).await),
        None
    );

    let policy_id = PolicyId::generate(&SystemClock, &SystemEntropy);
    ok(depot
        .policy_mapping_put(&tenant, &source_key, &policy_id, "revision-1")
        .await);
    assert_eq!(
        ok(depot.policy_mapping_get(&tenant, &source_key).await),
        Some((policy_id.clone(), "revision-1".to_owned()))
    );
    ok(depot
        .policy_mapping_put(&tenant, &source_key, &policy_id, "revision-2")
        .await);
    assert_eq!(
        ok(depot.policy_mapping_get(&tenant, &source_key).await),
        Some((policy_id.clone(), "revision-2".to_owned()))
    );

    let config_id = DeclarationId::new(format!("{policy_id}:configuration"))
        .unwrap_or_else(|error| panic!("invalid declaration id: {error}"));
    let activation_id = DeclarationId::new(format!("{policy_id}:activation"))
        .unwrap_or_else(|error| panic!("invalid declaration id: {error}"));
    let config = Declaration::configuration(config_id, BTreeMap::new());
    let activation = Declaration::activation(activation_id, None, vec![config.id().clone()]);
    ok(depot.declaration_put(&tenant, &config).await);
    ok(depot.declaration_put(&tenant, &config).await);
    ok(depot.declaration_put(&tenant, &activation).await);
    let missing_ref = DeclarationRef {
        id: declaration_id("missing"),
        token: sha("missing-declaration-token"),
    };
    let loaded = ok(depot
        .declarations_get(
            &tenant,
            &[config.reference(), activation.reference(), missing_ref],
        )
        .await);
    assert_eq!(loaded.len(), 2);
    assert!(loaded.contains(&config));
    assert!(loaded.contains(&activation));

    let manifest = Manifest::from_declarations(&[config.clone(), activation.clone()]);
    ok(depot.manifest_put(&tenant, &manifest).await);
    ok(depot.manifest_put(&tenant, &manifest).await);
    assert_eq!(
        ok(depot.manifest_get(&tenant, &manifest.token).await),
        Some(manifest.clone())
    );
    assert_eq!(
        ok(depot.manifest_get(&tenant, &sha("missing-manifest")).await),
        None
    );

    let owner = email("android-policy-actor");
    let created = ok(depot
        .deployment_create(
            &tenant,
            NewDeployment {
                config: sha("android-policy-config"),
                message: Some("android".to_owned()),
                secrets: Vec::new(),
                files: Vec::new(),
                accounts: vec![owner.clone()],
                warnings: vec![],
            },
            &account(&owner),
        )
        .await);
    let deployment = match created {
        DeploymentCreate::Created(deployment) => deployment,
        other => panic!("unexpected deployment create outcome: {other:?}"),
    };
    assert_eq!(
        ok(depot
            .deployment_manifest_get(&tenant, deployment.version)
            .await),
        None
    );
    ok(depot
        .deployment_manifest_set(&tenant, deployment.version, &manifest.token)
        .await);
    assert_eq!(
        ok(depot
            .deployment_manifest_get(&tenant, deployment.version)
            .await),
        Some(manifest.token.clone())
    );

    let domain = format!(
        "{}.android.example.test",
        new_id::<TenantId>().as_str().to_lowercase()
    );
    assert_eq!(ok(depot.tenant_find_by_domain(&domain).await), None);
    ok(depot.tenant_domain_set(&tenant, Some(&domain)).await);
    let found = some(
        ok(depot.tenant_find_by_domain(&domain).await),
        "tenant by domain",
    );
    assert_eq!(found.id, tenant);
    let domain2 = format!(
        "{}.android.example.test",
        new_id::<TenantId>().as_str().to_lowercase()
    );
    ok(depot.tenant_domain_set(&tenant, Some(&domain2)).await);
    assert_eq!(ok(depot.tenant_find_by_domain(&domain).await), None);
    assert!(ok(depot.tenant_find_by_domain(&domain2).await).is_some());
    ok(depot.tenant_domain_set(&tenant, None).await);
    assert_eq!(ok(depot.tenant_find_by_domain(&domain2).await), None);
}

async fn test_tenant_sso_domains(depot: &dyn Depot) {
    let acme = create_test_tenant(depot, "SSO Acme").await;
    let globex = create_test_tenant(depot, "SSO Globex").await;
    let shared = format!(
        "{}.sso.example.test",
        new_id::<TenantId>().as_str().to_lowercase()
    );
    let only_acme = format!(
        "{}.sso.example.test",
        new_id::<TenantId>().as_str().to_lowercase()
    );

    assert!(ok(depot.tenant_list_by_sso_domain(&shared).await).is_empty());
    ok(depot
        .tenant_sso_domains_set(&acme, &[shared.clone(), only_acme.clone(), shared.clone()])
        .await);
    ok(depot
        .tenant_sso_domains_set(&globex, std::slice::from_ref(&shared))
        .await);
    let both = ok(depot.tenant_list_by_sso_domain(&shared).await);
    assert_eq!(both.len(), 2);
    assert!(both.contains(&acme) && both.contains(&globex));
    assert_eq!(
        ok(depot.tenant_list_by_sso_domain(&only_acme).await),
        vec![acme.clone()]
    );

    ok(depot.tenant_sso_domains_set(&acme, &[]).await);
    assert!(ok(depot.tenant_list_by_sso_domain(&only_acme).await).is_empty());
    assert_eq!(
        ok(depot.tenant_list_by_sso_domain(&shared).await),
        vec![globex.clone()]
    );

    let owner = some(
        ok(depot.tenant_accounts_list(&globex).await)
            .into_iter()
            .next(),
        "globex owner",
    );
    ok(depot.tenant_delete(&globex, &owner).await);
    assert!(ok(depot.tenant_list_by_sso_domain(&shared).await).is_empty());
}

async fn test_android_enrollment(depot: &dyn Depot) {
    use crate::android::EnrollmentTokenRecord;

    let tenant = create_test_tenant(depot, "Android Enrollment").await;
    let now = test_now();
    let token_bytes = unique_bytes();
    let token_expires = now.add_minutes(10);
    ok(depot
        .enrollment_token_create(NewEnrollmentToken {
            token_sha256: token_bytes,
            tenant_id: tenant.clone(),
            mode: Some(ManagementMode::WorkProfile),
            expires_at: token_expires,
            created_at: now,
        })
        .await);
    assert_eq!(
        ok(depot.enrollment_token_get(&token_bytes).await),
        Some(EnrollmentTokenRecord {
            token_sha256: token_bytes.to_vec(),
            tenant_id: tenant.clone(),
            mode: Some(ManagementMode::WorkProfile),
            expires_at: token_expires,
            consumed_at: None,
            created_at: now,
        })
    );
    assert_eq!(ok(depot.enrollment_token_get(&unique_bytes()).await), None);

    let session_id = EnrollmentSessionId::generate(&SystemClock, &SystemEntropy);
    let device_key = format!(
        "spki-{}",
        EnrollmentSessionId::generate(&SystemClock, &SystemEntropy)
    );
    let expires_at = now.add_minutes(10);
    ok(depot
        .enrollment_session_create(NewEnrollmentSession {
            id: session_id.clone(),
            tenant_id: tenant.clone(),
            mode: ManagementMode::DeviceOwner,
            device_public_key_spki: device_key.clone(),
            pkce_challenge: "pkce-challenge".to_owned(),
            state: "state-value".to_owned(),
            token_sha256: Some(token_bytes),
            email: None,
            expires_at,
            created_at: now,
        })
        .await);
    let session = some(
        ok(depot.enrollment_session_get(&session_id).await),
        "enrollment session",
    );
    assert_eq!(session.id, session_id);
    assert_eq!(session.tenant_id, tenant);
    assert_eq!(session.mode, ManagementMode::DeviceOwner);
    assert_eq!(session.device_public_key_spki, device_key);
    assert_eq!(session.pkce_challenge, "pkce-challenge");
    assert_eq!(session.state, "state-value");
    assert_eq!(session.token_sha256, Some(token_bytes.to_vec()));
    assert_eq!(session.email, None);
    assert_eq!(session.code_sha256, None);
    assert_eq!(session.approver, None);
    assert_eq!(session.expires_at, expires_at);
    assert_eq!(session.approved_at, None);
    assert_eq!(session.consumed_at, None);
    assert_eq!(session.device_id, None);
    assert_eq!(session.certificate_id, None);
    assert_eq!(session.created_at, now);
    assert_eq!(
        some(
            ok(depot
                .enrollment_session_find_by_token_key(&token_bytes, &device_key)
                .await),
            "session by token key"
        ),
        session
    );

    let approver = email("android-approver");
    let authorized = some(
        ok(depot
            .enrollment_session_authorize(&session_id, [9; 32], &approver, now)
            .await),
        "authorized session",
    );
    assert_eq!(authorized.code_sha256, Some(vec![9; 32]));
    assert_eq!(authorized.approver, Some(approver.clone()));
    assert_eq!(authorized.approved_at, Some(now));
    assert_eq!(
        ok(depot
            .enrollment_session_authorize(&session_id, [8; 32], &approver, now.add_seconds(1))
            .await),
        None
    );

    let device_id = DeviceId::generate(&SystemClock, &SystemEntropy);
    let completion = EnrollmentCompletion {
        session_id: session_id.clone(),
        device_id: device_id.clone(),
        mode: ManagementMode::DeviceOwner,
        device_public_key_spki: device_key.clone(),
        approved_by: Some(approver.clone()),
        token_sha256: Some(token_bytes),
        now,
    };
    let device = match ok(depot.enrollment_complete(completion.clone()).await) {
        EnrollmentCompleteOutcome::Enrolled { device } => device,
        other => panic!("unexpected completion outcome: {other:?}"),
    };
    assert_eq!(device.id, device_id);
    assert_eq!(device.tenant_id, tenant);
    assert_eq!(device.mode, ManagementMode::DeviceOwner);
    assert_eq!(device.state, DeviceState::Enrolled);
    assert_eq!(device.facts, DeviceFacts::default());
    assert_eq!(device.manifest_token, None);
    assert_eq!(device.last_status_token, None);
    assert!(device.statuses.is_empty());
    assert_eq!(device.last_error, None);
    assert_eq!(device.current_certificate_id, None);
    assert_eq!(device.pending_certificate_id, None);
    assert_eq!(device.device_public_key_spki, Some(device_key.clone()));
    assert_eq!(device.request_sequence, 0);
    assert_eq!(device.approved_by, Some(approver.clone()));
    assert_eq!(device.enrolled_at, now);
    assert_eq!(device.last_check_in_at, None);
    assert_eq!(device.created_at, now);

    let token = some(
        ok(depot.enrollment_token_get(&token_bytes).await),
        "consumed token",
    );
    assert_eq!(token.consumed_at, Some(now));
    let consumed_session = some(
        ok(depot.enrollment_session_get(&session_id).await),
        "consumed session",
    );
    assert_eq!(consumed_session.consumed_at, Some(now));
    assert_eq!(consumed_session.device_id, Some(device_id.clone()));
    assert_eq!(consumed_session.certificate_id, None);

    match ok(depot.enrollment_complete(completion.clone()).await) {
        EnrollmentCompleteOutcome::AlreadyEnrolled {
            device: repeated_device,
        } => assert_eq!(repeated_device, device),
        other => panic!("expected idempotent completion, got {other:?}"),
    }
    let mut different_device = completion.clone();
    different_device.device_id = DeviceId::generate(&SystemClock, &SystemEntropy);
    assert_eq!(
        ok(depot.enrollment_complete(different_device).await),
        EnrollmentCompleteOutcome::SessionConsumed
    );

    let second_id = EnrollmentSessionId::generate(&SystemClock, &SystemEntropy);
    let second_key = format!(
        "spki-{}",
        EnrollmentSessionId::generate(&SystemClock, &SystemEntropy)
    );
    ok(depot
        .enrollment_session_create(NewEnrollmentSession {
            id: second_id.clone(),
            tenant_id: tenant.clone(),
            mode: ManagementMode::DeviceOwner,
            device_public_key_spki: second_key.clone(),
            pkce_challenge: "challenge".to_owned(),
            state: "state".to_owned(),
            token_sha256: Some(token_bytes),
            email: None,
            expires_at: now.add_minutes(10),
            created_at: now,
        })
        .await);
    let second_device = DeviceId::generate(&SystemClock, &SystemEntropy);
    assert_eq!(
        ok(depot
            .enrollment_complete(EnrollmentCompletion {
                session_id: second_id.clone(),
                device_id: second_device.clone(),
                mode: ManagementMode::DeviceOwner,
                device_public_key_spki: second_key,
                approved_by: None,
                token_sha256: Some(token_bytes),
                now,
            })
            .await),
        EnrollmentCompleteOutcome::TokenConsumed
    );
    assert_eq!(ok(depot.device_get(&tenant, &second_device).await), None);
    assert_eq!(
        some(
            ok(depot.enrollment_session_get(&second_id).await),
            "unconsumed session"
        )
        .consumed_at,
        None
    );

    let expired_id = EnrollmentSessionId::generate(&SystemClock, &SystemEntropy);
    let expired_key = format!(
        "spki-{}",
        EnrollmentSessionId::generate(&SystemClock, &SystemEntropy)
    );
    ok(depot
        .enrollment_session_create(NewEnrollmentSession {
            id: expired_id.clone(),
            tenant_id: tenant.clone(),
            mode: ManagementMode::WorkProfile,
            device_public_key_spki: expired_key.clone(),
            pkce_challenge: "challenge".to_owned(),
            state: "state".to_owned(),
            token_sha256: None,
            email: None,
            expires_at: now.add_seconds(-1),
            created_at: now.add_minutes(-10),
        })
        .await);
    let expired_device = DeviceId::generate(&SystemClock, &SystemEntropy);
    let expired_completion = EnrollmentCompletion {
        session_id: expired_id,
        device_id: expired_device,
        mode: ManagementMode::WorkProfile,
        device_public_key_spki: expired_key,
        approved_by: None,
        token_sha256: None,
        now,
    };
    assert_eq!(
        ok(depot.enrollment_complete(expired_completion).await),
        EnrollmentCompleteOutcome::SessionExpired
    );

    let mismatch_id = EnrollmentSessionId::generate(&SystemClock, &SystemEntropy);
    let mismatch_key = format!(
        "spki-{}",
        EnrollmentSessionId::generate(&SystemClock, &SystemEntropy)
    );
    ok(depot
        .enrollment_session_create(NewEnrollmentSession {
            id: mismatch_id.clone(),
            tenant_id: tenant.clone(),
            mode: ManagementMode::DeviceOwner,
            device_public_key_spki: mismatch_key.clone(),
            pkce_challenge: "challenge".to_owned(),
            state: "state".to_owned(),
            token_sha256: None,
            email: None,
            expires_at: now.add_minutes(10),
            created_at: now,
        })
        .await);
    let mismatch_device = DeviceId::generate(&SystemClock, &SystemEntropy);
    let mismatch_completion = EnrollmentCompletion {
        session_id: mismatch_id.clone(),
        device_id: mismatch_device.clone(),
        mode: ManagementMode::DeviceOwner,
        device_public_key_spki: mismatch_key,
        approved_by: None,
        token_sha256: None,
        now,
    };
    let mut wrong_key = mismatch_completion.clone();
    wrong_key.device_public_key_spki = "wrong-spki".to_owned();
    assert_eq!(
        ok(depot.enrollment_complete(wrong_key).await),
        EnrollmentCompleteOutcome::CsrMismatch
    );
    let mut wrong_mode = mismatch_completion.clone();
    wrong_mode.mode = ManagementMode::WorkProfile;
    assert_eq!(
        ok(depot.enrollment_complete(wrong_mode).await),
        EnrollmentCompleteOutcome::ModeMismatch
    );
    let mut unknown_session = mismatch_completion;
    unknown_session.session_id = EnrollmentSessionId::generate(&SystemClock, &SystemEntropy);
    assert_eq!(
        ok(depot.enrollment_complete(unknown_session).await),
        EnrollmentCompleteOutcome::SessionNotFound
    );
}

async fn test_android_devices(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Android Devices").await;
    let device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let device2 = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let device3 = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;

    assert_eq!(
        ok(depot.device_get(&tenant, &device.id).await),
        Some(device.clone())
    );
    assert_eq!(
        ok(depot.device_get(&new_id::<TenantId>(), &device.id).await),
        None
    );

    let mut expected_ids = [device.id.clone(), device2.id.clone(), device3.id.clone()];
    expected_ids.sort();
    let page1 = ok(depot
        .device_list(
            &tenant,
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
        page1
            .items
            .iter()
            .map(|device| device.id.clone())
            .collect::<Vec<_>>(),
        expected_ids[..2].to_vec()
    );
    assert_eq!(page1.next_cursor, Some(expected_ids[1].clone()));
    let page2 = ok(depot
        .device_list(
            &tenant,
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
        page2
            .items
            .iter()
            .map(|device| device.id.clone())
            .collect::<Vec<_>>(),
        expected_ids[2..].to_vec()
    );
    assert_eq!(page2.next_cursor, None);

    let searched = ok(depot
        .device_list(
            &tenant,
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
        ok(depot
            .device_list(
                &tenant,
                DeviceFilter {
                    mode: None,
                    state: Some(DeviceState::Unenrolled),
                    search: None,
                    limit: 10,
                    cursor: None,
                },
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
    let now = test_now();
    let outcome = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: device.id.clone(),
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
    assert_eq!(outcome.device.manifest_token, Some(manifest_token.clone()));
    assert_eq!(outcome.device.last_status_token, Some(status_token.clone()));
    assert_eq!(outcome.device.statuses, statuses);
    assert_eq!(outcome.device.facts, facts);
    assert_eq!(outcome.device.last_error, Some("first-error".to_owned()));
    assert_eq!(outcome.device.last_check_in_at, Some(now));
    assert!(outcome.commands.is_empty());
    assert_eq!(outcome.stored_status_token, Some(status_token.clone()));

    let now2 = now.add_seconds(5);
    let outcome2 = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: device.id.clone(),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: facts.clone(),
                command_acks: Vec::new(),
                last_error: None,
                now: now2,
            })
            .await),
        "second sync outcome",
    );
    assert_eq!(outcome2.device.manifest_token, Some(manifest_token));
    assert_eq!(
        outcome2.device.last_status_token,
        Some(status_token.clone())
    );
    assert_eq!(outcome2.device.statuses, statuses);
    assert_eq!(outcome2.device.last_error, None);
    assert_eq!(outcome2.device.last_check_in_at, Some(now2));
    assert_eq!(outcome2.stored_status_token, Some(status_token));
    assert!(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: DeviceId::generate(&SystemClock, &SystemEntropy),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: Vec::new(),
                last_error: None,
                now: now2,
            })
            .await)
        .is_none()
    );

    let facts_search = ok(depot
        .device_list(
            &tenant,
            DeviceFilter {
                mode: None,
                state: None,
                search: Some("PLAY_SERV".to_owned()),
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert!(facts_search.items.iter().any(|item| item.id == device.id));
}
fn action_request(
    tenant: &TenantId,
    id: &str,
    device_id: &str,
    platform: DevicePlatform,
    action_type: &str,
    requested_at: Timestamp,
    actor: &Actor,
) -> NewDeviceAction {
    NewDeviceAction {
        id: id.to_owned(),
        tenant_id: tenant.clone(),
        device_id: device_id.to_owned(),
        platform,
        action_type: action_type.to_owned(),
        parameters: "{}".to_owned(),
        encrypted_secret: None,
        requested_at,
        requested_by: actor.clone(),
    }
}

async fn test_device_actions(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Device Actions").await;
    let actor = Actor::Account {
        email: email("actions-actor"),
    };
    let device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let device_id = device.id.to_string();
    let now = test_now();

    assert_eq!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-missing",
                &DeviceId::generate(&SystemClock, &SystemEntropy).to_string(),
                DevicePlatform::Android,
                "wipe",
                now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::DeviceNotFound
    );
    let before_wake = ok(depot.wake_latest_id().await);
    let wipe = match ok(depot
        .device_action_create(action_request(
            &tenant,
            "act-wipe-1",
            &device_id,
            DevicePlatform::Android,
            "wipe",
            now,
            &actor,
        ))
        .await)
    {
        DeviceActionCreateOutcome::Created(record) => record,
        other => panic!("unexpected create outcome: {other:?}"),
    };
    assert_eq!(wipe.id, "act-wipe-1");
    assert_eq!(wipe.tenant_id, tenant);
    assert_eq!(wipe.device_id, device_id);
    assert_eq!(wipe.platform, DevicePlatform::Android);
    assert_eq!(wipe.action_type, "wipe");
    assert_eq!(wipe.requested_at, now);
    assert_eq!(wipe.requested_by, actor);
    assert_eq!(wipe.delivered_at, None);
    assert_eq!(wipe.acknowledged_at, None);
    assert_eq!(wipe.completed_at, None);
    assert_eq!(wipe.cancelled_at, None);
    assert_eq!(wipe.failed_at, None);
    assert_eq!(wipe.error, None);
    assert_eq!(
        ok(depot
            .device_action_get(&tenant, &device_id, "act-wipe-1")
            .await),
        Some(wipe.clone())
    );
    assert_eq!(
        ok(depot.device_action_list(&tenant, &device_id).await),
        vec![wipe.clone()]
    );
    let wakes = ok(depot.wake_list_after(&device.id, before_wake, 10).await);
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].reason, WakeReason::CommandQueued);

    match ok(depot
        .device_action_create(action_request(
            &tenant,
            "act-wipe-duplicate",
            &device_id,
            DevicePlatform::Android,
            "wipe",
            now.add_seconds(1),
            &actor,
        ))
        .await)
    {
        DeviceActionCreateOutcome::AlreadyPending(record) => {
            assert_eq!(record.id, "act-wipe-1");
        }
        other => panic!("expected AlreadyPending, got {other:?}"),
    }
    let _lock = match ok(depot
        .device_action_create(action_request(
            &tenant,
            "act-lock-1",
            &device_id,
            DevicePlatform::Android,
            "lock",
            now,
            &actor,
        ))
        .await)
    {
        DeviceActionCreateOutcome::Created(record) => record,
        other => panic!("unexpected lock create outcome: {other:?}"),
    };

    let cancel_now = now.add_seconds(2);
    let cancelled = match ok(depot
        .device_action_cancel(&tenant, &device_id, "act-wipe-1", cancel_now)
        .await)
    {
        DeviceActionCancelOutcome::Cancelled(record) => record,
        other => panic!("unexpected cancel outcome: {other:?}"),
    };
    assert_eq!(cancelled.cancelled_at, Some(cancel_now));
    assert_eq!(
        ok(depot
            .device_action_cancel(&tenant, &device_id, "act-missing", cancel_now)
            .await),
        DeviceActionCancelOutcome::NotFound
    );
    match ok(depot
        .device_action_cancel(&tenant, &device_id, "act-wipe-1", cancel_now)
        .await)
    {
        DeviceActionCancelOutcome::InvalidState(record) => {
            assert_eq!(record.cancelled_at, Some(cancel_now));
        }
        other => panic!("expected InvalidState, got {other:?}"),
    }

    let wipe_now = now.add_seconds(3);
    match ok(depot
        .device_action_create(action_request(
            &tenant,
            "act-wipe-2",
            &device_id,
            DevicePlatform::Android,
            "wipe",
            wipe_now,
            &actor,
        ))
        .await)
    {
        DeviceActionCreateOutcome::Created(_) => {}
        other => panic!("expected retry create, got {other:?}"),
    }

    let deliver_now = now.add_seconds(4);
    let delivered = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: device.id.clone(),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: Vec::new(),
                last_error: None,
                now: deliver_now,
            })
            .await),
        "deliver actions",
    );
    assert_eq!(delivered.commands.len(), 2);
    assert!(delivered.commands.contains(&Command::Lock {
        id: CommandId::new("act-lock-1"),
    }));
    assert!(delivered.commands.contains(&Command::Wipe {
        id: CommandId::new("act-wipe-2"),
    }));
    assert_eq!(delivered.device.state, DeviceState::Enrolled);
    let delivered_action = some(
        ok(depot
            .device_action_get(&tenant, &device_id, "act-wipe-2")
            .await),
        "delivered action",
    );
    assert_eq!(delivered_action.delivered_at, Some(deliver_now));
    match ok(depot
        .device_action_cancel(
            &tenant,
            &device_id,
            "act-wipe-2",
            deliver_now.add_seconds(1),
        )
        .await)
    {
        DeviceActionCancelOutcome::InvalidState(_) => {}
        other => panic!("expected InvalidState after delivery, got {other:?}"),
    }

    let ack_now = now.add_seconds(5);
    let acknowledged = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: device.id.clone(),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: vec![CommandAck {
                    id: CommandId::new("act-wipe-2"),
                    outcome: CommandOutcome::Received,
                    detail: None,
                }],
                last_error: None,
                now: ack_now,
            })
            .await),
        "acknowledge action",
    );
    assert_eq!(acknowledged.device.state, DeviceState::Unenrolling);
    let acked_action = some(
        ok(depot
            .device_action_get(&tenant, &device_id, "act-wipe-2")
            .await),
        "acknowledged action",
    );
    assert_eq!(acked_action.acknowledged_at, Some(ack_now));

    let complete_now = now.add_seconds(6);
    let completed = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: device.id.clone(),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: vec![
                    CommandAck {
                        id: CommandId::new("act-wipe-2"),
                        outcome: CommandOutcome::Completed,
                        detail: Some("done".to_owned()),
                    },
                    CommandAck {
                        id: CommandId::new("act-lock-1"),
                        outcome: CommandOutcome::Completed,
                        detail: None,
                    },
                ],
                last_error: None,
                now: complete_now,
            })
            .await),
        "complete actions",
    );
    assert_eq!(completed.device.state, DeviceState::Unenrolled);
    let completed_action = some(
        ok(depot
            .device_action_get(&tenant, &device_id, "act-wipe-2")
            .await),
        "completed action",
    );
    assert_eq!(completed_action.completed_at, Some(complete_now));
    let lock_action = some(
        ok(depot
            .device_action_get(&tenant, &device_id, "act-lock-1")
            .await),
        "completed lock",
    );
    assert_eq!(lock_action.completed_at, Some(complete_now));
    assert_eq!(
        ok(depot.device_action_list(&tenant, &device_id).await).len(),
        3
    );

    let failed_device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let failed_device_id = failed_device.id.to_string();
    let failed_now = test_now();
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-fail-1",
                &failed_device_id,
                DevicePlatform::Android,
                "unenroll",
                failed_now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let delivered = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: failed_device.id.clone(),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: Vec::new(),
                last_error: None,
                now: failed_now.add_seconds(1),
            })
            .await),
        "deliver failed action",
    );
    assert_eq!(
        delivered.commands,
        vec![Command::Unenroll {
            id: CommandId::new("act-fail-1"),
        }]
    );
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: failed_device.id.clone(),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: DeviceFacts::default(),
            command_acks: vec![CommandAck {
                id: CommandId::new("act-fail-1"),
                outcome: CommandOutcome::Failed,
                detail: Some("boom".to_owned()),
            }],
            last_error: None,
            now: failed_now.add_seconds(2),
        })
        .await);
    let failed_action = some(
        ok(depot
            .device_action_get(&tenant, &failed_device_id, "act-fail-1")
            .await),
        "failed action",
    );
    assert_eq!(failed_action.failed_at, Some(failed_now.add_seconds(2)));
    assert_eq!(failed_action.error, Some("boom".to_owned()));
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-fail-2",
                &failed_device_id,
                DevicePlatform::Android,
                "unenroll",
                failed_now.add_seconds(3),
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: failed_device.id.clone(),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: DeviceFacts::default(),
            command_acks: Vec::new(),
            last_error: None,
            now: failed_now.add_seconds(4),
        })
        .await);
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: failed_device.id.clone(),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: DeviceFacts::default(),
            command_acks: vec![CommandAck {
                id: CommandId::new("act-fail-2"),
                outcome: CommandOutcome::Unsupported,
                detail: None,
            }],
            last_error: None,
            now: failed_now.add_seconds(5),
        })
        .await);
    let unsupported_action = some(
        ok(depot
            .device_action_get(&tenant, &failed_device_id, "act-fail-2")
            .await),
        "unsupported action",
    );
    assert_eq!(
        unsupported_action.failed_at,
        Some(failed_now.add_seconds(5))
    );
    assert_eq!(unsupported_action.error, Some("unsupported".to_owned()));

    let sync_device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let sync_device_id = sync_device.id.to_string();
    let sync_now = test_now();
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-sync-1",
                &sync_device_id,
                DevicePlatform::Android,
                "sync",
                sync_now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let delivered = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: sync_device.id.clone(),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: Vec::new(),
                last_error: None,
                now: sync_now.add_seconds(1),
            })
            .await),
        "sync outcome",
    );
    assert_eq!(
        delivered.commands,
        vec![Command::Sync {
            id: CommandId::new("act-sync-1"),
        }]
    );
    let sync_action = some(
        ok(depot
            .device_action_get(&tenant, &sync_device_id, "act-sync-1")
            .await),
        "sync action",
    );
    assert_eq!(sync_action.delivered_at, Some(sync_now.add_seconds(1)));
    assert_eq!(sync_action.completed_at, None);
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: sync_device.id.clone(),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: DeviceFacts::default(),
            command_acks: vec![CommandAck {
                id: CommandId::new("act-sync-1"),
                outcome: CommandOutcome::Completed,
                detail: None,
            }],
            last_error: None,
            now: sync_now.add_seconds(2),
        })
        .await);
    let sync_action = some(
        ok(depot
            .device_action_get(&tenant, &sync_device_id, "act-sync-1")
            .await),
        "sync action",
    );
    assert_eq!(sync_action.completed_at, Some(sync_now.add_seconds(2)));
    assert_eq!(sync_action.acknowledged_at, Some(sync_now.add_seconds(2)));

    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-sync-2",
                &sync_device_id,
                DevicePlatform::Android,
                "sync",
                sync_now.add_seconds(2),
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let completed_pending = ok(depot
        .device_action_complete_pending(
            &tenant,
            &sync_device_id,
            DevicePlatform::Android,
            "sync",
            sync_now.add_seconds(3),
        )
        .await);
    assert_eq!(completed_pending.len(), 1);
    assert_eq!(completed_pending[0].id, "act-sync-2");
    assert_eq!(
        completed_pending[0].completed_at,
        Some(sync_now.add_seconds(3))
    );

    for (id, at) in [("act-sync-3", 4), ("act-sync-4", 6)] {
        assert!(matches!(
            ok(depot
                .device_action_create(action_request(
                    &tenant,
                    id,
                    &sync_device_id,
                    DevicePlatform::Android,
                    "sync",
                    sync_now.add_seconds(at),
                    &actor,
                ))
                .await),
            DeviceActionCreateOutcome::Created(_)
        ));
        if id == "act-sync-3" {
            let marked = some(
                ok(depot
                    .device_action_mark_delivered(
                        &tenant,
                        &sync_device_id,
                        id,
                        sync_now.add_seconds(5),
                    )
                    .await),
                "delivered sync action",
            );
            assert_eq!(marked.delivered_at, Some(sync_now.add_seconds(5)));
            assert_eq!(marked.completed_at, None);
            ok(depot
                .device_action_complete_pending(
                    &tenant,
                    &sync_device_id,
                    DevicePlatform::Android,
                    "sync",
                    sync_now.add_seconds(5),
                )
                .await);
        }
    }
    let failed = some(
        ok(depot
            .device_action_fail(
                &tenant,
                &sync_device_id,
                "act-sync-4",
                "no push token",
                sync_now.add_seconds(7),
            )
            .await),
        "failed sync action",
    );
    assert_eq!(failed.failed_at, Some(sync_now.add_seconds(7)));
    assert_eq!(failed.error.as_deref(), Some("no push token"));
    let unchanged = some(
        ok(depot
            .device_action_fail(
                &tenant,
                &sync_device_id,
                "act-sync-3",
                "too late",
                sync_now.add_seconds(8),
            )
            .await),
        "completed sync action",
    );
    assert_eq!(unchanged.failed_at, None);
    assert_eq!(unchanged.completed_at, Some(sync_now.add_seconds(5)));

    let user_device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let user_device_id = user_device.id.to_string();
    let user_now = test_now();
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-user-1",
                &user_device_id,
                DevicePlatform::Android,
                "unenroll",
                user_now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let user_updated = some(
        ok(depot
            .device_user_unenroll(
                &tenant,
                &user_device.id,
                Some("user-requested"),
                user_now.add_seconds(1),
            )
            .await),
        "user unenroll",
    );
    assert_eq!(user_updated.state, DeviceState::Unenrolled);
    let user_action = some(
        ok(depot
            .device_action_get(&tenant, &user_device_id, "act-user-1")
            .await),
        "user action",
    );
    assert_eq!(user_action.completed_at, Some(user_now.add_seconds(1)));

    let report_device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let report_device_id = report_device.id.to_string();
    let report_now = test_now();
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-report-1",
                &report_device_id,
                DevicePlatform::Android,
                "unenroll",
                report_now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let report_updated = some(
        ok(depot
            .device_report_unenrolled(
                &tenant,
                &report_device.id,
                Some("profile-gone"),
                report_now.add_seconds(1),
            )
            .await),
        "report unenrolled",
    );
    assert_eq!(report_updated.state, DeviceState::Unenrolled);
    let report_action = some(
        ok(depot
            .device_action_get(&tenant, &report_device_id, "act-report-1")
            .await),
        "report action",
    );
    assert_eq!(report_action.completed_at, Some(report_now.add_seconds(1)));

    let unconfirmed_device =
        create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let unconfirmed_device_id = unconfirmed_device.id.to_string();
    let base = test_now();
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-unconfirmed-1",
                &unconfirmed_device_id,
                DevicePlatform::Android,
                "unenroll",
                base,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: unconfirmed_device.id.clone(),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: DeviceFacts::default(),
            command_acks: Vec::new(),
            last_error: None,
            now: base.add_seconds(1),
        })
        .await);
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: unconfirmed_device.id.clone(),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: DeviceFacts::default(),
            command_acks: vec![CommandAck {
                id: CommandId::new("act-unconfirmed-1"),
                outcome: CommandOutcome::Received,
                detail: None,
            }],
            last_error: None,
            now: base.add_seconds(2),
        })
        .await);
    ok(depot
        .android_cleanup(base.add_days(1), base.add_days(1), base.add_seconds(3))
        .await);
    let unconfirmed = some(
        ok(depot.device_get(&tenant, &unconfirmed_device.id).await),
        "unconfirmed device",
    );
    assert_eq!(unconfirmed.state, DeviceState::UnenrollUnconfirmed);

    let apple_now = test_now();
    let apple = apple_authenticated(
        depot,
        AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: "apple-action-device".to_owned(),
            udid: "UDID-ACTION".to_owned(),
            certificate_id: "cert-action".to_owned(),
            enrollment_link_id: APPLE_LINK.to_owned(),
            tenant_max_devices: None,
            enrollment_id: None,
            device_name: None,
            model: None,
            model_identifier: None,
            product_name: None,
            os_version: None,
            build_version: None,
            serial_number: None,
            now: apple_now,
        },
    )
    .await;
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-apple-wipe",
                &apple.id,
                DevicePlatform::Apple,
                "wipe",
                apple_now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .apple_command_queue(NewAppleCommand {
            id: "act-apple-wipe".to_owned(),
            tenant_id: tenant.clone(),
            device_id: apple.id.clone(),
            user_id: None,
            command_type: "wipe".to_owned(),
            payload: "{}".to_owned(),
            created_at: apple_now,
        })
        .await);
    let next = some(
        ok(depot
            .apple_command_next(&tenant, &apple.id, apple_now.add_seconds(1))
            .await),
        "apple command next",
    );
    assert_eq!(next.id, "act-apple-wipe");
    let delivered_apple_action = some(
        ok(depot
            .device_action_get(&tenant, &apple.id, "act-apple-wipe")
            .await),
        "delivered apple action",
    );
    assert_eq!(
        delivered_apple_action.delivered_at,
        Some(apple_now.add_seconds(1))
    );
    assert!(ok(depot
        .apple_command_complete(
            &tenant,
            "act-apple-wipe",
            "Acknowledged",
            Some("{}"),
            apple_now.add_seconds(2),
        )
        .await));
    let apple_action = some(
        ok(depot
            .device_action_get(&tenant, &apple.id, "act-apple-wipe")
            .await),
        "apple action",
    );
    assert_eq!(apple_action.acknowledged_at, Some(apple_now.add_seconds(2)));
    assert_eq!(apple_action.completed_at, Some(apple_now.add_seconds(2)));

    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-apple-error",
                &apple.id,
                DevicePlatform::Apple,
                "restart",
                apple_now.add_seconds(3),
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .apple_command_queue(NewAppleCommand {
            id: "act-apple-error".to_owned(),
            tenant_id: tenant.clone(),
            device_id: apple.id.clone(),
            user_id: None,
            command_type: "restart".to_owned(),
            payload: "{}".to_owned(),
            created_at: apple_now.add_seconds(3),
        })
        .await);
    ok(depot
        .apple_command_next(&tenant, &apple.id, apple_now.add_seconds(4))
        .await);
    assert!(ok(depot
        .apple_command_complete(
            &tenant,
            "act-apple-error",
            "Error",
            Some("nope"),
            apple_now.add_seconds(5),
        )
        .await));
    let apple_error = some(
        ok(depot
            .device_action_get(&tenant, &apple.id, "act-apple-error")
            .await),
        "apple error action",
    );
    assert_eq!(apple_error.failed_at, Some(apple_now.add_seconds(5)));
    assert_eq!(apple_error.error, Some("nope".to_owned()));

    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-apple-cancel",
                &apple.id,
                DevicePlatform::Apple,
                "lock",
                apple_now.add_seconds(6),
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .apple_command_queue(NewAppleCommand {
            id: "act-apple-cancel".to_owned(),
            tenant_id: tenant.clone(),
            device_id: apple.id.clone(),
            user_id: None,
            command_type: "lock".to_owned(),
            payload: "{}".to_owned(),
            created_at: apple_now.add_seconds(6),
        })
        .await);
    assert!(matches!(
        ok(depot
            .device_action_cancel(
                &tenant,
                &apple.id,
                "act-apple-cancel",
                apple_now.add_seconds(7),
            )
            .await),
        DeviceActionCancelOutcome::Cancelled(_)
    ));
    assert!(
        ok(depot
            .apple_command_next(&tenant, &apple.id, apple_now.add_seconds(8))
            .await)
        .is_none()
    );
}

async fn test_device_delete(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Device Delete").await;
    let actor = Actor::Account {
        email: email("delete-actor"),
    };
    let android = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    assert_eq!(
        ok(depot
            .device_delete(&tenant, DevicePlatform::Android, android.id.as_str())
            .await),
        DeviceDeleteOutcome::StillManaged
    );
    let now = test_now();
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-delete-1",
                android.id.as_str(),
                DevicePlatform::Android,
                "unenroll",
                now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .device_user_unenroll(&tenant, &android.id, None, now.add_seconds(1))
        .await);
    assert_eq!(
        ok(depot
            .device_delete(&tenant, DevicePlatform::Android, android.id.as_str())
            .await),
        DeviceDeleteOutcome::Deleted
    );
    assert_eq!(ok(depot.device_get(&tenant, &android.id).await), None);
    assert_eq!(
        ok(depot.device_action_list(&tenant, android.id.as_str()).await),
        Vec::new()
    );
    assert_eq!(
        ok(depot
            .device_delete(&tenant, DevicePlatform::Android, android.id.as_str())
            .await),
        DeviceDeleteOutcome::NotFound
    );

    let enrolling = apple_authenticated(
        depot,
        AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: "apple-enrolling-delete".to_owned(),
            udid: "UDID-DELETE-1".to_owned(),
            certificate_id: "cert-delete-1".to_owned(),
            enrollment_link_id: APPLE_LINK.to_owned(),
            tenant_max_devices: None,
            enrollment_id: None,
            device_name: None,
            model: None,
            model_identifier: None,
            product_name: None,
            os_version: None,
            build_version: None,
            serial_number: None,
            now,
        },
    )
    .await;
    assert_eq!(
        ok(depot
            .device_delete(&tenant, DevicePlatform::Apple, &enrolling.id)
            .await),
        DeviceDeleteOutcome::Deleted
    );
    assert_eq!(
        ok(depot.apple_device_get(&tenant, &enrolling.id).await),
        None
    );

    let apple = apple_authenticated(
        depot,
        AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: "apple-enrolled-delete".to_owned(),
            udid: "UDID-DELETE-2".to_owned(),
            certificate_id: "cert-delete-2".to_owned(),
            enrollment_link_id: APPLE_LINK.to_owned(),
            tenant_max_devices: None,
            enrollment_id: None,
            device_name: None,
            model: None,
            model_identifier: None,
            product_name: None,
            os_version: None,
            build_version: None,
            serial_number: None,
            now,
        },
    )
    .await;
    ok(depot
        .apple_device_token_update(
            &tenant,
            &apple.id,
            AppleTokenUpdateInput {
                topic: "com.apple.mgmt.test".to_owned(),
                token: vec![1, 2, 3],
                push_magic: "magic".to_owned(),
                unlock_token: None,
                awaiting_configuration: None,
                now: now.add_seconds(1),
            },
        )
        .await);
    assert_eq!(
        ok(depot
            .device_delete(&tenant, DevicePlatform::Apple, &apple.id)
            .await),
        DeviceDeleteOutcome::StillManaged
    );
    ok(depot
        .apple_device_checkout(&tenant, &apple.id, now.add_seconds(2))
        .await);
    assert_eq!(
        ok(depot
            .device_delete(&tenant, DevicePlatform::Apple, &apple.id)
            .await),
        DeviceDeleteOutcome::Deleted
    );
    assert_eq!(ok(depot.apple_device_get(&tenant, &apple.id).await), None);
    assert!(ok(depot.apple_command_list(&tenant, &apple.id).await).is_empty());
}

async fn test_android_certificates(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Android Certificates").await;
    let device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let now = test_now();
    let first_input = new_device_certificate(&tenant, &device.id, "csr-1", now);
    let first_pending = match ok(depot
        .certificate_set_pending(&tenant, &device.id, first_input, now)
        .await)
    {
        CertificatePending::Set(certificate) => certificate,
        other => panic!("unexpected set pending outcome: {other:?}"),
    };
    let current = match ok(depot
        .certificate_activate(&tenant, &device.id, &first_pending.id, now)
        .await)
    {
        CertificateActivate::Activated(certificate) => certificate,
        other => panic!("unexpected activate outcome: {other:?}"),
    };
    assert_eq!(
        ok(depot
            .certificate_lookup(&current.issuer_id, &current.serial)
            .await),
        CertificateLookup::Found(current.clone())
    );
    assert_eq!(
        ok(depot
            .certificate_lookup(&current.issuer_id, "missing-serial")
            .await),
        CertificateLookup::NotFound
    );
    assert_eq!(
        ok(depot.certificate_get(&tenant, &current.id).await),
        Some(current.clone())
    );
    assert_eq!(
        ok(depot
            .certificate_get(
                &tenant,
                &CertificateId::generate(&SystemClock, &SystemEntropy)
            )
            .await),
        None
    );

    let pending2_input = new_device_certificate(&tenant, &device.id, "csr-2", now.add_seconds(0));
    let pending2 = match ok(depot
        .certificate_set_pending(&tenant, &device.id, pending2_input, now.add_seconds(0))
        .await)
    {
        CertificatePending::Set(certificate) => certificate,
        other => panic!("unexpected set pending outcome: {other:?}"),
    };
    assert_eq!(pending2.kind, CertificateKind::PendingDevice);
    assert_eq!(pending2.activated_at, None);
    assert_eq!(pending2.retired_at, None);
    assert_eq!(pending2.device_id, Some(device.id.clone()));
    assert_eq!(
        ok(depot.certificate_get(&tenant, &pending2.id).await),
        Some(pending2.clone())
    );
    let reloaded = some(
        ok(depot.device_get(&tenant, &device.id).await),
        "device with pending",
    );
    assert_eq!(reloaded.pending_certificate_id, Some(pending2.id.clone()));
    assert_eq!(reloaded.current_certificate_id, Some(current.id.clone()));

    let now1 = now.add_seconds(1);
    let pending3_input = new_device_certificate(&tenant, &device.id, "csr-3", now1);
    let pending3 = match ok(depot
        .certificate_set_pending(&tenant, &device.id, pending3_input, now1)
        .await)
    {
        CertificatePending::Set(certificate) => certificate,
        other => panic!("unexpected set pending outcome: {other:?}"),
    };
    let retired2 = some(
        ok(depot.certificate_get(&tenant, &pending2.id).await),
        "retired pending certificate",
    );
    assert_eq!(retired2.retired_at, Some(now1));
    let reloaded = some(
        ok(depot.device_get(&tenant, &device.id).await),
        "device with replaced pending",
    );
    assert_eq!(reloaded.pending_certificate_id, Some(pending3.id.clone()));

    let now2 = now.add_seconds(2);
    assert_eq!(
        ok(depot
            .certificate_activate(&tenant, &device.id, &pending2.id, now2)
            .await),
        CertificateActivate::InvalidState
    );
    let activated = match ok(depot
        .certificate_activate(&tenant, &device.id, &pending3.id, now2)
        .await)
    {
        CertificateActivate::Activated(certificate) => certificate,
        other => panic!("unexpected activate outcome: {other:?}"),
    };
    assert_eq!(activated.kind, CertificateKind::Device);
    assert_eq!(activated.activated_at, Some(now2));
    assert_eq!(activated.retired_at, None);
    let retired_current = some(
        ok(depot.certificate_get(&tenant, &current.id).await),
        "retired current certificate",
    );
    assert_eq!(retired_current.retired_at, Some(now2));
    let activated_device = some(
        ok(depot.device_get(&tenant, &device.id).await),
        "device with active certificate",
    );
    assert_eq!(
        activated_device.current_certificate_id,
        Some(pending3.id.clone())
    );
    assert_eq!(activated_device.pending_certificate_id, None);
    assert_eq!(
        ok(depot
            .certificate_lookup(&pending3.issuer_id, &pending3.serial)
            .await),
        CertificateLookup::Found(activated.clone())
    );
    assert_eq!(
        ok(depot
            .certificate_activate(&tenant, &device.id, &pending3.id, now.add_seconds(3))
            .await),
        CertificateActivate::AlreadyActive(activated)
    );
    assert_eq!(
        ok(depot
            .certificate_activate(
                &tenant,
                &device.id,
                &CertificateId::generate(&SystemClock, &SystemEntropy),
                now.add_seconds(4)
            )
            .await),
        CertificateActivate::NotFound
    );

    assert_eq!(
        ok(depot
            .certificate_set_pending(
                &tenant,
                &DeviceId::generate(&SystemClock, &SystemEntropy),
                new_device_certificate(
                    &tenant,
                    &DeviceId::generate(&SystemClock, &SystemEntropy),
                    "csr-missing",
                    now
                ),
                now
            )
            .await),
        CertificatePending::NotFound
    );
    ok(depot
        .device_user_unenroll(&tenant, &device.id, None, now.add_seconds(5))
        .await);
    let unenrolled_input = new_device_certificate(&tenant, &device.id, "csr-unenrolled", now);
    assert_eq!(
        ok(depot
            .certificate_set_pending(&tenant, &device.id, unenrolled_input, now.add_seconds(5))
            .await),
        CertificatePending::InvalidState
    );
}
async fn test_android_pki_and_leases(depot: &dyn Depot) {
    let key = format!("pki-{}", new_id::<TenantId>());
    let now = test_now();
    assert_eq!(ok(depot.pki_state_get(&key).await), None);
    ok(depot.pki_state_put(&key, "value-1", now).await);
    let record = some(ok(depot.pki_state_get(&key).await), "pki state record");
    assert_eq!(record.key, key);
    assert_eq!(record.value, "value-1");
    assert_eq!(record.updated_at, now);
    let now2 = now.add_seconds(1);
    ok(depot.pki_state_put(&key, "value-2", now2).await);
    let record = some(
        ok(depot.pki_state_get(&key).await),
        "updated pki state record",
    );
    assert_eq!(record.value, "value-2");
    assert_eq!(record.updated_at, now2);
    assert_eq!(
        ok(depot.pki_state_get(&format!("{key}-missing")).await),
        None
    );

    let name = format!("lease-{}", new_id::<TenantId>());
    assert!(ok(depot
        .lease_acquire(&name, "holder-a", now, now.add_seconds(60))
        .await));
    assert!(ok(depot
        .lease_acquire(&name, "holder-a", now.add_seconds(10), now.add_seconds(120))
        .await));
    assert!(!ok(depot
        .lease_acquire(&name, "holder-b", now.add_seconds(20), now.add_seconds(180))
        .await));
    assert!(ok(depot
        .lease_acquire(
            &name,
            "holder-b",
            now.add_seconds(121),
            now.add_seconds(240)
        )
        .await));
    assert!(!ok(depot
        .lease_acquire(
            &name,
            "holder-a",
            now.add_seconds(122),
            now.add_seconds(300)
        )
        .await));
    assert!(!ok(depot.lease_release(&name, "holder-a").await));
    assert!(ok(depot.lease_release(&name, "holder-b").await));
    assert!(!ok(depot.lease_release(&name, "holder-b").await));
    assert!(ok(depot
        .lease_acquire(
            &name,
            "holder-a",
            now.add_seconds(123),
            now.add_seconds(400)
        )
        .await));
    assert!(ok(depot.lease_release(&name, "holder-a").await));
}

async fn test_android_wake_rows(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Android Wake Rows").await;
    let actor = Actor::Account {
        email: email("wake-actor"),
    };
    let device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let before = ok(depot.wake_latest_id().await);
    let now = test_now();
    let mut times = Vec::new();
    for offset in 0..3 {
        let at = now.add_seconds(offset);
        let id = format!("act-wake-{offset}");
        assert!(matches!(
            ok(depot
                .device_action_create(action_request(
                    &tenant,
                    &id,
                    device.id.as_str(),
                    DevicePlatform::Android,
                    "unenroll",
                    at,
                    &actor,
                ))
                .await),
            DeviceActionCreateOutcome::Created(_)
        ));
        assert!(matches!(
            ok(depot
                .device_action_cancel(&tenant, device.id.as_str(), &id, at.add_seconds(1))
                .await),
            DeviceActionCancelOutcome::Cancelled(_)
        ));
        times.push(at);
    }
    let rows = ok(depot.wake_list_after(&device.id, before, 10).await);
    assert_eq!(rows.len(), 3);
    for row in &rows {
        assert_eq!(row.device_id, device.id);
        assert_eq!(row.tenant_id, tenant);
        assert_eq!(row.reason, WakeReason::CommandQueued);
    }
    assert!(rows[0].id < rows[1].id);
    assert!(rows[1].id < rows[2].id);
    assert_eq!(rows[0].created_at, times[0]);
    assert_eq!(rows[1].created_at, times[1]);
    assert_eq!(rows[2].created_at, times[2]);
    assert!(ok(depot.wake_latest_id().await) >= rows[2].id);

    let limited = ok(depot.wake_list_after(&device.id, before, 1).await);
    assert_eq!(limited.len(), 1);
    assert_eq!(limited[0].id, rows[0].id);
    let after_first = ok(depot.wake_list_after(&device.id, rows[0].id, 10).await);
    assert_eq!(
        after_first.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![rows[1].id, rows[2].id]
    );
}

async fn test_android_cleanup(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Android Cleanup").await;
    let now = test_now();
    let device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;

    let expired_token = unique_bytes();
    ok(depot
        .enrollment_token_create(NewEnrollmentToken {
            token_sha256: expired_token,
            tenant_id: tenant.clone(),
            mode: None,
            expires_at: now.add_seconds(-1),
            created_at: now.add_minutes(-10),
        })
        .await);
    let live_token = unique_bytes();
    ok(depot
        .enrollment_token_create(NewEnrollmentToken {
            token_sha256: live_token,
            tenant_id: tenant.clone(),
            mode: Some(ManagementMode::DeviceOwner),
            expires_at: now.add_days(1),
            created_at: now,
        })
        .await);
    let consumed_token = unique_bytes();
    ok(depot
        .enrollment_token_create(NewEnrollmentToken {
            token_sha256: consumed_token,
            tenant_id: tenant.clone(),
            mode: Some(ManagementMode::DeviceOwner),
            expires_at: now.add_days(1),
            created_at: now,
        })
        .await);
    let _ = create_enrolled_device_with_token(
        depot,
        &tenant,
        ManagementMode::DeviceOwner,
        Some(consumed_token),
    )
    .await;
    assert!(
        some(
            ok(depot.enrollment_token_get(&consumed_token).await),
            "consumed token before cleanup"
        )
        .consumed_at
        .is_some()
    );

    let expired_session = EnrollmentSessionId::generate(&SystemClock, &SystemEntropy);
    let live_session = EnrollmentSessionId::generate(&SystemClock, &SystemEntropy);
    for (id, expires_at, created_at) in [
        (
            expired_session.clone(),
            now.add_seconds(-1),
            now.add_minutes(-10),
        ),
        (live_session.clone(), now.add_days(1), now),
    ] {
        ok(depot
            .enrollment_session_create(NewEnrollmentSession {
                id,
                tenant_id: tenant.clone(),
                mode: ManagementMode::WorkProfile,
                device_public_key_spki: format!(
                    "spki-{}",
                    EnrollmentSessionId::generate(&SystemClock, &SystemEntropy)
                ),
                pkce_challenge: "challenge".to_owned(),
                state: "state".to_owned(),
                token_sha256: None,
                email: None,
                expires_at,
                created_at,
            })
            .await);
    }

    let pending_input =
        new_device_certificate(&tenant, &device.id, "csr-cleanup", now.add_minutes(-5));
    let pending = match ok(depot
        .certificate_set_pending(&tenant, &device.id, pending_input, now)
        .await)
    {
        CertificatePending::Set(certificate) => certificate,
        other => panic!("unexpected set pending outcome: {other:?}"),
    };

    let unref_manifest = Manifest::from_declarations(&[Declaration::activation(
        declaration_id("cleanup-unref"),
        None,
        Vec::new(),
    )]);
    let deployment_manifest = Manifest::from_declarations(&[Declaration::activation(
        declaration_id("cleanup-deployment"),
        None,
        Vec::new(),
    )]);
    let device_manifest = Manifest::from_declarations(&[Declaration::activation(
        declaration_id("cleanup-device"),
        None,
        Vec::new(),
    )]);
    for manifest in [&unref_manifest, &deployment_manifest, &device_manifest] {
        ok(depot.manifest_put(&tenant, manifest).await);
    }
    let owner = email("android-cleanup-actor");
    let created = ok(depot
        .deployment_create(
            &tenant,
            NewDeployment {
                config: sha("android-cleanup-config"),
                message: None,
                secrets: Vec::new(),
                files: Vec::new(),
                accounts: vec![owner.clone()],
                warnings: vec![],
            },
            &account(&owner),
        )
        .await);
    let deployment = match created {
        DeploymentCreate::Created(deployment) => deployment,
        other => panic!("unexpected deployment create outcome: {other:?}"),
    };
    ok(depot
        .deployment_manifest_set(&tenant, deployment.version, &deployment_manifest.token)
        .await);
    let sync_now = test_now();
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: device.id.clone(),
            manifest_token: Some(device_manifest.token.clone()),
            status_token: None,
            statuses: None,
            facts: DeviceFacts::default(),
            command_acks: Vec::new(),
            last_error: None,
            now: sync_now,
        })
        .await);

    let counts = ok(depot
        .android_cleanup(now, now.add_days(1), now.add_days(-1))
        .await);
    assert!(counts.enrollment_sessions >= 1);
    assert!(counts.enrollment_tokens >= 2);
    assert!(counts.pending_certificates >= 1);
    assert!(counts.manifests >= 1);

    assert_eq!(ok(depot.enrollment_token_get(&expired_token).await), None);
    assert_eq!(ok(depot.enrollment_token_get(&consumed_token).await), None);
    assert!(ok(depot.enrollment_token_get(&live_token).await).is_some());
    assert_eq!(
        ok(depot.enrollment_session_get(&expired_session).await),
        None
    );
    assert!(ok(depot.enrollment_session_get(&live_session).await).is_some());
    let device_manifest_token = device_manifest.token.clone();
    assert_eq!(
        ok(depot.manifest_get(&tenant, &unref_manifest.token).await),
        None
    );
    assert_eq!(
        ok(depot
            .manifest_get(&tenant, &deployment_manifest.token)
            .await),
        Some(deployment_manifest)
    );
    assert_eq!(
        ok(depot.manifest_get(&tenant, &device_manifest.token).await),
        Some(device_manifest)
    );
    let retired = some(
        ok(depot.certificate_get(&tenant, &pending.id).await),
        "retired pending certificate",
    );
    assert_eq!(retired.retired_at, Some(now));
    let cleaned_device = some(
        ok(depot.device_get(&tenant, &device.id).await),
        "cleaned device",
    );
    assert_eq!(cleaned_device.pending_certificate_id, None);
    assert_eq!(cleaned_device.manifest_token, Some(device_manifest_token));
}

async fn test_android_deployment_wakes(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Android Deployment Wakes").await;
    let device_a = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let device_b = create_enrolled_device(depot, &tenant, ManagementMode::DeviceOwner).await;
    let owner = email("android-deployment-wakes");
    let actor = account(&owner);
    let make_deployment = |config: Sha256| NewDeployment {
        config,
        message: None,
        secrets: Vec::new(),
        files: Vec::new(),
        accounts: vec![owner.clone()],
        warnings: vec![],
    };
    let dep1 = match ok(depot
        .deployment_create(&tenant, make_deployment(sha("android-wake-1")), &actor)
        .await)
    {
        DeploymentCreate::Created(deployment) => deployment,
        other => panic!("unexpected deployment create outcome: {other:?}"),
    };
    let dep2 = match ok(depot
        .deployment_create(&tenant, make_deployment(sha("android-wake-2")), &actor)
        .await)
    {
        DeploymentCreate::Created(deployment) => deployment,
        other => panic!("unexpected deployment create outcome: {other:?}"),
    };

    let base = ok(depot.wake_latest_id().await);
    match ok(depot
        .deployment_approve(&tenant, dep1.version, false, &actor)
        .await)
    {
        DeploymentApprove::Approved(_) => {}
        other => panic!("unexpected approve outcome: {other:?}"),
    }
    let wakes_a = ok(depot.wake_list_after(&device_a.id, base, 200).await);
    assert_eq!(wakes_a.len(), 1);
    assert_eq!(wakes_a[0].reason, WakeReason::DesiredStateChanged);
    let wakes_b = ok(depot.wake_list_after(&device_b.id, base, 200).await);
    assert_eq!(wakes_b.len(), 1);
    assert_eq!(wakes_b[0].reason, WakeReason::DesiredStateChanged);
    let after_approve_a = wakes_a[0].id;
    let after_approve_b = wakes_b[0].id;

    match ok(depot
        .deployment_approve(&tenant, dep2.version, true, &actor)
        .await)
    {
        DeploymentApprove::Approved(_) => {}
        other => panic!("unexpected force approve outcome: {other:?}"),
    }
    let wakes_a2 = ok(depot
        .wake_list_after(&device_a.id, after_approve_a, 200)
        .await);
    assert_eq!(wakes_a2.len(), 1);
    assert_eq!(wakes_a2[0].reason, WakeReason::DesiredStateChanged);
    let wakes_b2 = ok(depot
        .wake_list_after(&device_b.id, after_approve_b, 200)
        .await);
    assert_eq!(wakes_b2.len(), 1);
    assert_eq!(wakes_b2[0].reason, WakeReason::DesiredStateChanged);
    let after_force_a = wakes_a2[0].id;
    let after_force_b = wakes_b2[0].id;

    match ok(depot.deployment_promote(&tenant, dep1.version).await) {
        DeploymentPromote::Promoted(_) => {}
        other => panic!("unexpected promote outcome: {other:?}"),
    }
    let wakes_a3 = ok(depot
        .wake_list_after(&device_a.id, after_force_a, 200)
        .await);
    assert_eq!(wakes_a3.len(), 1);
    assert_eq!(wakes_a3[0].reason, WakeReason::DesiredStateChanged);
    let wakes_b3 = ok(depot
        .wake_list_after(&device_b.id, after_force_b, 200)
        .await);
    assert_eq!(wakes_b3.len(), 1);
    assert_eq!(wakes_b3[0].reason, WakeReason::DesiredStateChanged);
    let after_promote_a = wakes_a3[0].id;

    match ok(depot.deployment_promote(&tenant, dep1.version).await) {
        DeploymentPromote::Promoted(_) => {}
        other => panic!("unexpected second promote outcome: {other:?}"),
    }
    assert!(
        ok(depot
            .wake_list_after(&device_a.id, after_promote_a, 200)
            .await)
        .is_empty()
    );
}

fn apple_timestamp(value: &str) -> Timestamp {
    match Timestamp::parse(value) {
        Ok(timestamp) => timestamp,
        Err(error) => panic!("invalid test timestamp: {error}"),
    }
}

const APPLE_LINK: &str = "apple-link";

fn apple_binding() -> AppleCertificateBinding {
    AppleCertificateBinding {
        enrollment_id: APPLE_LINK.to_owned(),
        udid: "UDID-BOUND".to_owned(),
        serial_number: "SER-BOUND".to_owned(),
    }
}

/// Authenticate `udid` as a new or known device through `APPLE_LINK`, with
/// serial number `SER-{udid}` and no device limit.
fn apple_input(
    tenant: &TenantId,
    udid: &str,
    certificate_id: &str,
    now: Timestamp,
) -> AppleAuthenticateInput {
    AppleAuthenticateInput {
        tenant_id: tenant.clone(),
        new_device_id: format!("apd-{}", new_id::<TenantId>()),
        udid: udid.to_owned(),
        certificate_id: certificate_id.to_owned(),
        enrollment_link_id: APPLE_LINK.to_owned(),
        tenant_max_devices: None,
        enrollment_id: None,
        device_name: None,
        model: None,
        model_identifier: None,
        product_name: None,
        os_version: None,
        build_version: None,
        serial_number: Some(format!("SER-{udid}")),
        now,
    }
}

/// Send `input`, first issuing its certificate if it does not exist.
async fn apple_authenticate(
    depot: &dyn Depot,
    input: AppleAuthenticateInput,
) -> AppleAuthenticateOutcome {
    if ok(depot
        .apple_certificate_get(&input.tenant_id, &input.certificate_id)
        .await)
    .is_none()
    {
        ok(depot
            .apple_certificate_create(NewAppleIssuedCertificate {
                id: input.certificate_id.clone(),
                tenant_id: input.tenant_id.clone(),
                device_id: None,
                serial: format!("apple-serial-{}", new_id::<TenantId>()),
                issuer_id: "apple-issuer".to_owned(),
                certificate_chain_pem: "chain".to_owned(),
                issued_at: input.now,
                expires_at: input.now.add_days(365),
                binding: apple_binding(),
            })
            .await);
    }
    ok(depot.apple_device_authenticate(input).await)
}

async fn apple_authenticated(
    depot: &dyn Depot,
    input: AppleAuthenticateInput,
) -> AppleDeviceRecord {
    match apple_authenticate(depot, input).await {
        AppleAuthenticateOutcome::Authenticated(device) => *device,
        other => panic!("Apple device was not authenticated: {other:?}"),
    }
}

fn unique_certificate() -> String {
    format!("apple-cert-{}", new_id::<TenantId>())
}

async fn test_apple(depot: &dyn Depot) {
    test_apple_devices(depot).await;
    test_apple_certificate_stays_with_its_device(depot).await;
    test_apple_device_limits(depot).await;
    test_apple_enrollment_scep(depot).await;
    test_apple_ca_certs(depot).await;
    test_apple_commands(depot).await;
    test_apple_command_not_now(depot).await;
    test_apple_apns_requests(depot).await;
    test_apple_purge(depot).await;
}

async fn test_apple_certificate_stays_with_its_device(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Apple Certificate Binding").await;
    let now = test_now();
    let certificate = unique_certificate();
    let first = apple_authenticated(depot, apple_input(&tenant, "UDID-A", &certificate, now)).await;

    assert_eq!(
        apple_authenticate(depot, apple_input(&tenant, "UDID-B", &certificate, now)).await,
        AppleAuthenticateOutcome::CertificateBoundToAnotherDevice
    );
    let resent =
        apple_authenticated(depot, apple_input(&tenant, "UDID-A", &certificate, now)).await;
    assert_eq!(resent.id, first.id);

    let mut other_serial = apple_input(&tenant, "UDID-A", &unique_certificate(), now);
    other_serial.serial_number = Some("SER-OTHER".to_owned());
    assert_eq!(
        apple_authenticate(depot, other_serial).await,
        AppleAuthenticateOutcome::SerialNumberMismatch
    );
    let renewed_certificate = unique_certificate();
    let reenrolled = apple_authenticated(
        depot,
        apple_input(&tenant, "UDID-A", &renewed_certificate, now),
    )
    .await;
    assert_eq!(reenrolled.id, first.id);
    assert_eq!(reenrolled.certificate_id, Some(renewed_certificate));
}

async fn test_apple_device_limits(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Apple Device Limits").await;
    let now = test_now();
    let small_link = format!("apple-link-small-{}", new_id::<TenantId>());
    let open_link = format!("apple-link-open-{}", new_id::<TenantId>());
    for (id, max_devices) in [(&small_link, Some(1)), (&open_link, None)] {
        ok(depot
            .apple_enrollment_create(NewAppleEnrollment {
                id: id.clone(),
                tenant_id: tenant.clone(),
                token_sha256: unique_bytes(),
                expires_at: now.add_days(1),
                max_devices,
                created_at: now,
            })
            .await);
    }
    let through = |link: &str, udid: &str| {
        let mut input = apple_input(&tenant, udid, &unique_certificate(), now);
        input.enrollment_link_id = link.to_owned();
        input.tenant_max_devices = Some(3);
        input
    };

    apple_authenticated(depot, through(&small_link, "LIMIT-1")).await;
    assert_eq!(
        apple_authenticate(depot, through(&small_link, "LIMIT-2")).await,
        AppleAuthenticateOutcome::DeviceLimitReached
    );
    apple_authenticated(depot, through(&open_link, "LIMIT-2")).await;
    let third = apple_authenticated(depot, through(&open_link, "LIMIT-3")).await;
    assert_eq!(
        apple_authenticate(depot, through(&open_link, "LIMIT-4")).await,
        AppleAuthenticateOutcome::DeviceLimitReached
    );

    assert_eq!(
        ok(depot
            .apple_enrollment_device_count(&tenant, &small_link)
            .await),
        1
    );
    assert_eq!(
        ok(depot
            .apple_enrollment_device_count(&tenant, &open_link)
            .await),
        2
    );

    apple_authenticated(depot, through(&small_link, "LIMIT-1")).await;
    ok(depot.apple_device_checkout(&tenant, &third.id, now).await);
    apple_authenticated(depot, through(&open_link, "LIMIT-4")).await;
}

async fn test_apple_devices(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Apple Devices").await;
    let now = apple_timestamp("2026-03-01T00:00:00Z");

    let cert = ok(depot
        .apple_certificate_create(NewAppleIssuedCertificate {
            id: "apple-cert-device-1".to_owned(),
            tenant_id: tenant.clone(),
            device_id: None,
            serial: format!("apple-serial-{}", new_id::<TenantId>()),
            issuer_id: "apple-issuer".to_owned(),
            certificate_chain_pem: "-----BEGIN CERTIFICATE-----\ntest\n-----END CERTIFICATE-----"
                .to_owned(),
            issued_at: now,
            expires_at: now.add_days(365),
            binding: apple_binding(),
        })
        .await);
    assert_eq!(cert.device_id, None);
    assert_eq!(cert.revoked_at, None);

    let first = apple_authenticated(
        depot,
        AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: "apple-dev-1".to_owned(),
            udid: "UDID-APPLE-1".to_owned(),
            certificate_id: cert.id.clone(),
            enrollment_link_id: APPLE_LINK.to_owned(),
            tenant_max_devices: None,
            enrollment_id: Some("enroll-1".to_owned()),
            device_name: Some("Bob iPad".to_owned()),
            model: Some("iPad14,3".to_owned()),
            model_identifier: Some("iPad14,3".to_owned()),
            product_name: Some("iPad Pro".to_owned()),
            os_version: Some("18.1".to_owned()),
            build_version: Some("22B83".to_owned()),
            serial_number: Some("SER-ONE".to_owned()),
            now,
        },
    )
    .await;
    assert_eq!(first.id, "apple-dev-1");
    assert_eq!(first.tenant_id, tenant);
    assert_eq!(first.udid, "UDID-APPLE-1");
    assert_eq!(first.enrollment_id, Some("enroll-1".to_owned()));
    assert_eq!(first.serial_number, Some("SER-ONE".to_owned()));
    assert_eq!(first.device_name, Some("Bob iPad".to_owned()));
    assert_eq!(first.model, Some("iPad14,3".to_owned()));
    assert_eq!(first.model_identifier, Some("iPad14,3".to_owned()));
    assert_eq!(first.product_name, Some("iPad Pro".to_owned()));
    assert_eq!(first.os_version, Some("18.1".to_owned()));
    assert_eq!(first.build_version, Some("22B83".to_owned()));
    assert_eq!(first.supervised, None);
    assert_eq!(first.state, AppleDeviceState::Enrolling);
    assert_eq!(first.certificate_id, Some(cert.id.clone()));
    assert_eq!(first.topic, None);
    assert_eq!(first.push_token, None);
    assert_eq!(first.push_magic, None);
    assert_eq!(first.unlock_token, None);
    assert_eq!(first.bootstrap_token, None);
    assert_eq!(first.facts, "{}");
    assert_eq!(first.manifest_token, None);
    assert_eq!(first.last_check_in_at, Some(now));
    assert_eq!(first.enrolled_at, None);
    assert_eq!(first.unenrolled_at, None);
    assert_eq!(first.created_at, now);

    let bound_cert = some(
        ok(depot.apple_certificate_get(&tenant, &cert.id).await),
        "bound certificate",
    );
    assert_eq!(bound_cert.device_id, Some("apple-dev-1".to_owned()));

    assert_eq!(
        ok(depot.apple_device_get(&tenant, "apple-dev-1").await),
        Some(first.clone())
    );
    assert_eq!(
        ok(depot
            .apple_device_get_by_udid(&tenant, "UDID-APPLE-1")
            .await),
        Some(first.clone())
    );
    assert_eq!(
        ok(depot.apple_device_get_by_certificate(&cert.id).await),
        Some(first.clone())
    );
    assert_eq!(ok(depot.apple_device_get(&tenant, "missing").await), None);
    assert_eq!(
        ok(depot.apple_device_get_by_udid(&tenant, "MISSING").await),
        None
    );

    let now2 = now.add_minutes(1);
    let enrolled = some(
        ok(depot
            .apple_device_token_update(
                &tenant,
                "apple-dev-1",
                AppleTokenUpdateInput {
                    topic: "com.apple.mgmt.External.topic".to_owned(),
                    token: vec![1, 2, 3, 4],
                    push_magic: "magic-1".to_owned(),
                    unlock_token: Some(vec![9, 9, 9]),
                    awaiting_configuration: Some(false),
                    now: now2,
                },
            )
            .await),
        "token updated device",
    );
    assert_eq!(enrolled.state, AppleDeviceState::Enrolled);
    assert_eq!(enrolled.enrolled_at, Some(now2));
    assert_eq!(enrolled.last_check_in_at, Some(now2));
    assert_eq!(
        enrolled.topic,
        Some("com.apple.mgmt.External.topic".to_owned())
    );
    assert_eq!(enrolled.push_token, Some(vec![1, 2, 3, 4]));
    assert_eq!(enrolled.push_magic, Some("magic-1".to_owned()));
    assert_eq!(enrolled.unlock_token, Some(vec![9, 9, 9]));
    assert_eq!(enrolled.supervised, None);
    let now_supervised = now2.add_seconds(1);
    assert!(ok(depot
        .apple_device_set_supervised(&tenant, "apple-dev-1", true, now_supervised)
        .await));
    let supervised = some(
        ok(depot.apple_device_get(&tenant, "apple-dev-1").await),
        "supervised device",
    );
    assert_eq!(supervised.supervised, Some(true));
    assert_eq!(supervised.last_check_in_at, Some(now_supervised));
    assert!(ok(depot
        .apple_device_set_supervised(&tenant, "apple-dev-1", false, now_supervised)
        .await));
    assert_eq!(
        some(
            ok(depot.apple_device_get(&tenant, "apple-dev-1").await),
            "unsupervised device",
        )
        .supervised,
        Some(false)
    );
    assert!(!ok(depot
        .apple_device_set_supervised(&tenant, "missing", true, now_supervised)
        .await));
    assert_eq!(
        ok(depot
            .apple_device_token_update(
                &tenant,
                "missing",
                AppleTokenUpdateInput {
                    topic: "topic".to_owned(),
                    token: vec![1],
                    push_magic: "magic".to_owned(),
                    unlock_token: None,
                    awaiting_configuration: None,
                    now: now2,
                },
            )
            .await),
        None
    );

    let second = apple_authenticated(
        depot,
        AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: "apple-dev-2".to_owned(),
            udid: "UDID-APPLE-2".to_owned(),
            certificate_id: "cert-other".to_owned(),
            enrollment_link_id: APPLE_LINK.to_owned(),
            tenant_max_devices: None,
            enrollment_id: Some("enroll-2".to_owned()),
            device_name: Some("Alice Café iPhone".to_owned()),
            model: Some("iPhone15,2".to_owned()),
            model_identifier: None,
            product_name: Some("iPhone".to_owned()),
            os_version: Some("18.0".to_owned()),
            build_version: None,
            serial_number: Some("SER-ABC".to_owned()),
            now: now2,
        },
    )
    .await;
    assert_eq!(second.id, "apple-dev-2");
    assert_eq!(second.state, AppleDeviceState::Enrolling);
    assert_eq!(ok(depot.apple_device_count(&tenant).await), 2);

    let page1 = ok(depot
        .apple_device_list(
            &tenant,
            AppleDeviceFilter {
                state: None,
                search: None,
                limit: 1,
                cursor: None,
            },
        )
        .await);
    assert_eq!(page1.items.len(), 1);
    assert_eq!(page1.items[0].id, "apple-dev-1");
    assert_eq!(page1.next_cursor, Some("apple-dev-1".to_owned()));
    let page2 = ok(depot
        .apple_device_list(
            &tenant,
            AppleDeviceFilter {
                state: None,
                search: None,
                limit: 1,
                cursor: page1.next_cursor.clone(),
            },
        )
        .await);
    assert_eq!(page2.items.len(), 1);
    assert_eq!(page2.items[0].id, "apple-dev-2");
    assert_eq!(page2.next_cursor, None);

    let searched = ok(depot
        .apple_device_list(
            &tenant,
            AppleDeviceFilter {
                state: None,
                search: Some("aLiCe".to_owned()),
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert_eq!(searched.items.len(), 1);
    assert_eq!(searched.items[0].id, "apple-dev-2");
    let searched_serial = ok(depot
        .apple_device_list(
            &tenant,
            AppleDeviceFilter {
                state: None,
                search: Some("ser-abc".to_owned()),
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert_eq!(searched_serial.items.len(), 1);
    assert_eq!(searched_serial.items[0].id, "apple-dev-2");
    let searched_unicode = ok(depot
        .apple_device_list(
            &tenant,
            AppleDeviceFilter {
                state: None,
                search: Some("CAFÉ".to_owned()),
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert_eq!(searched_unicode.items.len(), 1);
    assert_eq!(searched_unicode.items[0].id, "apple-dev-2");
    let enrolling = ok(depot
        .apple_device_list(
            &tenant,
            AppleDeviceFilter {
                state: Some(AppleDeviceState::Enrolling),
                search: None,
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert_eq!(enrolling.items.len(), 1);
    assert_eq!(enrolling.items[0].id, "apple-dev-2");
    let enrolled_list = ok(depot
        .apple_device_list(
            &tenant,
            AppleDeviceFilter {
                state: Some(AppleDeviceState::Enrolled),
                search: None,
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert_eq!(enrolled_list.items.len(), 1);
    assert_eq!(enrolled_list.items[0].id, "apple-dev-1");

    let now3 = now.add_minutes(3);
    assert!(ok(depot
        .apple_device_set_bootstrap_token(&tenant, "apple-dev-1", Some(vec![7, 8]), now3)
        .await));
    let updated = some(
        ok(depot.apple_device_get(&tenant, "apple-dev-1").await),
        "bootstrap device",
    );
    assert_eq!(updated.bootstrap_token, Some(vec![7, 8]));
    assert_eq!(updated.last_check_in_at, Some(now3));
    assert!(!ok(depot
        .apple_device_set_bootstrap_token(&tenant, "missing", Some(vec![7]), now3)
        .await));
    assert!(ok(depot
        .apple_device_set_bootstrap_token(&tenant, "apple-dev-1", None, now3)
        .await));
    assert_eq!(
        some(
            ok(depot.apple_device_get(&tenant, "apple-dev-1").await),
            "device"
        )
        .bootstrap_token,
        None
    );

    let now4 = now.add_minutes(4);
    let manifest = sha("apple-manifest-1");
    assert!(ok(depot
        .apple_device_set_facts(
            &tenant,
            "apple-dev-1",
            "{\"os\":\"18.1\"}",
            Some(&manifest),
            now4
        )
        .await));
    let updated = some(
        ok(depot.apple_device_get(&tenant, "apple-dev-1").await),
        "facts device",
    );
    assert_eq!(updated.facts, "{\"os\":\"18.1\"}");
    assert_eq!(updated.manifest_token, Some(manifest.clone()));
    assert_eq!(updated.last_check_in_at, Some(now4));
    assert!(!ok(depot
        .apple_device_set_facts(&tenant, "missing", "{}", None, now4)
        .await));

    let now5 = now.add_minutes(5);
    let manifest2 = sha("apple-manifest-2");
    assert!(ok(depot
        .apple_device_set_manifest(&tenant, "apple-dev-1", &manifest2, now5)
        .await));
    assert_eq!(
        some(
            ok(depot.apple_device_get(&tenant, "apple-dev-1").await),
            "device"
        )
        .manifest_token,
        Some(manifest2.clone())
    );
    assert!(!ok(depot
        .apple_device_set_manifest(&tenant, "missing", &manifest2, now5)
        .await));

    let now6 = now.add_minutes(6);
    assert!(ok(depot
        .apple_device_touch(&tenant, "apple-dev-1", now6)
        .await));
    assert_eq!(
        some(
            ok(depot.apple_device_get(&tenant, "apple-dev-1").await),
            "device"
        )
        .last_check_in_at,
        Some(now6)
    );
    assert!(!ok(depot
        .apple_device_touch(&tenant, "missing", now6)
        .await));

    assert!(ok(depot
        .apple_device_clear_push(&tenant, "apple-dev-1")
        .await));
    let cleared = some(
        ok(depot.apple_device_get(&tenant, "apple-dev-1").await),
        "cleared device",
    );
    assert_eq!(cleared.topic, None);
    assert_eq!(cleared.push_token, None);
    assert_eq!(cleared.push_magic, None);
    assert_eq!(cleared.unlock_token, Some(vec![9, 9, 9]));
    assert!(!ok(depot.apple_device_clear_push(&tenant, "missing").await));

    let now7 = now.add_minutes(7);
    let unenrolling = match ok(depot
        .apple_device_set_state(&tenant, "apple-dev-1", AppleDeviceState::Unenrolling, now7)
        .await)
    {
        AppleDeviceStateUpdate::Updated(device) => device,
        other => panic!("unexpected unenrolling transition: {other:?}"),
    };
    assert_eq!(unenrolling.state, AppleDeviceState::Unenrolling);
    assert_eq!(unenrolling.unenrolled_at, None);
    let now8 = now.add_minutes(8);
    let unenrolled = match ok(depot
        .apple_device_set_state(&tenant, "apple-dev-1", AppleDeviceState::Unenrolled, now8)
        .await)
    {
        AppleDeviceStateUpdate::Updated(device) => device,
        other => panic!("unexpected unenrolled transition: {other:?}"),
    };
    assert_eq!(unenrolled.state, AppleDeviceState::Unenrolled);
    assert_eq!(unenrolled.unenrolled_at, Some(now8));
    assert_eq!(
        ok(depot
            .apple_device_set_state(&tenant, "missing", AppleDeviceState::Revoked, now8)
            .await),
        AppleDeviceStateUpdate::NotFound
    );
    assert!(matches!(
        ok(depot
            .apple_device_set_state(&tenant, "apple-dev-1", AppleDeviceState::Revoked, now8)
            .await),
        AppleDeviceStateUpdate::InvalidTransition(device)
            if device.state == AppleDeviceState::Unenrolled
    ));

    let checked_out = some(
        ok(depot
            .apple_device_checkout(&tenant, "apple-dev-2", now8)
            .await),
        "checked out device",
    );
    assert_eq!(checked_out.state, AppleDeviceState::Unenrolled);
    assert_eq!(checked_out.unenrolled_at, Some(now8));
    assert_eq!(checked_out.last_check_in_at, Some(now8));
    assert_eq!(checked_out.topic, None);
    assert_eq!(ok(depot.apple_device_count(&tenant).await), 0);
    assert_eq!(
        ok(depot.apple_device_checkout(&tenant, "missing", now8).await),
        None
    );

    let now9 = now.add_minutes(9);
    let reauthenticated = apple_authenticated(
        depot,
        AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: "should-not-be-used".to_owned(),
            udid: "UDID-APPLE-1".to_owned(),
            certificate_id: "cert-reenroll".to_owned(),
            enrollment_link_id: APPLE_LINK.to_owned(),
            tenant_max_devices: None,
            enrollment_id: Some("enroll-1b".to_owned()),
            device_name: Some("Bob iPad 2".to_owned()),
            model: Some("iPad14,3".to_owned()),
            model_identifier: None,
            product_name: None,
            os_version: Some("18.2".to_owned()),
            build_version: None,
            serial_number: Some("SER-ONE".to_owned()),
            now: now9,
        },
    )
    .await;
    assert_eq!(reauthenticated.id, "apple-dev-1");
    assert_eq!(reauthenticated.created_at, now);
    assert_eq!(reauthenticated.state, AppleDeviceState::Enrolling);
    assert_eq!(
        reauthenticated.certificate_id,
        Some("cert-reenroll".to_owned())
    );
    assert_eq!(reauthenticated.enrollment_id, Some("enroll-1b".to_owned()));
    assert_eq!(reauthenticated.device_name, Some("Bob iPad 2".to_owned()));
    assert_eq!(reauthenticated.os_version, Some("18.2".to_owned()));
    assert_eq!(reauthenticated.model_identifier, None);
    assert_eq!(reauthenticated.product_name, None);
    assert_eq!(reauthenticated.facts, "{}");
    assert_eq!(reauthenticated.manifest_token, None);
    assert_eq!(reauthenticated.topic, None);
    assert_eq!(reauthenticated.push_token, None);
    assert_eq!(reauthenticated.push_magic, None);
    assert_eq!(reauthenticated.unlock_token, None);
    assert_eq!(reauthenticated.bootstrap_token, None);
    assert_eq!(reauthenticated.enrolled_at, None);
    assert_eq!(reauthenticated.unenrolled_at, None);
    assert_eq!(reauthenticated.last_check_in_at, Some(now9));
    let checked_out1 = some(
        ok(depot
            .apple_device_checkout(&tenant, "apple-dev-1", now.add_minutes(10))
            .await),
        "checked out first device",
    );
    assert_eq!(checked_out1.state, AppleDeviceState::Unenrolled);

    let channel_time = now.add_minutes(20);
    let channel = ok(depot
        .apple_user_channel_upsert(NewAppleUserChannel {
            tenant_id: tenant.clone(),
            device_id: "apple-dev-1".to_owned(),
            user_id: "user-1".to_owned(),
            enrollment_id: Some("enroll-1".to_owned()),
            user_short_name: Some("bob".to_owned()),
            user_long_name: Some("Bob iPad".to_owned()),
            topic: Some("com.apple.mgmt.User.topic".to_owned()),
            push_token: Some(vec![5, 6]),
            push_magic: Some("user-magic".to_owned()),
            configured: false,
            now: channel_time,
        })
        .await);
    assert_eq!(channel.tenant_id, tenant);
    assert_eq!(channel.device_id, "apple-dev-1");
    assert_eq!(channel.user_id, "user-1");
    assert_eq!(channel.enrollment_id, Some("enroll-1".to_owned()));
    assert_eq!(channel.user_short_name, Some("bob".to_owned()));
    assert_eq!(channel.user_long_name, Some("Bob iPad".to_owned()));
    assert_eq!(channel.topic, Some("com.apple.mgmt.User.topic".to_owned()));
    assert_eq!(channel.push_token, Some(vec![5, 6]));
    assert_eq!(channel.push_magic, Some("user-magic".to_owned()));
    assert!(!channel.configured);
    assert_eq!(channel.created_at, channel_time);
    assert_eq!(channel.updated_at, channel_time);

    let channel_time2 = channel_time.add_minutes(1);
    let updated_channel = ok(depot
        .apple_user_channel_upsert(NewAppleUserChannel {
            tenant_id: tenant.clone(),
            device_id: "apple-dev-1".to_owned(),
            user_id: "user-1".to_owned(),
            enrollment_id: Some("enroll-1b".to_owned()),
            user_short_name: Some("bobby".to_owned()),
            user_long_name: Some("Bob iPad 2".to_owned()),
            topic: Some("com.apple.mgmt.User.topic2".to_owned()),
            push_token: Some(vec![5, 6, 7]),
            push_magic: Some("user-magic-2".to_owned()),
            configured: true,
            now: channel_time2,
        })
        .await);
    assert_eq!(updated_channel.created_at, channel_time);
    assert_eq!(updated_channel.updated_at, channel_time2);
    assert_eq!(updated_channel.enrollment_id, Some("enroll-1b".to_owned()));
    assert_eq!(updated_channel.user_short_name, Some("bobby".to_owned()));
    assert_eq!(
        updated_channel.user_long_name,
        Some("Bob iPad 2".to_owned())
    );
    assert_eq!(
        updated_channel.topic,
        Some("com.apple.mgmt.User.topic2".to_owned())
    );
    assert_eq!(updated_channel.push_token, Some(vec![5, 6, 7]));
    assert_eq!(updated_channel.push_magic, Some("user-magic-2".to_owned()));
    assert!(updated_channel.configured);

    ok(depot
        .apple_user_channel_upsert(NewAppleUserChannel {
            tenant_id: tenant.clone(),
            device_id: "apple-dev-1".to_owned(),
            user_id: "user-2".to_owned(),
            enrollment_id: None,
            user_short_name: Some("alice".to_owned()),
            user_long_name: None,
            topic: None,
            push_token: None,
            push_magic: None,
            configured: false,
            now: channel_time2,
        })
        .await);
    let channels = ok(depot.apple_user_channel_list(&tenant, "apple-dev-1").await);
    assert_eq!(channels.len(), 2);
    assert_eq!(channels[0].user_id, "user-1");
    assert_eq!(channels[1].user_id, "user-2");
    assert_eq!(
        ok(depot
            .apple_user_channel_get(&tenant, "apple-dev-1", "user-1")
            .await),
        Some(updated_channel.clone())
    );
    assert_eq!(
        ok(depot
            .apple_user_channel_get(&tenant, "apple-dev-1", "missing")
            .await),
        None
    );
    assert!(ok(depot
        .apple_user_channel_clear_push(&tenant, "apple-dev-1", "user-1")
        .await));
    let cleared_channel = some(
        ok(depot
            .apple_user_channel_get(&tenant, "apple-dev-1", "user-1")
            .await),
        "cleared channel",
    );
    assert_eq!(cleared_channel.topic, None);
    assert_eq!(cleared_channel.push_token, None);
    assert_eq!(cleared_channel.push_magic, None);
    assert!(cleared_channel.configured);
    assert!(!ok(depot
        .apple_user_channel_clear_push(&tenant, "apple-dev-1", "missing")
        .await));
}

async fn test_apple_enrollment_scep(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Apple Enrollment").await;
    let now = apple_timestamp("2026-03-02T00:00:00Z");
    let token_sha256 = unique_bytes();
    let enrollment = ok(depot
        .apple_enrollment_create(NewAppleEnrollment {
            id: "apple-enrollment-1".to_owned(),
            tenant_id: tenant.clone(),
            token_sha256,
            expires_at: now.add_days(7),
            max_devices: Some(25),
            created_at: now,
        })
        .await);
    assert_eq!(enrollment.id, "apple-enrollment-1");
    assert_eq!(enrollment.tenant_id, tenant);
    assert_eq!(enrollment.token_sha256, token_sha256.to_vec());
    assert_eq!(enrollment.expires_at, now.add_days(7));
    assert_eq!(enrollment.max_devices, Some(25));
    assert_eq!(enrollment.created_at, now);
    assert_eq!(
        ok(depot.apple_enrollment_get_by_token(&token_sha256).await),
        Some(enrollment)
    );
    assert_eq!(
        ok(depot.apple_enrollment_get_by_token(&unique_bytes()).await),
        None
    );
    assert!(ok(depot
        .apple_enrollment_delete(&tenant, "apple-enrollment-1")
        .await));
    assert!(!ok(depot
        .apple_enrollment_delete(&tenant, "apple-enrollment-1")
        .await));
    assert_eq!(
        ok(depot.apple_enrollment_get_by_token(&token_sha256).await),
        None
    );

    let challenge = unique_bytes();
    let expires_at = now.add_minutes(10);
    ok(depot
        .apple_scep_challenge_create(NewAppleScepChallenge {
            challenge_sha256: challenge,
            tenant_id: tenant.clone(),
            enrollment_id: "apple-enrollment-1".to_owned(),
            udid: "UDID-SCEP".to_owned(),
            serial_number: "SER-SCEP".to_owned(),
            expires_at,
            created_at: now,
        })
        .await);
    let consumed = some(
        ok(depot.apple_scep_challenge_consume(&challenge, now).await),
        "consumed SCEP challenge",
    );
    assert_eq!(consumed.challenge_sha256, challenge.to_vec());
    assert_eq!(consumed.tenant_id, tenant);
    assert_eq!(consumed.enrollment_id, "apple-enrollment-1");
    assert_eq!(consumed.expires_at, expires_at);
    assert_eq!(consumed.consumed_at, Some(now));
    assert_eq!(consumed.created_at, now);
    assert_eq!(
        ok(depot
            .apple_scep_challenge_consume(&challenge, now.add_seconds(1))
            .await),
        None
    );

    let expired = unique_bytes();
    ok(depot
        .apple_scep_challenge_create(NewAppleScepChallenge {
            challenge_sha256: expired,
            tenant_id: tenant.clone(),
            enrollment_id: "apple-enrollment-1".to_owned(),
            udid: "UDID-SCEP".to_owned(),
            serial_number: "SER-SCEP".to_owned(),
            expires_at: now.add_minutes(-1),
            created_at: now.add_minutes(-2),
        })
        .await);
    assert_eq!(
        ok(depot.apple_scep_challenge_consume(&expired, now).await),
        None
    );
    assert_eq!(
        ok(depot
            .apple_scep_challenge_consume(&unique_bytes(), now)
            .await),
        None
    );
}

async fn test_apple_ca_certs(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Apple CA").await;
    let now = apple_timestamp("2026-03-03T00:00:00Z");
    assert_eq!(ok(depot.apple_ca_current(&tenant).await), None);
    assert!(ok(depot.apple_ca_history(&tenant).await).is_empty());

    let first = ok(depot
        .apple_ca_add(NewAppleCa {
            tenant_id: tenant.clone(),
            issuer_id: "issuer-1".to_owned(),
            generation: 1,
            cert_pem: "-----BEGIN CERTIFICATE-----\nca1\n-----END CERTIFICATE-----".to_owned(),
            key_storage_key: "apple-ca-key-1".to_owned(),
            created_at: now,
            not_after: now.add_days(365),
        })
        .await);
    assert_eq!(first.generation, 1);
    assert!(first.is_current);
    assert_eq!(first.retired_at, None);
    assert_eq!(
        ok(depot.apple_ca_current(&tenant).await),
        Some(first.clone())
    );

    let now2 = now.add_days(30);
    let second = ok(depot
        .apple_ca_add(NewAppleCa {
            tenant_id: tenant.clone(),
            issuer_id: "issuer-2".to_owned(),
            generation: 2,
            cert_pem: "-----BEGIN CERTIFICATE-----\nca2\n-----END CERTIFICATE-----".to_owned(),
            key_storage_key: "apple-ca-key-2".to_owned(),
            created_at: now2,
            not_after: now2.add_days(365),
        })
        .await);
    assert_eq!(second.generation, 2);
    assert!(second.is_current);
    assert_eq!(second.retired_at, None);
    assert_eq!(
        ok(depot.apple_ca_current(&tenant).await),
        Some(second.clone())
    );
    let history = ok(depot.apple_ca_history(&tenant).await);
    assert_eq!(history.len(), 2);
    assert_eq!(history[0], second);
    assert_eq!(history[1].generation, 1);
    assert!(!history[1].is_current);
    assert_eq!(history[1].retired_at, Some(now2));

    let serial = format!("apple-cert-serial-{}", new_id::<TenantId>());
    let certificate = ok(depot
        .apple_certificate_create(NewAppleIssuedCertificate {
            id: "apple-cert-1".to_owned(),
            tenant_id: tenant.clone(),
            device_id: None,
            serial: serial.clone(),
            issuer_id: "issuer-2".to_owned(),
            certificate_chain_pem: "-----BEGIN CERTIFICATE-----\ndev\n-----END CERTIFICATE-----"
                .to_owned(),
            issued_at: now2,
            expires_at: now2.add_days(90),
            binding: apple_binding(),
        })
        .await);
    assert_eq!(certificate.device_id, None);
    assert_eq!(certificate.revoked_at, None);
    assert_eq!(
        ok(depot.apple_certificate_find_by_serial(&serial).await),
        Some(certificate.clone())
    );
    assert_eq!(
        ok(depot
            .apple_certificate_find_by_serial("missing-serial")
            .await),
        None
    );
    assert_eq!(
        ok(depot.apple_certificate_get(&tenant, "apple-cert-1").await),
        Some(certificate.clone())
    );
    assert_eq!(
        ok(depot.apple_certificate_get(&tenant, "missing").await),
        None
    );
    assert!(ok(depot
        .apple_certificate_bind_device(&tenant, "apple-cert-1", "apple-device-a")
        .await));
    let bound = some(
        ok(depot.apple_certificate_get(&tenant, "apple-cert-1").await),
        "bound certificate",
    );
    assert_eq!(bound.device_id, Some("apple-device-a".to_owned()));
    assert!(!ok(depot
        .apple_certificate_bind_device(&tenant, "missing", "apple-device-a")
        .await));

    let now3 = now2.add_days(1);
    assert_eq!(
        ok(depot
            .apple_certificate_revoke_for_device(&tenant, "apple-device-a", now3)
            .await),
        1
    );
    assert_eq!(
        ok(depot
            .apple_certificate_revoke_for_device(&tenant, "apple-device-a", now3)
            .await),
        0
    );
    let revoked = some(
        ok(depot.apple_certificate_get(&tenant, "apple-cert-1").await),
        "revoked certificate",
    );
    assert_eq!(revoked.revoked_at, Some(now3));
    assert_eq!(
        ok(depot
            .apple_certificate_revoke_for_device(&tenant, "other-device", now3)
            .await),
        0
    );
}

async fn test_apple_commands(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Apple Commands").await;
    let now = apple_timestamp("2026-03-04T00:00:00Z");
    let device_id = "apple-device-commands";

    let first = ok(depot
        .apple_command_queue(NewAppleCommand {
            id: "apple-cmd-1".to_owned(),
            tenant_id: tenant.clone(),
            device_id: device_id.to_owned(),
            user_id: None,
            command_type: "InstalledApplicationList".to_owned(),
            payload: "{}".to_owned(),
            created_at: now,
        })
        .await);
    assert_eq!(first.state, "queued");
    assert_eq!(first.delivered_at, None);
    assert_eq!(first.acknowledged_at, None);
    assert_eq!(first.result, None);

    let user_command = ok(depot
        .apple_command_queue(NewAppleCommand {
            id: "apple-cmd-user".to_owned(),
            tenant_id: tenant.clone(),
            device_id: device_id.to_owned(),
            user_id: Some("user-1".to_owned()),
            command_type: "UserList".to_owned(),
            payload: "{}".to_owned(),
            created_at: now.add_seconds(-1),
        })
        .await);
    assert_eq!(user_command.user_id, Some("user-1".to_owned()));

    let second = ok(depot
        .apple_command_queue(NewAppleCommand {
            id: "apple-cmd-2".to_owned(),
            tenant_id: tenant.clone(),
            device_id: device_id.to_owned(),
            user_id: None,
            command_type: "DeviceInformation".to_owned(),
            payload: "{\"queries\":[]}".to_owned(),
            created_at: now.add_seconds(1),
        })
        .await);
    assert_eq!(second.id, "apple-cmd-2");

    let now2 = now.add_minutes(1);
    let delivered = some(
        ok(depot.apple_command_next(&tenant, device_id, now2).await),
        "first delivered command",
    );
    assert_eq!(delivered.id, "apple-cmd-1");
    assert_eq!(delivered.state, "delivered");
    assert_eq!(delivered.delivered_at, Some(now2));
    assert_eq!(delivered.acknowledged_at, None);
    assert_eq!(
        ok(depot.apple_command_next(&tenant, device_id, now2).await).map(|command| command.id),
        Some("apple-cmd-2".to_owned())
    );
    assert_eq!(
        ok(depot.apple_command_next(&tenant, device_id, now2).await),
        None
    );

    let now3 = now.add_minutes(2);
    assert!(ok(depot
        .apple_command_complete(
            &tenant,
            "apple-cmd-1",
            "acknowledged",
            Some("{\"ok\":true}"),
            now3
        )
        .await));
    assert!(!ok(depot
        .apple_command_complete(
            &tenant,
            "apple-cmd-1",
            "acknowledged",
            Some("{\"ok\":true}"),
            now3
        )
        .await));
    assert!(!ok(depot
        .apple_command_complete(&tenant, "missing", "acknowledged", None, now3)
        .await));

    let listed = ok(depot.apple_command_list(&tenant, device_id).await);
    assert_eq!(listed.len(), 3);
    assert_eq!(listed[0].id, "apple-cmd-user");
    assert_eq!(listed[1].id, "apple-cmd-1");
    assert_eq!(listed[2].id, "apple-cmd-2");
    assert_eq!(listed[1].state, "acknowledged");
    assert_eq!(listed[1].acknowledged_at, Some(now3));
    assert_eq!(listed[1].result, Some("{\"ok\":true}".to_owned()));
    assert_eq!(listed[2].state, "delivered");
}

async fn test_apple_command_not_now(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Apple Command NotNow").await;
    let actor = Actor::Account {
        email: email("notnow-actor"),
    };
    let now = test_now();
    let device = apple_authenticated(
        depot,
        AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: "apple-notnow-device".to_owned(),
            udid: "UDID-NOTNOW".to_owned(),
            certificate_id: "cert-notnow".to_owned(),
            enrollment_link_id: APPLE_LINK.to_owned(),
            tenant_max_devices: None,
            enrollment_id: None,
            device_name: None,
            model: None,
            model_identifier: None,
            product_name: None,
            os_version: None,
            build_version: None,
            serial_number: None,
            now,
        },
    )
    .await;
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-apple-notnow",
                &device.id,
                DevicePlatform::Apple,
                "restart",
                now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .apple_command_queue(NewAppleCommand {
            id: "act-apple-notnow".to_owned(),
            tenant_id: tenant.clone(),
            device_id: device.id.clone(),
            user_id: None,
            command_type: "restart".to_owned(),
            payload: "{}".to_owned(),
            created_at: now,
        })
        .await);

    let delivered = some(
        ok(depot
            .apple_command_next(&tenant, &device.id, now.add_seconds(1))
            .await),
        "initial delivery",
    );
    assert_eq!(delivered.state, "delivered");

    assert!(ok(depot
        .apple_command_complete(
            &tenant,
            "act-apple-notnow",
            "NotNow",
            Some("[]"),
            now.add_seconds(2),
        )
        .await));

    let command = some(
        ok(depot.apple_command_list(&tenant, &device.id).await)
            .into_iter()
            .find(|command| command.id == "act-apple-notnow"),
        "NotNow command",
    );
    assert_eq!(command.state, "queued");
    assert_eq!(command.acknowledged_at, None);
    assert_eq!(command.result, None);

    let action = some(
        ok(depot
            .device_action_get(&tenant, &device.id, "act-apple-notnow")
            .await),
        "NotNow action",
    );
    assert_eq!(action.delivered_at, Some(now.add_seconds(1)));
    assert_eq!(action.acknowledged_at, None);
    assert_eq!(action.completed_at, None);
    assert_eq!(action.failed_at, None);
    assert_eq!(action.error, None);

    let redelivered = some(
        ok(depot
            .apple_command_next(&tenant, &device.id, now.add_seconds(3))
            .await),
        "redelivered command",
    );
    assert_eq!(redelivered.id, "act-apple-notnow");
    assert_eq!(redelivered.state, "delivered");
    assert_eq!(redelivered.delivered_at, Some(now.add_seconds(3)));

    assert!(ok(depot
        .apple_command_complete(
            &tenant,
            "act-apple-notnow",
            "Acknowledged",
            Some("{}"),
            now.add_seconds(4),
        )
        .await));
    let completed_action = some(
        ok(depot
            .device_action_get(&tenant, &device.id, "act-apple-notnow")
            .await),
        "completed action",
    );
    assert_eq!(completed_action.acknowledged_at, Some(now.add_seconds(4)));
    assert_eq!(completed_action.completed_at, Some(now.add_seconds(4)));
    assert_eq!(completed_action.failed_at, None);
}

async fn test_apple_apns_requests(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Apple APNs").await;
    let now = apple_timestamp("2026-03-05T00:00:00Z");
    let creator = account(&email("apple-apns-creator"));
    let created = ok(depot
        .apple_apns_request_create(NewAppleApnsRequest {
            id: "apple-apns-1".to_owned(),
            tenant_id: tenant.clone(),
            apple_id: "apple-id-1".to_owned(),
            encrypted_key: "encrypted-key".to_owned(),
            csr_der: Some(vec![0x30, 0x82, 0x01]),
            created_by: creator.clone(),
            created_at: now,
        })
        .await);
    assert_eq!(created.state, "pending");
    assert_eq!(created.created_by, creator);
    assert_eq!(created.imported_by, None);
    assert_eq!(
        ok(depot.apple_apns_request_get(&tenant, "apple-apns-1").await),
        Some(created)
    );
    assert_eq!(
        ok(depot.apple_apns_request_get(&tenant, "missing").await),
        None
    );
    assert_eq!(
        ok(depot
            .apple_apns_request_get(&new_id::<TenantId>(), "apple-apns-1")
            .await),
        None
    );

    let now2 = now.add_minutes(1);
    let without_link = ok(depot
        .apple_apns_request_create(NewAppleApnsRequest {
            id: "apple-apns-2".to_owned(),
            tenant_id: tenant.clone(),
            apple_id: "apple-id-2".to_owned(),
            encrypted_key: "encrypted-key-2".to_owned(),
            csr_der: None,
            created_by: creator.clone(),
            created_at: now2,
        })
        .await);
    assert_eq!(
        ok(depot.apple_apns_request_get(&tenant, "apple-apns-2").await),
        Some(without_link)
    );
    let listed = ok(depot.apple_apns_request_list(&tenant).await);
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].id, "apple-apns-2");
    assert_eq!(listed[1].id, "apple-apns-1");

    let now3 = now.add_minutes(2);
    let plist = vec![0x3c, 0x70, 0x6c, 0x69, 0x73, 0x74, 0x2f, 0x3e];
    assert!(ok(depot
        .apple_apns_request_set_state(&tenant, "apple-apns-1", "signed", Some(&plist), now3)
        .await));
    assert!(!ok(depot
        .apple_apns_request_set_state(&tenant, "missing", "denied", None, now3)
        .await));
    let updated = some(
        ok(depot.apple_apns_request_get(&tenant, "apple-apns-1").await),
        "signed APNs request",
    );
    assert_eq!(updated.state, "signed");
    assert_eq!(updated.plist, Some(plist));
    assert_eq!(updated.updated_at, now3);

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
    assert!(ok(depot
        .apple_apns_request_complete(&tenant, "apple-apns-1", import.clone())
        .await));
    assert!(!ok(depot
        .apple_apns_request_complete(&tenant, "missing", import.clone())
        .await));
    let completed = some(
        ok(depot.apple_apns_request_get(&tenant, "apple-apns-1").await),
        "completed APNs request",
    );
    assert_eq!(completed.state, "imported");
    assert_eq!(completed.certificate_pem, Some(import.certificate_pem));
    assert_eq!(completed.topic, Some(import.topic));
    assert_eq!(completed.fingerprint, Some(import.fingerprint));
    assert_eq!(completed.not_before, Some(import.not_before));
    assert_eq!(completed.not_after, Some(import.not_after));
    assert_eq!(completed.imported_by, Some(importer));
    assert_eq!(completed.completed_at, Some(now4));
    assert_eq!(completed.updated_at, now4);
}

async fn test_tenant_services(depot: &dyn Depot) {
    let owner = email("services-owner");
    let tenant = new_id::<TenantId>();
    let now = ok(Timestamp::parse("2026-06-01T00:00:00Z"));
    ok(depot
        .tenant_create(
            NewTenant {
                id: tenant.clone(),
                name: "Services".to_owned(),
                created_at: now,
            },
            &owner,
        )
        .await);
    assert_eq!(ok(depot.tenant_accounts_list(&tenant).await), vec![owner]);

    let link = TenantServiceLink {
        tenant_id: tenant.clone(),
        link_id: format!("tl_{}", new_id::<TenantId>()),
        status: TenantServiceLinkStatus::Pending,
        encrypted_private_key: Some(b"encrypted-key".to_vec()),
        next_private_key: None,
        billing_status: None,
        last_success_at: None,
        last_error_code: None,
        last_error_message: None,
        last_error_at: None,
        apns_expiry_notice: None,
        created_at: now,
    };
    ok(depot.tenant_service_link_save(&link).await);
    assert_eq!(
        ok(depot.tenant_service_link_get(&tenant).await),
        Some(link.clone())
    );
    assert!(
        ok(depot.tenant_service_link_list().await)
            .iter()
            .any(|item| item.tenant_id == tenant)
    );
    let active = TenantServiceLink {
        status: TenantServiceLinkStatus::Active,
        billing_status: Some("trialing".to_owned()),
        last_success_at: Some(now),
        last_error_code: Some("billing_required".to_owned()),
        last_error_message: Some("fix billing".to_owned()),
        last_error_at: Some(now),
        next_private_key: Some(b"next-key".to_vec()),
        apns_expiry_notice: Some("123:30".to_owned()),
        ..link.clone()
    };
    ok(depot.tenant_service_link_save(&active).await);
    assert_eq!(
        ok(depot.tenant_service_link_get(&tenant).await),
        Some(active.clone())
    );

    let id = format!("so_{}", new_id::<TenantId>());
    let row = ok(depot
        .service_outbox_insert(NewServiceOutboxRow {
            id: id.clone(),
            tenant_id: tenant.clone(),
            kind: ServiceOutboxKind::Email,
            payload: "encrypted payload".to_owned(),
            next_attempt_at: now,
            expires_at: now.add_days(1),
            created_at: now,
        })
        .await);
    assert_eq!(row.state, ServiceOutboxState::Pending);
    assert_eq!(
        ok(depot.service_outbox_get(&tenant, &id).await),
        Some(row.clone())
    );
    assert_eq!(
        ok(depot.service_outbox_list_for_tenant(&tenant).await),
        vec![row.clone()]
    );
    let claimed = ok(depot
        .service_outbox_claim_due(now, now.add_minutes(2), 10)
        .await);
    assert!(claimed.iter().any(|item| item.id == id));
    let claimed_again = ok(depot
        .service_outbox_claim_due(now, now.add_minutes(2), 10)
        .await);
    assert!(!claimed_again.iter().any(|item| item.id == id));
    let mut done = row.clone();
    done.state = ServiceOutboxState::Done;
    done.attempts = 1;
    done.result = Some("message-id".to_owned());
    done.completed_at = Some(now);
    assert!(ok(depot.service_outbox_save(&done).await));
    assert_eq!(ok(depot.service_outbox_get(&tenant, &id).await), Some(done));

    let failed_id = format!("so_{}", new_id::<TenantId>());
    ok(depot
        .service_outbox_insert(NewServiceOutboxRow {
            id: failed_id.clone(),
            tenant_id: tenant.clone(),
            kind: ServiceOutboxKind::ApnsSign,
            payload: "encrypted payload".to_owned(),
            next_attempt_at: now.add_days(2),
            expires_at: now.add_seconds(30),
            created_at: now,
        })
        .await);
    assert_eq!(ok(depot.service_outbox_make_due(&tenant, now).await), 1);
    let expired = ok(depot.service_outbox_expire(now.add_minutes(1)).await);
    assert_eq!(expired.len(), 1);
    assert_eq!(expired[0].id, failed_id);
    let stored = some(
        ok(depot.service_outbox_get(&tenant, &failed_id).await),
        "expired row",
    );
    assert_eq!(stored.state, ServiceOutboxState::Failed);
    assert_eq!(stored.last_error.as_deref(), Some("expired"));

    let pending_id = format!("so_{}", new_id::<TenantId>());
    ok(depot
        .service_outbox_insert(NewServiceOutboxRow {
            id: pending_id.clone(),
            tenant_id: tenant.clone(),
            kind: ServiceOutboxKind::Email,
            payload: "payload".to_owned(),
            next_attempt_at: now,
            expires_at: now.add_days(1),
            created_at: now,
        })
        .await);
    assert_eq!(
        ok(depot
            .service_outbox_fail_pending(&tenant, "revoked", now)
            .await),
        1
    );
    let stored = some(
        ok(depot.service_outbox_get(&tenant, &pending_id).await),
        "failed row",
    );
    assert_eq!(stored.state, ServiceOutboxState::Failed);
    assert!(ok(depot.service_outbox_prune(now.add_days(31)).await) >= 1);
    assert_eq!(ok(depot.service_outbox_get(&tenant, &id).await), None);

    assert!(ok(depot.tenant_service_link_delete(&tenant).await));
    assert_eq!(ok(depot.tenant_service_link_get(&tenant).await), None);
}

async fn test_tenant_active_device_count(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Active Devices").await;
    let start = apple_timestamp("2026-07-01T00:00:00Z");
    let end = apple_timestamp("2026-08-01T00:00:00Z");

    let android_in = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: android_in.id.clone(),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: android_in.facts.clone(),
            command_acks: Vec::new(),
            last_error: None,
            now: start,
        })
        .await);
    let android_at_end = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: android_at_end.id.clone(),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: android_at_end.facts.clone(),
            command_acks: Vec::new(),
            last_error: None,
            now: end,
        })
        .await);

    let mut apple_ids = Vec::new();
    for (t, index) in [
        (start.add_seconds(1), 0),
        (start.add_seconds(-1), 1),
        (end, 2),
    ] {
        let cert = ok(depot
            .apple_certificate_create(NewAppleIssuedCertificate {
                id: format!("active-cert-{}-{index}", new_id::<TenantId>()),
                tenant_id: tenant.clone(),
                device_id: None,
                serial: format!("active-serial-{}", new_id::<TenantId>()),
                issuer_id: "apple-issuer".to_owned(),
                certificate_chain_pem:
                    "-----BEGIN CERTIFICATE-----\ntest\n-----END CERTIFICATE-----".to_owned(),
                issued_at: start,
                expires_at: start.add_days(365),
                binding: apple_binding(),
            })
            .await);
        let apple = apple_authenticated(
            depot,
            AppleAuthenticateInput {
                tenant_id: tenant.clone(),
                new_device_id: format!("active-apple-{}", new_id::<TenantId>()),
                udid: format!("ACTIVE-UDID-{}", new_id::<TenantId>()),
                certificate_id: cert.id,
                enrollment_link_id: APPLE_LINK.to_owned(),
                tenant_max_devices: None,
                enrollment_id: None,
                device_name: None,
                model: None,
                model_identifier: None,
                product_name: None,
                os_version: None,
                build_version: None,
                serial_number: None,
                now: t,
            },
        )
        .await;
        apple_ids.push(apple.id);
    }

    assert_eq!(
        ok(depot.tenant_active_device_count(&tenant, start, end).await),
        2
    );
    assert_eq!(
        ok(depot
            .tenant_active_device_count(&tenant, start.add_seconds(-60), start)
            .await),
        1
    );
    assert_eq!(
        ok(depot
            .tenant_active_device_count(&tenant, end, end.add_days(1))
            .await),
        2
    );
    assert_eq!(
        ok(depot
            .tenant_active_device_count(&new_id::<TenantId>(), start, end)
            .await),
        0
    );
}

async fn test_apple_purge(depot: &dyn Depot) {
    let owner = email("apple-purge-owner");
    let tenant = new_id::<TenantId>();
    let now = test_now();
    ok(depot
        .tenant_create(
            NewTenant {
                id: tenant.clone(),
                name: "Apple Purge".to_owned(),
                created_at: now,
            },
            &owner,
        )
        .await);

    let token_sha256 = unique_bytes();
    let challenge = unique_bytes();
    let certificate = ok(depot
        .apple_certificate_create(NewAppleIssuedCertificate {
            id: "apple-purge-cert".to_owned(),
            tenant_id: tenant.clone(),
            device_id: None,
            serial: format!("apple-purge-serial-{}", new_id::<TenantId>()),
            issuer_id: "apple-purge-issuer".to_owned(),
            certificate_chain_pem: "chain".to_owned(),
            issued_at: now,
            expires_at: now.add_days(30),
            binding: apple_binding(),
        })
        .await);
    apple_authenticated(
        depot,
        AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: "apple-purge-device".to_owned(),
            udid: "apple-purge-udid".to_owned(),
            certificate_id: certificate.id.clone(),
            enrollment_link_id: APPLE_LINK.to_owned(),
            tenant_max_devices: None,
            enrollment_id: Some("apple-purge-enrollment".to_owned()),
            device_name: Some("Purge Device".to_owned()),
            model: None,
            model_identifier: None,
            product_name: None,
            os_version: None,
            build_version: None,
            serial_number: None,
            now,
        },
    )
    .await;
    ok(depot
        .apple_user_channel_upsert(NewAppleUserChannel {
            tenant_id: tenant.clone(),
            device_id: "apple-purge-device".to_owned(),
            user_id: "apple-purge-user".to_owned(),
            enrollment_id: Some("apple-purge-enrollment".to_owned()),
            user_short_name: Some("purge".to_owned()),
            user_long_name: None,
            topic: Some("topic".to_owned()),
            push_token: Some(vec![1]),
            push_magic: Some("magic".to_owned()),
            configured: true,
            now,
        })
        .await);
    ok(depot
        .apple_enrollment_create(NewAppleEnrollment {
            id: "apple-purge-enrollment".to_owned(),
            tenant_id: tenant.clone(),
            token_sha256,
            expires_at: now.add_days(7),
            max_devices: None,
            created_at: now,
        })
        .await);
    ok(depot
        .apple_scep_challenge_create(NewAppleScepChallenge {
            challenge_sha256: challenge,
            tenant_id: tenant.clone(),
            enrollment_id: "apple-purge-enrollment".to_owned(),
            udid: "UDID-SCEP".to_owned(),
            serial_number: "SER-SCEP".to_owned(),
            expires_at: now.add_minutes(10),
            created_at: now,
        })
        .await);
    ok(depot
        .apple_ca_add(NewAppleCa {
            tenant_id: tenant.clone(),
            issuer_id: "apple-purge-ca".to_owned(),
            generation: 1,
            cert_pem: "ca-pem".to_owned(),
            key_storage_key: "ca-key".to_owned(),
            created_at: now,
            not_after: now.add_days(365),
        })
        .await);
    ok(depot
        .apple_command_queue(NewAppleCommand {
            id: "apple-purge-command".to_owned(),
            tenant_id: tenant.clone(),
            device_id: "apple-purge-device".to_owned(),
            user_id: None,
            command_type: "DeviceInformation".to_owned(),
            payload: "{}".to_owned(),
            created_at: now,
        })
        .await);
    ok(depot
        .apple_apns_request_create(NewAppleApnsRequest {
            id: "apple-purge-apns".to_owned(),
            tenant_id: tenant.clone(),
            apple_id: "apple-id".to_owned(),
            encrypted_key: "encrypted".to_owned(),
            csr_der: None,
            created_by: account(&owner),
            created_at: now,
        })
        .await);

    assert!(matches!(
        ok(depot.tenant_delete(&tenant, &owner).await),
        TenantDelete::Deleted(_)
    ));
    let future = test_now().add_days(31);
    let claimed = ok(depot.tenant_claim_purge(future, 10_000).await);
    assert!(claimed.contains(&tenant));
    assert!(ok(depot.tenant_purge_finish(&tenant).await));

    assert_eq!(
        ok(depot.apple_device_get(&tenant, "apple-purge-device").await),
        None
    );
    assert_eq!(
        ok(depot
            .apple_device_get_by_udid(&tenant, "apple-purge-udid")
            .await),
        None
    );
    assert_eq!(
        ok(depot
            .apple_device_list(
                &tenant,
                AppleDeviceFilter {
                    state: None,
                    search: None,
                    limit: 10,
                    cursor: None,
                },
            )
            .await)
        .items
        .len(),
        0
    );
    assert_eq!(ok(depot.apple_device_count(&tenant).await), 0);
    assert!(
        ok(depot
            .apple_user_channel_list(&tenant, "apple-purge-device")
            .await)
        .is_empty()
    );
    assert_eq!(
        ok(depot.apple_enrollment_get_by_token(&token_sha256).await),
        None
    );
    assert_eq!(
        ok(depot.apple_scep_challenge_consume(&challenge, now).await),
        None
    );
    assert_eq!(ok(depot.apple_ca_current(&tenant).await), None);
    assert!(ok(depot.apple_ca_history(&tenant).await).is_empty());
    assert_eq!(
        ok(depot.apple_certificate_get(&tenant, &certificate.id).await),
        None
    );
    assert!(
        ok(depot
            .apple_command_list(&tenant, "apple-purge-device")
            .await)
        .is_empty()
    );
    assert!(ok(depot.apple_apns_request_list(&tenant).await).is_empty());
}
