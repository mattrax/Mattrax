use super::*;

/// A secret's detail lists each version with the deployments that reference
/// it. Deleting the secret keeps the versions those deployments still use.
pub(crate) async fn test_secret_detail(depot: &Depot) {
    let tenant_id = create_test_tenant(depot, "Secret detail").await;
    let name = secret("detailed");
    assert_eq!(ok(depot.secret_detail(&tenant_id, &name).await), None);
    let first_by = actor_for(email("secret-first-author"));
    let first = ok(depot
        .secret_create(&tenant_id, &name, &envelope("one"), &first_by)
        .await);
    assert_eq!(first.created_by, first_by);
    let actor = actor_for(email("secret-detail-owner"));
    let created = expect!(depot
        .deployment_create(
            &tenant_id,
            NewDeployment { secrets: vec![SecretRef {
                    name: name.clone(),
                    version: SecretVersion::new(1).expect("version"),
                }], ..NewDeployment::of(sha("config-secret-detail")) },
            &actor,
        ), DeploymentCreate::Created(deployment) => deployment);

    let second_by = actor_for(email("secret-second-author"));
    ok(depot
        .secret_create(&tenant_id, &name, &envelope("two"), &second_by)
        .await);
    let detail = some(
        ok(depot.secret_detail(&tenant_id, &name).await),
        "secret detail",
    );
    assert_eq!(detail.secret.latest_version.get(), 2);
    assert_eq!(detail.versions.len(), 2);
    assert_eq!(detail.versions[0].version.get(), 1);
    assert_eq!(detail.versions[0].deployments, vec![created.version]);
    assert_eq!(detail.versions[0].deleted_at, None);
    assert_eq!(detail.versions[0].created_by, first_by);
    assert_eq!(detail.versions[1].version.get(), 2);
    assert!(detail.versions[1].deployments.is_empty());
    assert_eq!(detail.versions[1].created_by, second_by);

    assert!(ok(depot.secret_delete(&tenant_id, &name).await));
    let deleted = some(
        ok(depot.secret_detail(&tenant_id, &name).await),
        "deleted secret detail",
    );
    assert!(deleted.secret.deleted_at.is_some());
    assert_eq!(deleted.versions.len(), 2);
    assert_eq!(deleted.versions[0].deployments, vec![created.version]);
    assert!(deleted.versions[0].deleted_at.is_some());
    assert!(deleted.versions[1].deployments.is_empty());
    assert!(deleted.versions[1].deleted_at.is_some());
    assert_eq!(
        ok(depot.deployment_secrets(&tenant_id, created.version).await),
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

    for value in ["one", "two"] {
        ok(depot
            .secret_create(
                &tenant_id,
                &name,
                &envelope(value),
                &actor_for(email("secret-author")),
            )
            .await);
    }
    assert!(ok(depot.secret_delete(&tenant_id, &name).await));
    assert_eq!(
        ok(depot.secret_version_get(&tenant_id, &name, 2).await),
        None
    );

    let recreated = ok(depot
        .secret_create(
            &tenant_id,
            &name,
            &envelope("three"),
            &actor_for(email("secret-author")),
        )
        .await);
    assert_eq!(recreated.version.get(), 3);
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
        .secret_create(
            &tenant_id,
            &name,
            &envelope("four"),
            &actor_for(email("secret-author")),
        )
        .await);
    assert_eq!(again.version.get(), 4);
    let listed = ok(depot.secret_list(&tenant_id, false).await);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].latest_version.get(), 4);

    let other = ok(depot
        .secret_create(
            &tenant_id,
            &secret("other"),
            &envelope("x"),
            &actor_for(email("secret-author")),
        )
        .await);
    assert_eq!(other.version.get(), 1);
    let other_tenant = create_test_tenant(depot, "Other secret versions").await;
    let elsewhere = ok(depot
        .secret_create(
            &other_tenant,
            &name,
            &envelope("x"),
            &actor_for(email("secret-author")),
        )
        .await);
    assert_eq!(elsewhere.version.get(), 1);
}
