//! Shared conformance suite for every `Depot` backend.
//!
//! SQLite runs this in memory and MySQL runs it when `MATTRAX_TEST_MYSQL_URL`
//! is configured. Each case creates fresh unique identifiers so the suite can
//! be run repeatedly against the same database.

use std::fmt;

use mttx_domain::{
    Actor, Deployment, DeploymentStatus, DeploymentVersion, Email, Envelope, FileInfo, LoginId,
    SecretName, SessionId, Sha256, TenantId, Timestamp, TokenId, TokenInfo, TokenKind,
};

use crate::{
    Caller, Depot, DeploymentApprove, DeploymentCreate, DeploymentPromote, LoginVerify, NewDeployment,
    NewLogin, NewPersonalToken, NewSession, NewTenant, NextSessionTokens, Page, RefreshProof,
    SecretPut, SessionRefresh, TenantCreate, TenantDelete, TenantRestore,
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
    test_tenant_lifecycle(depot).await;
    test_tenant_email_limit_and_owner_token(depot).await;
    test_login(depot).await;
    test_sessions(depot).await;
    test_personal_tokens(depot).await;
    test_deployments(depot).await;
}

async fn test_tenants(depot: &dyn Depot) {
    let owner = email("tenant-owner");
    let other = email("tenant-other");
    let id = TenantId::generate();
    let created_at = match Timestamp::parse("2026-01-02T03:04:05Z") {
        Ok(timestamp) => timestamp,
        Err(error) => panic!("invalid test timestamp: {error}"),
    };

    let created = ok(
        depot
            .tenant_create(
                NewTenant {
                    id: id.clone(),
                    name: "Acme".to_owned(),
                    created_at,
                },
                &owner,
                None,
            )
            .await,
    );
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

async fn test_tenant_lifecycle(depot: &dyn Depot) {
    let owner = email("lifecycle-owner");
    let other = email("lifecycle-other");
    let id = TenantId::generate();
    let now = Timestamp::now();
    ok(
        depot
            .tenant_create(
                NewTenant {
                    id: id.clone(),
                    name: "Lifecycle".to_owned(),
                    created_at: now,
                },
                &owner,
                None,
            )
            .await,
    );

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
    assert_eq!(
        with_deleted[0].restore_by,
        Some(deleted_at.add_days(30))
    );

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
    assert_eq!(
        ok(depot.tenant_get_for(&owner, &id).await),
        Some(restored)
    );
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
        let outcome = ok(
            depot
                .tenant_create(
                    NewTenant {
                        id: id.clone(),
                        name: format!("Limit {index}"),
                        created_at: now,
                    },
                    &owner,
                    None,
                )
                .await,
        );
        assert!(matches!(outcome, TenantCreate::Created { .. }));
        created_ids.push(id);
    }
    let sixth = TenantId::generate();
    assert_eq!(
        ok(
            depot
                .tenant_create(
                    NewTenant {
                        id: sixth,
                        name: "Limit 5".to_owned(),
                        created_at: now,
                    },
                    &owner,
                    None,
                )
                .await
        ),
        TenantCreate::EmailLimitReached { max: 5 }
    );

    // A deleted tenant does not count against the active tenant limit.
    assert!(matches!(
        ok(depot.tenant_delete(&created_ids[0], &owner).await),
        TenantDelete::Deleted(_)
    ));
    let seventh = TenantId::generate();
    assert!(matches!(
        ok(
            depot
                .tenant_create(
                    NewTenant {
                        id: seventh.clone(),
                        name: "Limit 6".to_owned(),
                        created_at: now,
                    },
                    &owner,
                    None,
                )
                .await
        ),
        TenantCreate::Created { .. }
    ));
    assert_eq!(ok(depot.tenant_list_for(&owner, false).await).len(), 5);
    assert_eq!(ok(depot.tenant_list_for(&owner, true).await).len(), 6);

    // tenant_create creates a personal token in the same transaction.
    let token_owner = email("owner-token");
    let tenant_id = TenantId::generate();
    let token_id = TokenId::generate();
    let expires_at = now.add_days(1);
    let outcome = ok(
        depot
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
            .await,
    );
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
    ok(
        depot
            .login_create(NewLogin {
                id: id.clone(),
                email: address.clone(),
                code_hmac: [1; 32],
                created_at: now,
                expires_at: now.add_minutes(10),
            })
            .await,
    );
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
    ok(
        depot
            .login_create(NewLogin {
                id: attempts_id.clone(),
                email: email("login-attempts"),
                code_hmac: [3; 32],
                created_at: now,
                expires_at: now.add_minutes(10),
            })
            .await,
    );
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
    ok(
        depot
            .login_create(NewLogin {
                id: expired_id.clone(),
                email: email("login-expired"),
                code_hmac: [5; 32],
                created_at: now.add_minutes(-11),
                expires_at: now.add_minutes(-1),
            })
            .await,
    );
    assert_eq!(
        ok(depot.login_verify(&expired_id, &[5; 32]).await),
        LoginVerify::Gone
    );
    assert_eq!(
        ok(depot
            .login_verify(&LoginId::generate(), &[5; 32])
            .await),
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
    ok(
        depot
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
            .await,
    );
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
        ok(depot.session_refresh(reuse_proof.clone(), dummy_next.clone()).await),
        SessionRefresh::Reused
    );
    assert_eq!(
        ok(depot
            .token_authenticate(&next_access_id, &next_access_secret)
            .await),
        None
    );
    assert_eq!(
        ok(depot
            .token_authenticate(&access_id, &access_secret)
            .await),
        None
    );
    assert_eq!(
        ok(
            depot
                .session_refresh(
                    RefreshProof {
                        refresh_id: next_refresh_id,
                        secret_sha256: next_refresh_secret,
                        now: refresh_time,
                    },
                    dummy_next.clone(),
                )
                .await
        ),
        SessionRefresh::Invalid
    );

    // Revocation matches only the correct secret and is idempotent.
    let revoke_session = SessionId::generate();
    let revoke_refresh = TokenId::generate();
    let revoke_access = TokenId::generate();
    ok(
        depot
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
            .await,
    );
    assert!(!ok(
        depot
            .session_revoke(RefreshProof {
                refresh_id: revoke_refresh.clone(),
                secret_sha256: [22; 32],
                now,
            })
            .await
    ));
    assert!(
        ok(depot
            .token_authenticate(&revoke_access, &[21; 32])
            .await)
        .is_some()
    );
    assert!(ok(
        depot
            .session_revoke(RefreshProof {
                refresh_id: revoke_refresh.clone(),
                secret_sha256: [20; 32],
                now,
            })
            .await
    ));
    assert!(ok(
        depot
            .session_revoke(RefreshProof {
                refresh_id: revoke_refresh,
                secret_sha256: [20; 32],
                now,
            })
            .await
    ));
    assert_eq!(
        ok(depot
            .token_authenticate(&revoke_access, &[21; 32])
            .await),
        None
    );

    // Bad secret and expired refresh tokens are Invalid.
    let bad_secret_id = TokenId::generate();
    let bad_secret_session = SessionId::generate();
    ok(
        depot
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
            .await,
    );
    assert_eq!(
        ok(
            depot
                .session_refresh(
                    RefreshProof {
                        refresh_id: bad_secret_id,
                        secret_sha256: [32; 32],
                        now,
                    },
                    dummy_next.clone(),
                )
                .await
        ),
        SessionRefresh::Invalid
    );
    let expired_id = TokenId::generate();
    ok(
        depot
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
            .await,
    );
    assert_eq!(
        ok(
            depot
                .session_refresh(
                    RefreshProof {
                        refresh_id: expired_id,
                        secret_sha256: [33; 32],
                        now,
                    },
                    dummy_next,
                )
                .await
        ),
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
    let info = ok(
        depot
            .personal_token_create(NewPersonalToken {
                id: token1.clone(),
                email: address.clone(),
                name: "ci".to_owned(),
                secret_sha256: [40; 32],
                created_at: now,
                expires_at: expires1,
            })
            .await,
    );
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
    assert_eq!(
        ok(depot.token_get(&TokenId::generate()).await),
        None
    );
    ok(
        depot
            .personal_token_create(NewPersonalToken {
                id: token2.clone(),
                email: address.clone(),
                name: "laptop".to_owned(),
                secret_sha256: [41; 32],
                created_at: now.add_seconds(1),
                expires_at: expires2,
            })
            .await,
    );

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
    assert_eq!(
        ok(depot.token_authenticate(&token1, &[42; 32]).await),
        None
    );

    let listed = ok(depot.personal_token_list(&address).await);
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().any(|token| token.id == token1));
    assert!(listed.iter().any(|token| token.id == token2));
    assert!(ok(depot.personal_token_list(&other).await).is_empty());

    assert!(!ok(
        depot
            .personal_token_delete(&other, &token1)
            .await
    ));
    assert!(ok(depot.personal_token_delete(&address, &token1).await));
    assert!(!ok(depot.personal_token_delete(&address, &token1).await));
    assert_eq!(
        ok(depot.token_authenticate(&token1, &[40; 32]).await),
        None
    );
    assert_eq!(ok(depot.personal_token_list(&address).await).len(), 1);

    // Expired personal tokens do not authenticate.
    let expired = TokenId::generate();
    ok(
        depot
            .personal_token_create(NewPersonalToken {
                id: expired.clone(),
                email: address.clone(),
                name: "expired".to_owned(),
                secret_sha256: [43; 32],
                created_at: now.add_days(-2),
                expires_at: now.add_days(-1),
            })
            .await,
    );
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
    ok(
        depot
            .tenant_create(
                NewTenant {
                    id: tenant_id.clone(),
                    name: "Deployments".to_owned(),
                    created_at: now,
                },
                &owner,
                None,
            )
            .await,
    );

    let file1 = sha("file-1");
    let file2 = sha("file-2");
    ok(
        depot
            .file_record(
                &tenant_id,
                &FileInfo {
                    sha256: file1.clone(),
                    size: 10,
                },
            )
            .await,
    );
    ok(
        depot
            .file_record(
                &tenant_id,
                &FileInfo {
                    sha256: file2.clone(),
                    size: 20,
                },
            )
            .await,
    );
    let missing_file = sha("missing-file");
    assert_eq!(
        ok(depot
            .missing_files(&tenant_id, &[file1.clone(), missing_file.clone()])
            .await),
        vec![missing_file.clone()]
    );
    assert!(
        ok(depot.missing_files(&tenant_id, &[]).await).is_empty()
    );

    let secret1 = secret("secret-one");
    let secret2 = secret("secret-two");
    let envelope1 = envelope("cipher-1");
    let envelope2 = envelope("cipher-2");
    let envelope3 = envelope("cipher-3");
    match ok(
        depot
            .secret_put(&tenant_id, &secret1, &envelope1)
            .await,
    ) {
        SecretPut::Created(info) => {
            assert_eq!(info.name, secret1);
            assert_eq!(info.created_at, info.updated_at);
        }
        SecretPut::Replaced(_) => panic!("first secret put should be Created"),
    }
    match ok(
        depot
            .secret_put(&tenant_id, &secret2, &envelope2)
            .await,
    ) {
        SecretPut::Created(info) => assert_eq!(info.name, secret2),
        SecretPut::Replaced(_) => panic!("secret put should be Created"),
    }
    assert_eq!(ok(depot.secret_list(&tenant_id).await).len(), 2);

    let actor_owner = account(&owner);
    let actor_other = account(&other);

    // Missing secrets roll back without allocating a version.
    let missing_secret = secret("missing-secret");
    assert_eq!(
        ok(
            depot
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
                .await
        ),
        DeploymentCreate::MissingSecrets(vec![missing_secret])
    );

    // Missing files roll back and are returned sorted.
    let missing_a = sha("missing-a");
    let missing_b = sha("missing-b");
    assert_eq!(
        ok(
            depot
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
                .await
        ),
        DeploymentCreate::MissingFiles(vec![missing_a, missing_b])
    );

    // First valid deployment is version 1: no gaps from the failed creates.
    let dep1 = match ok(
        depot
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
            .await,
    ) {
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
    assert!(
        ok(depot.deployment_secrets(&tenant_id, version(99)).await).is_empty()
    );

    // Updating the live secret does not change the deployment snapshot.
    match ok(
        depot
            .secret_put(&tenant_id, &secret1, &envelope3)
            .await,
    ) {
        SecretPut::Replaced(info) => assert_eq!(info.name, secret1),
        SecretPut::Created(_) => panic!("second secret put should be Replaced"),
    }
    assert_eq!(
        ok(depot.deployment_secrets(&tenant_id, version(1)).await),
        vec![(secret1.clone(), envelope1.clone())]
    );

    match ok(
        depot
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
            .await,
    ) {
        DeploymentCreate::Created(deployment) => assert_eq!(deployment.version, version(2)),
        other => panic!("unexpected create outcome: {other:?}"),
    }
    match ok(
        depot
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
            .await,
    ) {
        DeploymentCreate::Created(deployment) => assert_eq!(deployment.version, version(3)),
        other => panic!("unexpected create outcome: {other:?}"),
    }

    // Listing is newest first and cursor pagination works.
    let page1 = ok(
        depot
            .deployment_list(
                &tenant_id,
                Page {
                    limit: 2,
                    cursor: None,
                },
            )
            .await,
    );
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
    let page2 = ok(
        depot
            .deployment_list(
                &tenant_id,
                Page {
                    limit: 2,
                    cursor: Some(version(2)),
                },
            )
            .await,
    );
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
    let approved1 = match ok(
        depot
            .deployment_approve(&tenant_id, version(1), false, &actor_owner)
            .await,
    ) {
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
    assert!(
        ok(depot.tenant_get_for(&other, &tenant_id).await)
            .is_some()
    );

    // Version 2 was based on active=None, so approving without force is stale
    // and must roll back its status change.
    assert_eq!(
        ok(
            depot
                .deployment_approve(&tenant_id, version(2), false, &actor_owner)
                .await
        ),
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
    let approved2 = match ok(
        depot
            .deployment_approve(&tenant_id, version(2), true, &actor_owner)
            .await,
    ) {
        DeploymentApprove::Approved(deployment) => deployment,
        other => panic!("unexpected force approve outcome: {other:?}"),
    };
    assert_eq!(approved2.version, version(2));
    assert!(approved2.active);
    assert_eq!(approved2.base, None);
    assert_eq!(
        ok(depot.tenant_get_for(&other, &tenant_id).await),
        None
    );
    assert_eq!(
        some(
            ok(depot.tenant_get_for(&owner, &tenant_id).await),
            "owner tenant"
        )
        .active_deployment,
        Some(version(2))
    );

    assert_eq!(
        ok(
            depot
                .deployment_approve(&tenant_id, version(2), false, &actor_owner)
                .await
        ),
        DeploymentApprove::NotPending
    );
    assert_eq!(
        ok(
            depot
                .deployment_approve(&tenant_id, version(99), false, &actor_owner)
                .await
        ),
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
    assert!(
        ok(depot.tenant_get_for(&other, &tenant_id).await)
            .is_some()
    );
    let dep2_after = some(
        ok(depot.deployment_get(&tenant_id, version(2)).await),
        "deployment 2",
    );
    assert!(!dep2_after.deployment.active);
    assert_eq!(
        ok(depot.deployment_promote(&tenant_id, version(99)).await),
        DeploymentPromote::NotFound
    );

    let page = ok(
        depot
            .deployment_list(
                &tenant_id,
                Page {
                    limit: 10,
                    cursor: None,
                },
            )
            .await,
    );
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
        ok(
            depot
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
                .await
        ),
        DeploymentCreate::MissingSecrets(vec![secret2])
    );

    // A missing tenant returns TenantNotFound.
    assert_eq!(
        ok(
            depot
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
                .await
        ),
        DeploymentCreate::TenantNotFound
    );
}

