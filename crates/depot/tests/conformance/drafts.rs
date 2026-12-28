use super::*;
use mttx_depot::{
    Compiled, DeploymentApprove, DraftCommit, DraftCreate, DraftExpiry, DraftFile, NewDraft,
    ObjectKind, Page,
};

/// The objects an expiry freed, sorted so comparisons don't depend on row order.
fn expired(outcome: DraftExpiry) -> Vec<(ObjectKind, Sha256)> {
    match outcome {
        DraftExpiry::Expired(freed) => sorted(freed.objects),
        other => panic!("unexpected outcome: {other:?}"),
    }
}

fn sorted(mut objects: Vec<(ObjectKind, Sha256)>) -> Vec<(ObjectKind, Sha256)> {
    objects.sort();
    objects
}

fn draft_of(
    id: &DeploymentId,
    config: &Sha256,
    files: Vec<DraftFile>,
    compiled: Option<Compiled>,
) -> NewDraft {
    NewDraft {
        id: id.clone(),
        config: config.clone(),
        message: Some("draft".to_owned()),
        secrets: Vec::new(),
        files,
        compiled,
    }
}

pub(crate) async fn test_drafts(depot: &Depot) {
    let owner = email("draft-owner");
    let tenant_id = new_id::<TenantId>();
    create_tenant(depot, &tenant_id, "Drafts", &owner).await;
    let actor = actor_for(owner.clone());
    let uploaded = sha("draft-uploaded-file");
    let shared = sha("draft-shared-file");
    let draft_id = deployment_id_of("draft-one");
    let config = sha("draft-config-one");

    let files = vec![
        DraftFile {
            sha256: uploaded.clone(),
            uploaded: true,
        },
        DraftFile {
            sha256: shared.clone(),
            uploaded: false,
        },
    ];
    assert_eq!(
        ok(depot
            .deployment_draft_create(
                &grant_as::<DeploymentsWrite>(&tenant_id, &actor),
                draft_of(&draft_id, &config, files, None)
            )
            .await),
        DraftCreate::Created
    );

    let listed = ok(depot
        .deployment_list(
            &grant_as::<DeploymentsRead>(&tenant_id, &default_actor()),
            Page {
                limit: 100,
                cursor: None,
            },
        )
        .await);
    assert!(listed.items.iter().all(|item| item.id != draft_id));
    assert!(
        ok(depot
            .deployment_get(
                &grant_as::<DeploymentsRead>(&tenant_id, &default_actor()),
                &draft_id
            )
            .await)
        .is_none()
    );
    assert!(ok(depot.deployment_config(&tenant_id, &draft_id).await).is_none());
    assert!(ok(depot.deployment_artefacts(&tenant_id, &draft_id).await).is_none());
    assert!(
        ok(depot
            .deployment_files(
                &grant_as::<DeploymentsRead>(&tenant_id, &default_actor()),
                &draft_id
            )
            .await)
        .is_none()
    );
    assert_eq!(
        ok(depot
            .deployment_approve(
                &grant_as::<DeploymentsApprove>(&tenant_id, &actor),
                draft_id.clone(),
                plan(false, None)
            )
            .await),
        DeploymentApprove::NotFound
    );
    let record = some(
        ok(depot
            .deployment_draft(
                &grant_as::<DeploymentsWrite>(&tenant_id, &default_actor()),
                &draft_id,
            )
            .await),
        "live draft",
    );
    assert_eq!(record.config, config);
    assert!(!record.compiled);

    assert_eq!(
        ok(depot
            .deployment_commit(
                &grant_as::<DeploymentsWrite>(&tenant_id, &default_actor()),
                &draft_id
            )
            .await),
        DraftCommit::NotCompiled
    );
    ok(depot
        .deployment_draft_mark_uploaded(
            &grant_as::<DeploymentsWrite>(&tenant_id, &default_actor()),
            &draft_id,
            std::slice::from_ref(&shared),
        )
        .await);
    assert!(ok(depot
        .deployment_draft_compile(
            &grant_as::<DeploymentsWrite>(&tenant_id, &default_actor()),
            &draft_id,
            Compiled::default()
        )
        .await));

    let committed = match ok(depot
        .deployment_commit(
            &grant_as::<DeploymentsWrite>(&tenant_id, &default_actor()),
            &draft_id,
        )
        .await)
    {
        DraftCommit::Committed(deployment) => deployment,
        other => panic!("unexpected outcome: {other:?}"),
    };
    assert_eq!(committed.state, DeploymentState::Pending);
    assert_eq!(
        ok(depot
            .deployment_commit(
                &grant_as::<DeploymentsWrite>(&tenant_id, &default_actor()),
                &draft_id
            )
            .await),
        DraftCommit::AlreadyCommitted
    );
    assert!(
        ok(depot
            .deployment_draft(
                &grant_as::<DeploymentsWrite>(&tenant_id, &default_actor()),
                &draft_id
            )
            .await)
        .is_none()
    );
    assert!(
        ok(depot
            .deployment_get(
                &grant_as::<DeploymentsRead>(&tenant_id, &default_actor()),
                &draft_id
            )
            .await)
        .is_some()
    );
    let mut expected = vec![uploaded.clone(), shared.clone()];
    expected.sort();
    assert_eq!(
        ok(depot
            .deployment_files(
                &grant_as::<DeploymentsRead>(&tenant_id, &default_actor()),
                &draft_id
            )
            .await),
        Some(expected)
    );
    assert_eq!(
        ok(depot
            .deployment_draft_expire(&system_grant::<Sweep>(&tenant_id), &draft_id)
            .await),
        DraftExpiry::NotFound
    );
    assert!(matches!(
        ok(depot
            .deployment_approve(
                &grant_as::<DeploymentsApprove>(&tenant_id, &actor),
                draft_id.clone(),
                plan(false, None)
            )
            .await),
        DeploymentApprove::Approved(_)
    ));
}

/// A clock the test moves forward, so drafts can expire.
struct StepClock(std::sync::atomic::AtomicI64);

impl Clock for StepClock {
    fn now(&self) -> Timestamp {
        Timestamp::from_unix_timestamp(self.0.load(std::sync::atomic::Ordering::SeqCst))
            .expect("valid timestamp")
    }
}

#[tokio::test]
async fn sqlite_draft_expiry() {
    const START: i64 = 1_800_000_000;
    const LIFETIME: i64 = 24 * 60 * 60;
    let clock = Arc::new(StepClock(std::sync::atomic::AtomicI64::new(START)));
    let depot = Depot::connect("sqlite::memory:", clock.clone(), Arc::new(SystemEntropy))
        .await
        .expect("connect sqlite depot");
    let owner = email("expiry-owner");
    let tenant_id = new_id::<TenantId>();
    create_tenant(&depot, &tenant_id, "Expiry", &owner).await;
    let actor = actor_for(owner.clone());

    let shared = sha("expiry-shared-file");
    let only_a = sha("expiry-only-a-file");
    let kept = sha("expiry-kept-file");
    let (draft_a, draft_b, draft_c, committed_c) = (
        deployment_id_of("expiry-a"),
        deployment_id_of("expiry-b"),
        deployment_id_of("expiry-c"),
        deployment_id_of("expiry-committed"),
    );
    let (config_a, config_b, config_c, config_d) = (
        sha("expiry-config-a"),
        sha("expiry-config-b"),
        sha("expiry-config-c"),
        sha("expiry-config-d"),
    );
    let uploaded = |sha256: &Sha256| DraftFile {
        sha256: sha256.clone(),
        uploaded: true,
    };
    let referenced = |sha256: &Sha256| DraftFile {
        sha256: sha256.clone(),
        uploaded: false,
    };
    ok(depot
        .deployment_draft_create(
            &grant_as::<DeploymentsWrite>(&tenant_id, &actor),
            draft_of(
                &draft_a,
                &config_a,
                vec![uploaded(&shared), uploaded(&only_a)],
                Some(Compiled::default()),
            ),
        )
        .await);
    ok(depot
        .deployment_draft_create(
            &grant_as::<DeploymentsWrite>(&tenant_id, &actor),
            draft_of(
                &draft_b,
                &config_b,
                vec![referenced(&shared)],
                Some(Compiled::default()),
            ),
        )
        .await);
    ok(depot
        .deployment_draft_create(
            &grant_as::<DeploymentsWrite>(&tenant_id, &actor),
            draft_of(
                &committed_c,
                &config_c,
                vec![uploaded(&kept)],
                Some(Compiled::default()),
            ),
        )
        .await);
    ok(depot
        .deployment_commit(
            &grant_as::<DeploymentsWrite>(&tenant_id, &default_actor()),
            &committed_c,
        )
        .await);
    ok(depot
        .deployment_draft_create(
            &grant_as::<DeploymentsWrite>(&tenant_id, &actor),
            draft_of(
                &draft_c,
                &config_d,
                vec![referenced(&kept)],
                Some(Compiled::default()),
            ),
        )
        .await);

    let not_due = clock.0.load(std::sync::atomic::Ordering::SeqCst) + LIFETIME - 1;
    clock.0.store(not_due, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        ok(depot
            .deployment_draft_expire(&system_grant::<Sweep>(&tenant_id), &draft_a)
            .await),
        DraftExpiry::NotDue
    );
    assert!(ok(depot.deployment_drafts_expired(clock.now(), 10).await).is_empty());

    clock
        .0
        .store(START + LIFETIME, std::sync::atomic::Ordering::SeqCst);
    let due = ok(depot.deployment_drafts_expired(clock.now(), 10).await);
    assert_eq!(due.len(), 3);

    let freed_a = expired(ok(depot
        .deployment_draft_expire(&system_grant::<Sweep>(&tenant_id), &draft_a)
        .await));
    assert_eq!(
        freed_a,
        sorted(vec![
            (ObjectKind::Config, config_a.clone()),
            (ObjectKind::File, only_a.clone())
        ])
    );

    let freed_b = expired(ok(depot
        .deployment_draft_expire(&system_grant::<Sweep>(&tenant_id), &draft_b)
        .await));
    assert_eq!(
        freed_b,
        sorted(vec![
            (ObjectKind::Config, config_b.clone()),
            (ObjectKind::File, shared.clone())
        ])
    );

    let freed_c = expired(ok(depot
        .deployment_draft_expire(&system_grant::<Sweep>(&tenant_id), &draft_c)
        .await));
    assert_eq!(freed_c, sorted(vec![(ObjectKind::Config, config_d)]));
    assert_eq!(
        ok(depot
            .deployment_files(
                &grant_as::<DeploymentsRead>(&tenant_id, &default_actor()),
                &committed_c
            )
            .await),
        Some(vec![kept.clone()])
    );
    assert!(ok(depot.deployment_drafts_expired(clock.now(), 10).await).is_empty());
}

#[tokio::test]
async fn sqlite_draft_expiry_frees_compiled_objects_once_unreferenced() {
    const START: i64 = 1_800_000_000;
    const LIFETIME: i64 = 24 * 60 * 60;
    let clock = Arc::new(StepClock(std::sync::atomic::AtomicI64::new(START)));
    let depot = Depot::connect("sqlite::memory:", clock.clone(), Arc::new(SystemEntropy))
        .await
        .expect("connect sqlite depot");
    let owner = email("compiled-owner");
    let tenant_id = new_id::<TenantId>();
    create_tenant(&depot, &tenant_id, "Compiled", &owner).await;
    let actor = actor_for(owner.clone());

    let (manifest, declaration, asset, bundle, windows) = (
        sha("compiled-manifest"),
        sha("compiled-declaration"),
        sha("compiled-asset"),
        sha("compiled-apple-bundle"),
        sha("compiled-windows-bundle"),
    );
    let (draft_a, draft_b) = (
        deployment_id_of("compiled-a"),
        deployment_id_of("compiled-b"),
    );
    let (config_a, config_b) = (sha("compiled-config-a"), sha("compiled-config-b"));
    let compiled_a = Compiled {
        android_manifest: Some(manifest.clone()),
        apple_bundle: Some(bundle.clone()),
        windows_bundle: Some(windows.clone()),
        android_declarations: vec![declaration.clone()],
        apple_assets: vec![asset.clone()],
        ..Compiled::default()
    };
    let compiled_b = Compiled {
        android_declarations: vec![declaration.clone()],
        ..Compiled::default()
    };
    ok(depot
        .deployment_draft_create(
            &grant_as::<DeploymentsWrite>(&tenant_id, &actor),
            draft_of(&draft_a, &config_a, Vec::new(), Some(compiled_a)),
        )
        .await);
    ok(depot
        .deployment_draft_create(
            &grant_as::<DeploymentsWrite>(&tenant_id, &actor),
            draft_of(&draft_b, &config_b, Vec::new(), Some(compiled_b)),
        )
        .await);
    assert!(matches!(
        ok(depot
            .deployment_commit(
                &grant_as::<DeploymentsWrite>(&tenant_id, &default_actor()),
                &draft_b
            )
            .await),
        DraftCommit::Committed(_)
    ));

    let objects = ok(depot
        .deployment_objects(
            &grant_as::<DeploymentsWrite>(&tenant_id, &default_actor()),
            &draft_a,
        )
        .await);
    assert_eq!(objects.len(), 6);

    clock
        .0
        .store(START + LIFETIME, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        expired(ok(depot
            .deployment_draft_expire(&system_grant::<Sweep>(&tenant_id), &draft_a)
            .await)),
        sorted(vec![
            (ObjectKind::Config, config_a),
            (ObjectKind::AndroidManifest, manifest),
            (ObjectKind::AppleBundle, bundle),
            (ObjectKind::WindowsBundle, windows),
            (ObjectKind::AppleAsset, asset),
        ])
    );
}

#[tokio::test]
async fn sqlite_pending_deletion_refuses_commit_until_cleared() {
    const START: i64 = 1_800_000_000;
    const LIFETIME: i64 = 24 * 60 * 60;
    let clock = Arc::new(StepClock(std::sync::atomic::AtomicI64::new(START)));
    let depot = Depot::connect("sqlite::memory:", clock.clone(), Arc::new(SystemEntropy))
        .await
        .expect("connect sqlite depot");
    let owner = email("pending-owner");
    let tenant_id = new_id::<TenantId>();
    create_tenant(&depot, &tenant_id, "Pending", &owner).await;
    let actor = actor_for(owner.clone());

    let file = sha("pending-file");
    let (draft_a, draft_b, draft_c) = (
        deployment_id_of("pending-a"),
        deployment_id_of("pending-b"),
        deployment_id_of("pending-c"),
    );
    let (config_a, config_b, config_c) = (
        sha("pending-config-a"),
        sha("pending-config-b"),
        sha("pending-config-c"),
    );
    let file_of = |uploaded: bool| DraftFile {
        sha256: file.clone(),
        uploaded,
    };
    ok(depot
        .deployment_draft_create(
            &grant_as::<DeploymentsWrite>(&tenant_id, &actor),
            draft_of(
                &draft_a,
                &config_a,
                vec![file_of(true)],
                Some(Compiled::default()),
            ),
        )
        .await);
    ok(depot
        .deployment_draft_create(
            &grant_as::<DeploymentsWrite>(&tenant_id, &actor),
            draft_of(
                &draft_b,
                &config_b,
                vec![file_of(false)],
                Some(Compiled::default()),
            ),
        )
        .await);

    clock
        .0
        .store(START + LIFETIME, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        expired(ok(depot
            .deployment_draft_expire(&system_grant::<Sweep>(&tenant_id), &draft_a)
            .await)),
        sorted(vec![(ObjectKind::Config, config_a.clone())]),
        "B still references the file, so only A's configuration is freed"
    );
    assert_eq!(
        expired(ok(depot
            .deployment_draft_expire(&system_grant::<Sweep>(&tenant_id), &draft_b)
            .await)),
        sorted(vec![
            (ObjectKind::Config, config_b.clone()),
            (ObjectKind::File, file.clone())
        ])
    );

    let mut pending: Vec<(ObjectKind, Sha256)> =
        ok(depot.deployment_object_deletions_pending(100).await)
            .into_iter()
            .map(|(tenant, kind, sha256)| {
                assert_eq!(tenant, tenant_id);
                (kind, sha256)
            })
            .collect();
    pending.sort();
    assert_eq!(
        pending,
        sorted(vec![
            (ObjectKind::Config, config_a.clone()),
            (ObjectKind::Config, config_b.clone()),
            (ObjectKind::File, file.clone()),
        ])
    );

    ok(depot
        .deployment_draft_create(
            &grant_as::<DeploymentsWrite>(&tenant_id, &actor),
            draft_of(
                &draft_c,
                &config_c,
                vec![file_of(false)],
                Some(Compiled::default()),
            ),
        )
        .await);
    assert_eq!(
        ok(depot
            .deployment_commit(
                &grant_as::<DeploymentsWrite>(&tenant_id, &default_actor()),
                &draft_c
            )
            .await),
        DraftCommit::PendingDeletion(vec![(ObjectKind::File, file.clone())]),
        "a draft that references a pending file is refused"
    );
    assert!(
        ok(depot
            .deployment_draft(
                &grant_as::<DeploymentsWrite>(&tenant_id, &default_actor()),
                &draft_c
            )
            .await)
        .is_some()
    );
    assert_eq!(
        ok(depot
            .deployment_object_deletions_among(
                &grant_as::<DeploymentsWrite>(&tenant_id, &default_actor()),
                &[(ObjectKind::File, file.clone())]
            )
            .await),
        vec![(ObjectKind::File, file.clone())]
    );

    ok(depot
        .deployment_object_deletion_clear(
            &system_grant::<Sweep>(&tenant_id),
            ObjectKind::Config,
            &config_a,
        )
        .await);
    ok(depot
        .deployment_object_deletion_clear(
            &system_grant::<Sweep>(&tenant_id),
            ObjectKind::Config,
            &config_b,
        )
        .await);
    assert_eq!(
        ok(depot
            .deployment_object_deletions_among(
                &grant_as::<DeploymentsWrite>(&tenant_id, &default_actor()),
                &[(ObjectKind::File, file.clone())]
            )
            .await),
        vec![(ObjectKind::File, file.clone())],
        "the file stays pending until its own deletion is cleared"
    );
    ok(depot
        .deployment_object_deletion_clear(
            &system_grant::<Sweep>(&tenant_id),
            ObjectKind::File,
            &file,
        )
        .await);
    assert!(
        ok(depot
            .deployment_object_deletions_among(
                &grant_as::<DeploymentsWrite>(&tenant_id, &default_actor()),
                &[(ObjectKind::File, file.clone())]
            )
            .await)
        .is_empty()
    );
    assert!(matches!(
        ok(depot
            .deployment_commit(
                &grant_as::<DeploymentsWrite>(&tenant_id, &default_actor()),
                &draft_c
            )
            .await),
        DraftCommit::Committed(_)
    ));
    let _ = config_c;
}
