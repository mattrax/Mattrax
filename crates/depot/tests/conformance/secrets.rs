use super::*;
use mttx_domain::audit::{
    AuditActor, AuditData, AuditEvent, AuditFilter, AuditKind, Credential, Outcome,
};

/// A secret's detail lists each version with the deployments that reference
/// it. Deleting the secret keeps the versions those deployments still use.
pub(crate) async fn test_secret_detail(depot: &Depot) {
    let tenant_id = create_test_tenant(depot, "Secret detail").await;
    let reader = grant_as::<SecretsRead>(&tenant_id, &actor_for(email("secret-detail-reader")));
    let name = secret("detailed");
    assert_eq!(ok(depot.secret_detail(&reader, &name).await), None);
    let first_by = actor_for(email("secret-first-author"));
    let first = ok(depot
        .secret_create(
            &grant_as::<SecretsWrite>(&tenant_id, &first_by),
            &name,
            &envelope("one"),
        )
        .await);
    assert_eq!(first.created_by, first_by);
    let actor = actor_for(email("secret-detail-owner"));
    let created = expect!(depot
        .deployment_create(
            &tenant_id,
            NewDeployment { secrets: vec![SecretRef {
                    name: name.clone(),
                    version: SecretVersion::new(1).expect("version"),
                }], ..deployment_of(sha("config-secret-detail")) },
            &actor,
        ), DeploymentCreate::Created(deployment) => deployment);

    let second_by = actor_for(email("secret-second-author"));
    ok(depot
        .secret_create(
            &grant_as::<SecretsWrite>(&tenant_id, &second_by),
            &name,
            &envelope("two"),
        )
        .await);
    let detail = some(
        ok(depot.secret_detail(&reader, &name).await),
        "secret detail",
    );
    assert_eq!(detail.secret.latest_version.get(), 2);
    assert_eq!(detail.versions.len(), 2);
    assert_eq!(detail.versions[0].version.get(), 1);
    assert_eq!(detail.versions[0].deployments, vec![created.id.clone()]);
    assert_eq!(detail.versions[0].deleted_at, None);
    assert_eq!(detail.versions[0].created_by, first_by);
    assert_eq!(detail.versions[1].version.get(), 2);
    assert!(detail.versions[1].deployments.is_empty());
    assert_eq!(detail.versions[1].created_by, second_by);

    let writer = grant_as::<SecretsWrite>(&tenant_id, &actor);
    assert!(ok(depot.secret_delete(&writer, &name).await));
    let deleted = some(
        ok(depot.secret_detail(&reader, &name).await),
        "deleted secret detail",
    );
    assert!(deleted.secret.deleted_at.is_some());
    assert_eq!(deleted.versions.len(), 2);
    assert_eq!(deleted.versions[0].deployments, vec![created.id.clone()]);
    assert!(deleted.versions[0].deleted_at.is_some());
    assert!(deleted.versions[1].deployments.is_empty());
    assert!(deleted.versions[1].deleted_at.is_some());
    assert_eq!(
        ok(depot.deployment_secrets(&tenant_id, &created.id).await),
        vec![(
            SecretRef {
                name: name.clone(),
                version: SecretVersion::new(1).expect("version"),
            },
            envelope("one"),
        )]
    );
}

/// Deleting a secret clears the envelopes nothing references but keeps the
/// version rows, so a later create must not hand out one of their numbers
/// again: `name@version` always refers to the same value.
pub(crate) async fn test_secret_versions_are_never_reused(depot: &Depot) {
    let tenant_id = create_test_tenant(depot, "Secret versions").await;
    let name = secret("reused");
    let author = actor_for(email("secret-author"));
    let writer = grant_as::<SecretsWrite>(&tenant_id, &author);
    let reader = grant_as::<SecretsRead>(&tenant_id, &author);

    for value in ["one", "two"] {
        ok(depot.secret_create(&writer, &name, &envelope(value)).await);
    }
    assert!(ok(depot.secret_delete(&writer, &name).await));
    assert_eq!(ok(depot.secret_version_get(&reader, &name, 2).await), None);

    let recreated = ok(depot
        .secret_create(&writer, &name, &envelope("three"))
        .await);
    assert_eq!(recreated.version.get(), 3);
    assert_eq!(ok(depot.secret_version_get(&reader, &name, 2).await), None);
    assert_eq!(
        ok(depot.secret_version_get(&reader, &name, 3).await),
        Some(envelope("three"))
    );

    assert!(ok(depot.secret_delete(&writer, &name).await));
    let again = ok(depot.secret_create(&writer, &name, &envelope("four")).await);
    assert_eq!(again.version.get(), 4);
    let listed = ok(depot.secret_list(&reader, false).await);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].latest_version.get(), 4);

    let other = ok(depot
        .secret_create(&writer, &secret("other"), &envelope("x"))
        .await);
    assert_eq!(other.version.get(), 1);
    let other_tenant = create_test_tenant(depot, "Other secret versions").await;
    let elsewhere = ok(depot
        .secret_create(
            &grant_as::<SecretsWrite>(&other_tenant, &author),
            &name,
            &envelope("x"),
        )
        .await);
    assert_eq!(elsewhere.version.get(), 1);
}

/// Each secret mutation records one event in its transaction, attributed to the grant's
/// identity. A delete that changes nothing records none, and reading secret metadata records none.
pub(crate) async fn test_secret_mutations_record_audit_events(depot: &Depot) {
    let tenant_id = create_test_tenant(depot, "Secret audit").await;
    let name = secret("audited");
    let author = actor_for(email("secret-audit-author"));
    let writer = grant_as::<SecretsWrite>(&tenant_id, &author);
    let reader = grant_as::<SecretsRead>(&tenant_id, &author);
    assert!(secret_events(depot, &tenant_id).await.is_empty());

    ok(depot.secret_create(&writer, &name, &envelope("one")).await);
    ok(depot.secret_create(&writer, &name, &envelope("two")).await);
    assert!(ok(depot.secret_delete(&writer, &name).await));
    assert!(!ok(depot.secret_delete(&writer, &name).await));
    assert!(!ok(depot
        .secret_delete(&writer, &secret("never-created"))
        .await));
    ok(depot.secret_detail(&reader, &name).await);
    ok(depot.secret_list(&reader, true).await);

    let events = secret_events(depot, &tenant_id).await;
    let mut kinds: Vec<AuditKind> = events.iter().map(|event| event.data.kind()).collect();
    kinds.sort();
    let mut expected = vec![
        AuditKind::SecretVersionCreated,
        AuditKind::SecretVersionCreated,
        AuditKind::SecretDeleted,
    ];
    expected.sort();
    assert_eq!(kinds, expected);
    for event in &events {
        assert_eq!(event.tenant, tenant_id);
        assert_eq!(
            event.actor,
            AuditActor::identity(&author, Credential::Cookie, None)
        );
        assert!(event.origin.is_none());
        assert_eq!(event.outcome, Outcome::Success);
        match &event.data {
            AuditData::SecretVersionCreated { name: named, .. }
            | AuditData::SecretDeleted { name: named } => assert_eq!(named, &name),
            other => panic!("unexpected event {other:?}"),
        }
    }
}

/// The secret events of a tenant, newest first.
async fn secret_events(depot: &Depot, tenant: &TenantId) -> Vec<AuditEvent> {
    ok(depot.audit_list(tenant, &AuditFilter::All, None, 500).await)
        .items
        .into_iter()
        .filter(|event| event.data.kind().as_str().starts_with("secret."))
        .collect()
}
