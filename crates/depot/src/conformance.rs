//! Shared conformance suite for every `Depot` backend.
//!
//! SQLite runs this in memory and MySQL runs it when `MATTRAX_TEST_MYSQL_URL`
//! is configured. Each case creates fresh unique identifiers so the suite can
//! be run repeatedly against the same database.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use android_dm_declarations::{
    Declaration, DeclarationId, DeclarationRef, DeclarationState, DeclarationStatus, Manifest,
    PolicyId,
};
use android_dm_policy::{DeviceFacts, ManagementMode};
use android_dm_protocol::{
    CertificateId, Command, CommandAck, CommandOutcome, DeviceId, EnrollmentSessionId, WakeReason,
};
use mttx_domain::{
    Actor, Deployment, DeploymentStatus, DeploymentVersion, Email, Envelope, FileInfo, LoginId,
    SecretName, SessionId, Sha256, TenantId, Timestamp, TokenId, TokenInfo, TokenKind,
};

use crate::{
    Caller, CertificateActivate, CertificateKind, CertificateLookup, CertificatePending,
    DeploymentApprove, DeploymentCreate, DeploymentPromote, Depot, DeviceFilter, DeviceRecord,
    DeviceState, DeviceSyncUpdate, EnrollmentCompleteOutcome, EnrollmentCompletion,
    IssuedCertificateRecord, LoginVerify, NewDeployment, NewEnrollmentSession, NewEnrollmentToken,
    NewIssuedCertificate, NewLogin, NewPersonalToken, NewSession, NewTenant, NextSessionTokens,
    Page, RefreshProof, SecretPut, SessionRefresh, TenantCreate, TenantDelete, TenantRestore,
    UnenrollCancelOutcome, UnenrollQueueOutcome,
};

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
    let unique = TenantId::generate();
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
    test_tenant_email_limit_and_owner_token(depot).await;
    test_login(depot).await;
    test_sessions(depot).await;
    test_personal_tokens(depot).await;
    test_deployments(depot).await;
    test_android_policies_and_domains(depot).await;
    test_android_enrollment(depot).await;
    test_android_devices(depot).await;
    test_android_unenroll(depot).await;
    test_android_certificates(depot).await;
    test_android_pki_and_leases(depot).await;
    test_android_wake_rows(depot).await;
    test_android_cleanup(depot).await;
    test_android_deployment_wakes(depot).await;
}

async fn test_tenants(depot: &dyn Depot) {
    let owner = email("tenant-owner");
    let other = email("tenant-other");
    let id = TenantId::generate();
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
            None,
        )
        .await);
    let tenant = match created {
        TenantCreate::Created {
            tenant,
            owner_token,
        } => {
            assert!(owner_token.is_none());
            tenant
        }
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
    let id = TenantId::generate();
    ok(depot
        .tenant_create(
            NewTenant {
                id: id.clone(),
                name: "Active List".to_owned(),
                created_at: Timestamp::now(),
            },
            &owner,
            None,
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
    let id = TenantId::generate();
    let now = Timestamp::now();
    ok(depot
        .tenant_create(
            NewTenant {
                id: id.clone(),
                name: "Lifecycle".to_owned(),
                created_at: now,
            },
            &owner,
            None,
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

    // Purge: claim with a time past the 30-day window, verify restore is refused
    // while a purge is claimed, then finish and check idempotence.
    let purged = match ok(depot.tenant_delete(&id, &owner).await) {
        TenantDelete::Deleted(tenant) => tenant,
        TenantDelete::NotFound => panic!("tenant should have been deleted again"),
    };
    assert!(purged.deleted_at.is_some());
    let future = Timestamp::now().add_days(31);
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

async fn test_tenant_email_limit_and_owner_token(depot: &dyn Depot) {
    let owner = email("limit-owner");
    let now = Timestamp::now();
    let mut created_ids = Vec::new();
    for index in 0..5 {
        let id = TenantId::generate();
        let outcome = ok(depot
            .tenant_create(
                NewTenant {
                    id: id.clone(),
                    name: format!("Limit {index}"),
                    created_at: now,
                },
                &owner,
                None,
            )
            .await);
        assert!(matches!(outcome, TenantCreate::Created { .. }));
        created_ids.push(id);
    }
    let sixth = TenantId::generate();
    assert_eq!(
        ok(depot
            .tenant_create(
                NewTenant {
                    id: sixth,
                    name: "Limit 5".to_owned(),
                    created_at: now,
                },
                &owner,
                None,
            )
            .await),
        TenantCreate::EmailLimitReached { max: 5 }
    );

    // A deleted tenant does not count against the active tenant limit.
    assert!(matches!(
        ok(depot.tenant_delete(&created_ids[0], &owner).await),
        TenantDelete::Deleted(_)
    ));
    let seventh = TenantId::generate();
    assert!(matches!(
        ok(depot
            .tenant_create(
                NewTenant {
                    id: seventh.clone(),
                    name: "Limit 6".to_owned(),
                    created_at: now,
                },
                &owner,
                None,
            )
            .await),
        TenantCreate::Created { .. }
    ));
    assert_eq!(ok(depot.tenant_list_for(&owner, false).await).len(), 5);
    assert_eq!(ok(depot.tenant_list_for(&owner, true).await).len(), 6);

    // tenant_create creates a personal token in the same transaction.
    let token_owner = email("owner-token");
    let tenant_id = TenantId::generate();
    let token_id = TokenId::generate();
    let expires_at = now.add_days(1);
    let outcome = ok(depot
        .tenant_create(
            NewTenant {
                id: tenant_id.clone(),
                name: "With token".to_owned(),
                created_at: now,
            },
            &token_owner,
            Some(NewPersonalToken {
                id: token_id.clone(),
                email: token_owner.clone(),
                name: "setup".to_owned(),
                secret_sha256: [7; 32],
                created_at: now,
                expires_at,
            }),
        )
        .await);
    let token = match outcome {
        TenantCreate::Created {
            tenant,
            owner_token: Some(token),
        } => {
            assert_eq!(tenant.id, tenant_id);
            token
        }
        other => panic!("unexpected tenant_create outcome: {other:?}"),
    };
    assert_eq!(
        token,
        TokenInfo {
            id: token_id.clone(),
            kind: TokenKind::Personal,
            name: Some("setup".to_owned()),
            expires_at,
            last_used_at: None,
        }
    );
    assert_eq!(
        some(
            ok(depot.token_authenticate(&token_id, &[7; 32]).await),
            "owner token"
        ),
        Caller {
            email: token_owner.clone(),
            session: None,
        }
    );
}

async fn test_login(depot: &dyn Depot) {
    let now = Timestamp::now();
    let address = email("login");
    let id = LoginId::generate();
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

    // Five wrong codes consume the login.
    let attempts_id = LoginId::generate();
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

    // Expired and unknown logins are both Gone.
    let expired_id = LoginId::generate();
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
        ok(depot.login_verify(&LoginId::generate(), &[5; 32]).await),
        LoginVerify::Gone
    );
}

async fn test_sessions(depot: &dyn Depot) {
    let now = Timestamp::now();
    let address = email("session");
    let session_id = SessionId::generate();
    let refresh_id = TokenId::generate();
    let access_id = TokenId::generate();
    let refresh_secret = [10u8; 32];
    let access_secret = [11u8; 32];
    let session_expires = now.add_days(30);
    ok(depot
        .session_create(NewSession {
            email: address.clone(),
            session_id: session_id.clone(),
            refresh_id: refresh_id.clone(),
            refresh_secret_sha256: refresh_secret,
            access_id: access_id.clone(),
            access_secret_sha256: access_secret,
            created_at: now,
            session_expires_at: session_expires,
            access_expires_at: now.add_minutes(15),
        })
        .await);
    let access_info = some(ok(depot.token_get(&access_id).await), "access token info");
    assert_eq!(access_info.id, access_id);
    assert_eq!(access_info.kind, TokenKind::Access);
    assert_eq!(
        some(
            ok(depot.token_authenticate(&access_id, &access_secret).await),
            "access token"
        ),
        Caller {
            email: address.clone(),
            session: Some(session_id.clone()),
        }
    );
    assert_eq!(
        ok(depot.token_authenticate(&access_id, &[99; 32]).await),
        None
    );

    let refresh_time = now.add_seconds(1);
    let next_refresh_id = TokenId::generate();
    let next_refresh_secret = [12u8; 32];
    let next_access_id = TokenId::generate();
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
            session: Some(session_id.clone()),
        }
    );

    // Reusing the old refresh token revokes the whole session.
    let reuse_proof = RefreshProof {
        refresh_id: refresh_id.clone(),
        secret_sha256: refresh_secret,
        now: refresh_time,
    };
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

    // Revocation matches only the correct secret and is idempotent.
    let revoke_session = SessionId::generate();
    let revoke_refresh = TokenId::generate();
    let revoke_access = TokenId::generate();
    ok(depot
        .session_create(NewSession {
            email: address.clone(),
            session_id: revoke_session.clone(),
            refresh_id: revoke_refresh.clone(),
            refresh_secret_sha256: [20; 32],
            access_id: revoke_access.clone(),
            access_secret_sha256: [21; 32],
            created_at: now,
            session_expires_at: session_expires,
            access_expires_at: now.add_minutes(15),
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

    // Bad secret and expired refresh tokens are Invalid.
    let bad_secret_id = TokenId::generate();
    let bad_secret_session = SessionId::generate();
    ok(depot
        .session_create(NewSession {
            email: address.clone(),
            session_id: bad_secret_session,
            refresh_id: bad_secret_id.clone(),
            refresh_secret_sha256: [30; 32],
            access_id: TokenId::generate(),
            access_secret_sha256: [31; 32],
            created_at: now,
            session_expires_at: session_expires,
            access_expires_at: now.add_minutes(15),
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
    let expired_id = TokenId::generate();
    ok(depot
        .session_create(NewSession {
            email: address.clone(),
            session_id: SessionId::generate(),
            refresh_id: expired_id.clone(),
            refresh_secret_sha256: [33; 32],
            access_id: TokenId::generate(),
            access_secret_sha256: [34; 32],
            created_at: now.add_days(-31),
            session_expires_at: now.add_days(-1),
            access_expires_at: now.add_days(-31),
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

async fn test_personal_tokens(depot: &dyn Depot) {
    let now = Timestamp::now();
    let address = email("personal-token");
    let other = email("personal-token-other");
    let token1 = TokenId::generate();
    let token2 = TokenId::generate();
    let expires1 = now.add_days(30);
    let expires2 = now.add_days(60);
    let info = ok(depot
        .personal_token_create(NewPersonalToken {
            id: token1.clone(),
            email: address.clone(),
            name: "ci".to_owned(),
            secret_sha256: [40; 32],
            created_at: now,
            expires_at: expires1,
        })
        .await);
    assert_eq!(
        info,
        TokenInfo {
            id: token1.clone(),
            kind: TokenKind::Personal,
            name: Some("ci".to_owned()),
            expires_at: expires1,
            last_used_at: None,
        }
    );
    assert_eq!(ok(depot.token_get(&token1).await), Some(info));
    assert_eq!(ok(depot.token_get(&TokenId::generate()).await), None);
    ok(depot
        .personal_token_create(NewPersonalToken {
            id: token2.clone(),
            email: address.clone(),
            name: "laptop".to_owned(),
            secret_sha256: [41; 32],
            created_at: now.add_seconds(1),
            expires_at: expires2,
        })
        .await);

    assert_eq!(
        some(
            ok(depot.token_authenticate(&token1, &[40; 32]).await),
            "personal token"
        ),
        Caller {
            email: address.clone(),
            session: None,
        }
    );
    assert_eq!(ok(depot.token_authenticate(&token1, &[42; 32]).await), None);

    let listed = ok(depot.personal_token_list(&address).await);
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().any(|token| token.id == token1));
    assert!(listed.iter().any(|token| token.id == token2));
    assert!(ok(depot.personal_token_list(&other).await).is_empty());

    assert!(!ok(depot.personal_token_delete(&other, &token1).await));
    assert!(ok(depot.personal_token_delete(&address, &token1).await));
    assert!(!ok(depot.personal_token_delete(&address, &token1).await));
    assert_eq!(ok(depot.token_authenticate(&token1, &[40; 32]).await), None);
    assert_eq!(ok(depot.personal_token_list(&address).await).len(), 1);

    // Expired personal tokens do not authenticate.
    let expired = TokenId::generate();
    ok(depot
        .personal_token_create(NewPersonalToken {
            id: expired.clone(),
            email: address.clone(),
            name: "expired".to_owned(),
            secret_sha256: [43; 32],
            created_at: now.add_days(-2),
            expires_at: now.add_days(-1),
        })
        .await);
    assert_eq!(
        ok(depot.token_authenticate(&expired, &[43; 32]).await),
        None
    );
}

async fn test_deployments(depot: &dyn Depot) {
    let owner = email("deploy-owner");
    let other = email("deploy-other");
    let tenant_id = TenantId::generate();
    let now = Timestamp::now();
    ok(depot
        .tenant_create(
            NewTenant {
                id: tenant_id.clone(),
                name: "Deployments".to_owned(),
                created_at: now,
            },
            &owner,
            None,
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
    match ok(depot.secret_put(&tenant_id, &secret1, &envelope1).await) {
        SecretPut::Created(info) => {
            assert_eq!(info.name, secret1);
            assert_eq!(info.created_at, info.updated_at);
        }
        SecretPut::Replaced(_) => panic!("first secret put should be Created"),
    }
    match ok(depot.secret_put(&tenant_id, &secret2, &envelope2).await) {
        SecretPut::Created(info) => assert_eq!(info.name, secret2),
        SecretPut::Replaced(_) => panic!("secret put should be Created"),
    }
    assert_eq!(ok(depot.secret_list(&tenant_id).await).len(), 2);

    let actor_owner = account(&owner);
    let actor_other = account(&other);

    // Missing secrets roll back without allocating a version.
    let missing_secret = secret("missing-secret");
    assert_eq!(
        ok(depot
            .deployment_create(
                &tenant_id,
                NewDeployment {
                    config: sha("config-bad-secret"),
                    message: Some("bad".to_owned()),
                    secrets: vec![secret1.clone(), missing_secret.clone()],
                    files: vec![file1.clone()],
                    accounts: vec![owner.clone()],
                },
                &actor_owner,
            )
            .await),
        DeploymentCreate::MissingSecrets(vec![missing_secret])
    );

    // Missing files roll back and are returned sorted.
    let missing_a = sha("missing-a");
    let missing_b = sha("missing-b");
    assert_eq!(
        ok(depot
            .deployment_create(
                &tenant_id,
                NewDeployment {
                    config: sha("config-bad-file"),
                    message: None,
                    secrets: vec![secret1.clone()],
                    files: vec![missing_b.clone(), file1.clone(), missing_a.clone()],
                    accounts: vec![owner.clone()],
                },
                &actor_owner,
            )
            .await),
        DeploymentCreate::MissingFiles(vec![missing_a, missing_b])
    );

    // First valid deployment is version 1: no gaps from the failed creates.
    let dep1 = match ok(depot
        .deployment_create(
            &tenant_id,
            NewDeployment {
                config: sha("config-1"),
                message: Some("one".to_owned()),
                secrets: vec![secret1.clone()],
                files: vec![file1.clone()],
                accounts: vec![owner.clone(), other.clone()],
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
        }
    );

    let detail = some(
        ok(depot.deployment_get(&tenant_id, version(1)).await),
        "deployment 1",
    );
    assert_eq!(detail.deployment, dep1);
    assert_eq!(detail.secrets, vec![secret1.clone()]);
    assert_eq!(
        detail.files,
        vec![FileInfo {
            sha256: file1.clone(),
            size: 10,
        }]
    );
    assert_eq!(
        ok(depot.deployment_secrets(&tenant_id, version(1)).await),
        vec![(secret1.clone(), envelope1.clone())]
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

    // Updating the live secret does not change the deployment snapshot.
    match ok(depot.secret_put(&tenant_id, &secret1, &envelope3).await) {
        SecretPut::Replaced(info) => assert_eq!(info.name, secret1),
        SecretPut::Created(_) => panic!("second secret put should be Replaced"),
    }
    assert_eq!(
        ok(depot.deployment_secrets(&tenant_id, version(1)).await),
        vec![(secret1.clone(), envelope1.clone())]
    );

    match ok(depot
        .deployment_create(
            &tenant_id,
            NewDeployment {
                config: sha("config-2"),
                message: Some("two".to_owned()),
                secrets: vec![secret1.clone(), secret2.clone()],
                files: vec![file1.clone(), file2.clone()],
                accounts: vec![owner.clone()],
            },
            &actor_owner,
        )
        .await)
    {
        DeploymentCreate::Created(deployment) => assert_eq!(deployment.version, version(2)),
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
            },
            &actor_owner,
        )
        .await)
    {
        DeploymentCreate::Created(deployment) => assert_eq!(deployment.version, version(3)),
        other => panic!("unexpected create outcome: {other:?}"),
    }

    // Listing is newest first and cursor pagination works.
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

    // Approving version 1 makes it active and switches accounts.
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

    // Version 2 was based on active=None, so approving without force is stale
    // and must roll back its status change.
    assert_eq!(
        ok(depot
            .deployment_approve(&tenant_id, version(2), false, &actor_owner)
            .await),
        DeploymentApprove::StaleBase {
            base: None,
            active: Some(version(1)),
        }
    );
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

    // Force approves despite the stale base, switching accounts to owner only.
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

    // Promoting a pending deployment is refused; promoting an approved one
    // rolls back active_version and tenant_accounts.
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

    // Deleting a secret removes it from the live table, so new deployments
    // requesting it are rejected.
    assert!(ok(depot.secret_delete(&tenant_id, &secret2).await));
    assert!(!ok(depot.secret_delete(&tenant_id, &secret2).await));
    assert_eq!(
        ok(depot
            .deployment_create(
                &tenant_id,
                NewDeployment {
                    config: sha("config-4"),
                    message: None,
                    secrets: vec![secret2.clone()],
                    files: Vec::new(),
                    accounts: vec![owner.clone()],
                },
                &actor_owner,
            )
            .await),
        DeploymentCreate::MissingSecrets(vec![secret2])
    );

    // A missing tenant returns TenantNotFound.
    assert_eq!(
        ok(depot
            .deployment_create(
                &TenantId::generate(),
                NewDeployment {
                    config: sha("config-missing-tenant"),
                    message: None,
                    secrets: Vec::new(),
                    files: Vec::new(),
                    accounts: vec![owner.clone()],
                },
                &actor_other,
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

async fn create_test_tenant(depot: &dyn Depot, name: &str) -> TenantId {
    let owner = email("android-owner");
    let id = TenantId::generate();
    ok(depot
        .tenant_create(
            NewTenant {
                id: id.clone(),
                name: name.to_owned(),
                created_at: Timestamp::now(),
            },
            &owner,
            None,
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
        id: CertificateId::generate(),
        tenant_id: tenant.clone(),
        device_id: Some(device.clone()),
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
    depot: &dyn Depot,
    tenant: &TenantId,
    mode: ManagementMode,
    token_sha256: Option<[u8; 32]>,
) -> (DeviceRecord, IssuedCertificateRecord) {
    let now = Timestamp::now();
    let session_id = EnrollmentSessionId::generate();
    let csr = format!("csr-{}", EnrollmentSessionId::generate());
    ok(depot
        .enrollment_session_create(NewEnrollmentSession {
            id: session_id.clone(),
            tenant_id: tenant.clone(),
            mode,
            csr_public_key_sha256: csr.clone(),
            pkce_challenge: "challenge".to_owned(),
            state: "state".to_owned(),
            token_sha256,
            email: None,
            expires_at: now.add_minutes(10),
            created_at: now,
        })
        .await);
    let device_id = DeviceId::generate();
    let certificate = new_device_certificate(tenant, &device_id, &csr, now);
    let completion = EnrollmentCompletion {
        session_id,
        device_id,
        mode,
        csr_public_key_sha256: csr,
        certificate,
        approved_by: None,
        token_sha256,
        now,
    };
    match ok(depot.enrollment_complete(completion).await) {
        EnrollmentCompleteOutcome::Enrolled {
            device,
            certificate,
        } => (device, certificate),
        other => panic!("unexpected enrollment outcome: {other:?}"),
    }
}

async fn create_enrolled_device(
    depot: &dyn Depot,
    tenant: &TenantId,
    mode: ManagementMode,
) -> (DeviceRecord, IssuedCertificateRecord) {
    create_enrolled_device_with_token(depot, tenant, mode, None).await
}

async fn test_android_policies_and_domains(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Android Policies").await;
    let source_key = format!("mdm/policies/{}.yaml", TenantId::generate());
    assert_eq!(
        ok(depot.policy_mapping_get(&tenant, &source_key).await),
        None
    );

    let policy_id = PolicyId::generate();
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
        TenantId::generate().as_str().to_lowercase()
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
        TenantId::generate().as_str().to_lowercase()
    );
    ok(depot.tenant_domain_set(&tenant, Some(&domain2)).await);
    assert_eq!(ok(depot.tenant_find_by_domain(&domain).await), None);
    assert!(ok(depot.tenant_find_by_domain(&domain2).await).is_some());
    ok(depot.tenant_domain_set(&tenant, None).await);
    assert_eq!(ok(depot.tenant_find_by_domain(&domain2).await), None);
}

async fn test_android_enrollment(depot: &dyn Depot) {
    use crate::android::EnrollmentTokenRecord;

    let tenant = create_test_tenant(depot, "Android Enrollment").await;
    let now = Timestamp::now();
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

    let session_id = EnrollmentSessionId::generate();
    let csr = format!("csr-{}", EnrollmentSessionId::generate());
    let expires_at = now.add_minutes(10);
    ok(depot
        .enrollment_session_create(NewEnrollmentSession {
            id: session_id.clone(),
            tenant_id: tenant.clone(),
            mode: ManagementMode::DeviceOwner,
            csr_public_key_sha256: csr.clone(),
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
    assert_eq!(session.csr_public_key_sha256, csr);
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
                .enrollment_session_find_by_token_key(&token_bytes, &csr)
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

    let device_id = DeviceId::generate();
    let certificate = new_device_certificate(&tenant, &device_id, &csr, now);
    let completion = EnrollmentCompletion {
        session_id: session_id.clone(),
        device_id: device_id.clone(),
        mode: ManagementMode::DeviceOwner,
        csr_public_key_sha256: csr.clone(),
        certificate: certificate.clone(),
        approved_by: Some(approver.clone()),
        token_sha256: Some(token_bytes),
        now,
    };
    let (device, issued) = match ok(depot.enrollment_complete(completion.clone()).await) {
        EnrollmentCompleteOutcome::Enrolled {
            device,
            certificate,
        } => (device, certificate),
        other => panic!("unexpected completion outcome: {other:?}"),
    };
    assert_eq!(device.id, device_id);
    assert_eq!(device.tenant_id, tenant);
    assert_eq!(device.mode, ManagementMode::DeviceOwner);
    assert_eq!(device.state, DeviceState::Enrolled);
    assert!(device.user_unenroll_allowed);
    assert_eq!(device.facts, DeviceFacts::default());
    assert_eq!(device.manifest_token, None);
    assert_eq!(device.last_status_token, None);
    assert!(device.statuses.is_empty());
    assert_eq!(device.last_error, None);
    assert_eq!(device.current_certificate_id, Some(certificate.id.clone()));
    assert_eq!(device.pending_certificate_id, None);
    assert_eq!(device.csr_public_key_sha256, Some(csr.clone()));
    assert_eq!(device.approved_by, Some(approver.clone()));
    assert_eq!(device.enrolled_at, now);
    assert_eq!(device.last_check_in_at, None);
    assert_eq!(device.unenroll_command_id, None);
    assert!(!device.unenroll_factory_reset);
    assert_eq!(device.created_at, now);
    assert_eq!(issued.id, certificate.id);
    assert_eq!(issued.tenant_id, tenant);
    assert_eq!(issued.device_id, Some(device_id.clone()));
    assert_eq!(issued.serial, certificate.serial);
    assert_eq!(issued.issuer_id, certificate.issuer_id);
    assert_eq!(issued.kind, CertificateKind::Device);
    assert_eq!(
        issued.certificate_chain_pem,
        certificate.certificate_chain_pem
    );
    assert_eq!(issued.csr_public_key_sha256, Some(csr.clone()));
    assert_eq!(issued.issued_at, now);
    assert_eq!(issued.expires_at, certificate.expires_at);
    assert_eq!(issued.activated_at, Some(now));
    assert_eq!(issued.retired_at, None);
    assert_eq!(issued.revoked_at, None);
    assert_eq!(
        ok(depot.certificate_get(&tenant, &issued.id).await),
        Some(issued.clone())
    );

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
    assert_eq!(
        consumed_session.certificate_id,
        Some(certificate.id.clone())
    );

    match ok(depot.enrollment_complete(completion.clone()).await) {
        EnrollmentCompleteOutcome::AlreadyEnrolled {
            device: repeated_device,
            certificate: repeated_certificate,
        } => {
            assert_eq!(repeated_device, device);
            assert_eq!(repeated_certificate, issued);
        }
        other => panic!("expected idempotent completion, got {other:?}"),
    }
    let mut different_device = completion.clone();
    different_device.device_id = DeviceId::generate();
    assert_eq!(
        ok(depot.enrollment_complete(different_device).await),
        EnrollmentCompleteOutcome::SessionConsumed
    );

    let expired_id = EnrollmentSessionId::generate();
    let expired_csr = format!("csr-{}", EnrollmentSessionId::generate());
    ok(depot
        .enrollment_session_create(NewEnrollmentSession {
            id: expired_id.clone(),
            tenant_id: tenant.clone(),
            mode: ManagementMode::WorkProfile,
            csr_public_key_sha256: expired_csr.clone(),
            pkce_challenge: "challenge".to_owned(),
            state: "state".to_owned(),
            token_sha256: None,
            email: None,
            expires_at: now.add_seconds(-1),
            created_at: now.add_minutes(-10),
        })
        .await);
    let expired_device = DeviceId::generate();
    let expired_certificate = new_device_certificate(&tenant, &expired_device, &expired_csr, now);
    let expired_completion = EnrollmentCompletion {
        session_id: expired_id,
        device_id: expired_device,
        mode: ManagementMode::WorkProfile,
        csr_public_key_sha256: expired_csr,
        certificate: expired_certificate,
        approved_by: None,
        token_sha256: None,
        now,
    };
    assert_eq!(
        ok(depot.enrollment_complete(expired_completion).await),
        EnrollmentCompleteOutcome::SessionExpired
    );

    let mismatch_id = EnrollmentSessionId::generate();
    let mismatch_csr = format!("csr-{}", EnrollmentSessionId::generate());
    ok(depot
        .enrollment_session_create(NewEnrollmentSession {
            id: mismatch_id.clone(),
            tenant_id: tenant.clone(),
            mode: ManagementMode::DeviceOwner,
            csr_public_key_sha256: mismatch_csr.clone(),
            pkce_challenge: "challenge".to_owned(),
            state: "state".to_owned(),
            token_sha256: None,
            email: None,
            expires_at: now.add_minutes(10),
            created_at: now,
        })
        .await);
    let mismatch_device = DeviceId::generate();
    let mismatch_completion = EnrollmentCompletion {
        session_id: mismatch_id.clone(),
        device_id: mismatch_device.clone(),
        mode: ManagementMode::DeviceOwner,
        csr_public_key_sha256: mismatch_csr.clone(),
        certificate: new_device_certificate(&tenant, &mismatch_device, &mismatch_csr, now),
        approved_by: None,
        token_sha256: None,
        now,
    };
    let mut wrong_csr = mismatch_completion.clone();
    wrong_csr.csr_public_key_sha256 = "wrong-csr".to_owned();
    assert_eq!(
        ok(depot.enrollment_complete(wrong_csr).await),
        EnrollmentCompleteOutcome::CsrMismatch
    );
    let mut wrong_mode = mismatch_completion.clone();
    wrong_mode.mode = ManagementMode::WorkProfile;
    assert_eq!(
        ok(depot.enrollment_complete(wrong_mode).await),
        EnrollmentCompleteOutcome::ModeMismatch
    );
    let mut unknown_session = mismatch_completion;
    unknown_session.session_id = EnrollmentSessionId::generate();
    assert_eq!(
        ok(depot.enrollment_complete(unknown_session).await),
        EnrollmentCompleteOutcome::SessionNotFound
    );
}

async fn test_android_devices(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Android Devices").await;
    let (device, _) = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let (device2, _) = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let (device3, _) = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;

    assert_eq!(
        ok(depot.device_get(&tenant, &device.id).await),
        Some(device.clone())
    );
    assert_eq!(
        ok(depot.device_get(&TenantId::generate(), &device.id).await),
        None
    );

    let mut expected_ids = vec![device.id.clone(), device2.id.clone(), device3.id.clone()];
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
    let now = Timestamp::now();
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
                device_id: DeviceId::generate(),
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

    let before_wake = ok(depot.wake_latest_id().await);
    let change_now = now2.add_seconds(1);
    let changed = some(
        ok(depot
            .device_set_user_unenroll(&tenant, &device.id, false, change_now)
            .await),
        "set user unenroll",
    );
    assert!(!changed.user_unenroll_allowed);
    let reloaded = some(
        ok(depot.device_get(&tenant, &device.id).await),
        "reloaded device",
    );
    assert!(!reloaded.user_unenroll_allowed);
    let wakes = ok(depot.wake_list_after(&device.id, before_wake, 10).await);
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].tenant_id, tenant);
    assert_eq!(wakes[0].device_id, device.id);
    assert_eq!(wakes[0].reason, WakeReason::UserUnenrollChanged);
    assert_eq!(wakes[0].created_at, change_now);
    assert!(wakes[0].id > before_wake);
    assert_eq!(
        ok(depot
            .device_set_user_unenroll(&tenant, &DeviceId::generate(), true, change_now)
            .await),
        None
    );
}
async fn test_android_unenroll(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Android Unenroll").await;
    let (device, _) = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let now = Timestamp::now();

    assert_eq!(
        ok(depot
            .device_queue_unenroll(&tenant, &DeviceId::generate(), false, now)
            .await),
        UnenrollQueueOutcome::NotFound
    );
    let before_wake = ok(depot.wake_latest_id().await);
    let queued = match ok(depot
        .device_queue_unenroll(&tenant, &device.id, true, now)
        .await)
    {
        UnenrollQueueOutcome::Queued(device) => device,
        other => panic!("unexpected queue outcome: {other:?}"),
    };
    let first_command = some(
        queued.unenroll_command_id.clone(),
        "queued unenroll command",
    );
    assert_eq!(queued.state, DeviceState::Enrolled);
    assert!(queued.unenroll_factory_reset);
    assert_eq!(queued.unenroll_requested_at, Some(now));
    assert_eq!(queued.unenroll_delivered_at, None);
    assert_eq!(queued.unenroll_acknowledged_at, None);
    assert_eq!(queued.unenroll_completed_at, None);
    assert_eq!(queued.unenroll_cancelled_at, None);
    let wakes = ok(depot.wake_list_after(&device.id, before_wake, 10).await);
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].reason, WakeReason::CommandQueued);
    match ok(depot
        .device_queue_unenroll(&tenant, &device.id, false, now.add_seconds(1))
        .await)
    {
        UnenrollQueueOutcome::AlreadyQueued(device) => {
            assert_eq!(device.unenroll_command_id, Some(first_command.clone()));
        }
        other => panic!("expected AlreadyQueued, got {other:?}"),
    }

    let cancel_now = now.add_seconds(2);
    let cancelled = match ok(depot
        .device_cancel_unenroll(&tenant, &device.id, cancel_now)
        .await)
    {
        UnenrollCancelOutcome::Cancelled(device) => device,
        other => panic!("unexpected cancel outcome: {other:?}"),
    };
    assert_eq!(cancelled.unenroll_cancelled_at, Some(cancel_now));
    assert_eq!(cancelled.unenroll_command_id, None);
    assert_eq!(cancelled.unenroll_requested_at, None);
    assert!(!cancelled.unenroll_factory_reset);
    assert_eq!(cancelled.state, DeviceState::Enrolled);
    assert_eq!(
        ok(depot
            .device_cancel_unenroll(&tenant, &DeviceId::generate(), cancel_now)
            .await),
        UnenrollCancelOutcome::NotFound
    );

    let requeue_now = now.add_seconds(3);
    let requeued = match ok(depot
        .device_queue_unenroll(&tenant, &device.id, false, requeue_now)
        .await)
    {
        UnenrollQueueOutcome::Queued(device) => device,
        other => panic!("unexpected requeue outcome: {other:?}"),
    };
    let second_command = some(
        requeued.unenroll_command_id.clone(),
        "second unenroll command",
    );
    assert_ne!(second_command, first_command);
    assert!(!requeued.unenroll_factory_reset);

    let deliver_now = requeue_now.add_seconds(1);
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
        "deliver unenroll",
    );
    assert_eq!(
        delivered.commands,
        vec![Command::Unenroll {
            id: second_command.clone(),
            factory_reset: false,
        }]
    );
    assert_eq!(delivered.device.unenroll_delivered_at, Some(deliver_now));
    assert_eq!(delivered.device.state, DeviceState::Enrolled);
    match ok(depot
        .device_cancel_unenroll(&tenant, &device.id, deliver_now.add_seconds(1))
        .await)
    {
        UnenrollCancelOutcome::InvalidState(_) => {}
        other => panic!("expected InvalidState after delivery, got {other:?}"),
    }

    let ack_now = deliver_now.add_seconds(1);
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
                    id: second_command.clone(),
                    outcome: CommandOutcome::Received,
                    detail: Some("received".to_owned()),
                }],
                last_error: None,
                now: ack_now,
            })
            .await),
        "acknowledge unenroll",
    );
    assert!(acknowledged.commands.is_empty());
    assert_eq!(acknowledged.device.state, DeviceState::Unenrolling);
    assert_eq!(acknowledged.device.unenroll_acknowledged_at, Some(ack_now));
    match ok(depot
        .device_cancel_unenroll(&tenant, &device.id, ack_now.add_seconds(1))
        .await)
    {
        UnenrollCancelOutcome::InvalidState(_) => {}
        other => panic!("expected InvalidState after acknowledgement, got {other:?}"),
    }

    let complete_now = ack_now.add_seconds(1);
    let completed = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: device.id.clone(),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: vec![CommandAck {
                    id: second_command.clone(),
                    outcome: CommandOutcome::Completed,
                    detail: Some("done".to_owned()),
                }],
                last_error: None,
                now: complete_now,
            })
            .await),
        "complete unenroll",
    );
    assert!(completed.commands.is_empty());
    assert_eq!(completed.device.state, DeviceState::Unenrolled);
    assert_eq!(completed.device.unenroll_completed_at, Some(complete_now));
    match ok(depot
        .device_queue_unenroll(&tenant, &device.id, false, complete_now)
        .await)
    {
        UnenrollQueueOutcome::InvalidState(device) => {
            assert_eq!(device.state, DeviceState::Unenrolled);
        }
        other => panic!("expected InvalidState when queueing unenrolled device, got {other:?}"),
    }

    let (failed_device, _) =
        create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let failed_queue_now = Timestamp::now();
    let failed_queued = match ok(depot
        .device_queue_unenroll(&tenant, &failed_device.id, false, failed_queue_now)
        .await)
    {
        UnenrollQueueOutcome::Queued(device) => device,
        other => panic!("unexpected queue outcome: {other:?}"),
    };
    let failed_command = some(
        failed_queued.unenroll_command_id.clone(),
        "failed command id",
    );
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
            now: failed_queue_now.add_seconds(1),
        })
        .await);
    let failed_outcome = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: failed_device.id.clone(),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: vec![CommandAck {
                    id: failed_command.clone(),
                    outcome: CommandOutcome::Failed,
                    detail: Some("boom".to_owned()),
                }],
                last_error: None,
                now: failed_queue_now.add_seconds(2),
            })
            .await),
        "failed unenroll",
    );
    assert!(failed_outcome.commands.is_empty());
    let retried = match ok(depot
        .device_queue_unenroll(
            &tenant,
            &failed_device.id,
            false,
            failed_queue_now.add_seconds(3),
        )
        .await)
    {
        UnenrollQueueOutcome::Queued(device) => device,
        other => panic!("expected retry queue after failure, got {other:?}"),
    };
    assert_ne!(retried.unenroll_command_id, Some(failed_command));

    let (user_device, _) =
        create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let user_now = Timestamp::now();
    let user_updated = some(
        ok(depot
            .device_user_unenroll(&tenant, &user_device.id, Some("user-requested"), user_now)
            .await),
        "user unenroll",
    );
    assert_eq!(user_updated.state, DeviceState::Unenrolled);
    assert_eq!(user_updated.unenroll_completed_at, Some(user_now));
    assert_eq!(
        ok(depot
            .device_user_unenroll(&tenant, &DeviceId::generate(), None, user_now)
            .await),
        None
    );

    let (report_device, _) =
        create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let report_now = Timestamp::now();
    let report_updated = some(
        ok(depot
            .device_report_unenrolled(&tenant, &report_device.id, Some("profile-gone"), report_now)
            .await),
        "report unenrolled",
    );
    assert_eq!(report_updated.state, DeviceState::Unenrolled);
    assert_eq!(report_updated.unenroll_completed_at, Some(report_now));
    assert_eq!(
        ok(depot
            .device_report_unenrolled(&tenant, &DeviceId::generate(), None, report_now)
            .await),
        None
    );

    let (unconfirmed_device, _) =
        create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let base = Timestamp::now();
    let _ = match ok(depot
        .device_queue_unenroll(&tenant, &unconfirmed_device.id, false, base)
        .await)
    {
        UnenrollQueueOutcome::Queued(device) => device,
        other => panic!("unexpected queue outcome: {other:?}"),
    };
    let delivered = some(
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
            .await),
        "deliver unconfirmed",
    );
    let command_id = some(
        delivered.device.unenroll_command_id.clone(),
        "unconfirmed command id",
    );
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: unconfirmed_device.id.clone(),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: DeviceFacts::default(),
            command_acks: vec![CommandAck {
                id: command_id,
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
}

async fn test_android_certificates(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Android Certificates").await;
    let (device, current) =
        create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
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
            .certificate_get(&tenant, &CertificateId::generate())
            .await),
        None
    );

    let now = Timestamp::now();
    let pending2_input = new_device_certificate(&tenant, &device.id, "csr-2", now);
    let pending2 = match ok(depot
        .certificate_set_pending(&tenant, &device.id, pending2_input, now)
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
                &CertificateId::generate(),
                now.add_seconds(4)
            )
            .await),
        CertificateActivate::NotFound
    );

    assert_eq!(
        ok(depot
            .certificate_set_pending(
                &tenant,
                &DeviceId::generate(),
                new_device_certificate(&tenant, &DeviceId::generate(), "csr-missing", now),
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
    let key = format!("pki-{}", TenantId::generate());
    let now = Timestamp::now();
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

    let name = format!("lease-{}", TenantId::generate());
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
    let (device, _) = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let before = ok(depot.wake_latest_id().await);
    let now = Timestamp::now();
    for (offset, allowed) in [(0, false), (1, true), (2, false)] {
        ok(depot
            .device_set_user_unenroll(&tenant, &device.id, allowed, now.add_seconds(offset))
            .await);
    }
    let rows = ok(depot.wake_list_after(&device.id, before, 10).await);
    assert_eq!(rows.len(), 3);
    for row in &rows {
        assert_eq!(row.device_id, device.id);
        assert_eq!(row.tenant_id, tenant);
        assert_eq!(row.reason, WakeReason::UserUnenrollChanged);
    }
    assert!(rows[0].id < rows[1].id);
    assert!(rows[1].id < rows[2].id);
    assert_eq!(rows[0].created_at, now);
    assert_eq!(rows[1].created_at, now.add_seconds(1));
    assert_eq!(rows[2].created_at, now.add_seconds(2));
    assert!(ok(depot.wake_latest_id().await) >= rows[2].id);

    let limited = ok(depot.wake_list_after(&device.id, before, 0).await);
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
    let now = Timestamp::now();
    let (device, _) = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;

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
        ok(depot
            .enrollment_session_create(NewEnrollmentSession {
                id,
                tenant_id: tenant.clone(),
                mode: ManagementMode::WorkProfile,
                csr_public_key_sha256: format!("csr-{}", EnrollmentSessionId::generate()),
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
    let sync_now = Timestamp::now();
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
    let (device_a, _) = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let (device_b, _) = create_enrolled_device(depot, &tenant, ManagementMode::DeviceOwner).await;
    let owner = email("android-deployment-wakes");
    let actor = account(&owner);
    let make_deployment = |config: Sha256| NewDeployment {
        config,
        message: None,
        secrets: Vec::new(),
        files: Vec::new(),
        accounts: vec![owner.clone()],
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

    // Promoting the already-active deployment does not wake again.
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
