use super::*;

pub(crate) async fn test_deployments(depot: &Depot) {
    let owner = email("deploy-owner");
    let other = email("deploy-other");
    let tenant_id = new_id::<TenantId>();
    create_tenant(depot, &tenant_id, "Deployments", &owner).await;
    let actor_owner = actor_for(owner.clone());
    let actor_other = actor_for(other.clone());

    let secret1 = secret("secret-one");
    let secret2 = secret("secret-two");
    let info1 = ok(depot
        .secret_create(
            &grant_as::<SecretsWrite>(&tenant_id, &actor_for(email("secret-author"))),
            &secret1,
            &envelope("cipher-1"),
        )
        .await);
    assert_eq!(
        (info1.name.clone(), info1.version.get()),
        (secret1.clone(), 1)
    );
    ok(depot
        .secret_create(
            &grant_as::<SecretsWrite>(&tenant_id, &actor_for(email("secret-author"))),
            &secret2,
            &envelope("cipher-2"),
        )
        .await);
    let ref1 = SecretRef {
        name: secret1.clone(),
        version: SecretVersion::new(1).expect("version"),
    };
    let missing_ref = SecretRef {
        name: secret("missing-secret"),
        version: SecretVersion::new(1).expect("version"),
    };
    assert_eq!(
        ok(depot
            .deployment_create(
                &tenant_id,
                NewDeployment {
                    message: Some("bad".to_owned()),
                    secrets: vec![ref1.clone(), missing_ref.clone()],
                    ..deployment_of(sha("config-bad-secret"))
                },
                &actor_owner,
            )
            .await),
        DeploymentCreate::Rejected(vec![SecretRejection::Missing(missing_ref)])
    );

    let dep2 = expect!(depot
        .deployment_create(
            &tenant_id,
            NewDeployment { message: Some("two".to_owned()), secrets: vec![ref1.clone()], ..deployment_of(sha("config-2")) },
            &actor_owner,
        ), DeploymentCreate::Created(deployment) => deployment);
    assert_eq!(
        dep2,
        Deployment {
            id: deployment_id_of("config-2"),
            state: DeploymentState::Pending,
            base: Some(genesis_id(&tenant_id)),
            message: Some("two".to_owned()),
            created_at: dep2.created_at,
            created_by: actor_owner.clone(),
            activations: Vec::new(),
            warnings: Vec::new(),
        }
    );
    let detail2 = some(
        ok(depot
            .deployment_get(&tenant_id, &deployment_id_of("config-2"))
            .await),
        "version 2",
    );
    assert_eq!(detail2.secrets, vec![ref1.clone()]);

    let approved2 = expect!(depot
        .deployment_approve(
            &tenant_id,
            deployment_id_of("config-2"),
            &actor_other,
            plan(false, None),
        ), DeploymentApprove::Approved(deployment) => deployment);
    assert_eq!(approved2.state, DeploymentState::Active);
    assert_eq!(approved2.activations.len(), 1);
    assert_eq!(approved2.activations[0].seq, 2);
    assert_eq!(approved2.activations[0].actor, actor_other);
    assert_eq!(
        some(ok(depot.tenant_get(&tenant_id).await), "tenant").active_deployment,
        Some(deployment_id_of("config-2"))
    );
    assert_eq!(
        ok(depot
            .deployment_approve(
                &tenant_id,
                deployment_id_of("config-2"),
                &actor_owner,
                plan(false, None)
            )
            .await),
        DeploymentApprove::AlreadyActive
    );
    assert_eq!(
        ok(depot
            .deployment_approve(
                &tenant_id,
                DeploymentId::from_label("deployment-99"),
                &actor_owner,
                plan(false, None)
            )
            .await),
        DeploymentApprove::NotFound
    );

    let dep3 = expect!(depot
        .deployment_create(
            &tenant_id,
            deployment_of(sha("config-3")),
            &actor_owner,
        ), DeploymentCreate::Created(deployment) => deployment);
    assert_eq!(dep3.base, Some(deployment_id_of("config-2")));
    ok(depot
        .deployment_create(&tenant_id, deployment_of(sha("config-4")), &actor_owner)
        .await);
    let approved4 = expect!(depot
        .deployment_approve(
            &tenant_id,
            deployment_id_of("config-4"),
            &actor_owner,
            plan(false, None),
        ), DeploymentApprove::Approved(deployment) => deployment);
    assert_eq!(approved4.state, DeploymentState::Active);
    expect!(depot
    .deployment_approve(
        &tenant_id,
        deployment_id_of("config-3"),
        &actor_owner,
        plan(false, None),
    ), DeploymentApprove::Warnings(warnings) => {
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].code, "stale-base");
    });
    let approved3 = expect!(depot
        .deployment_approve(
            &tenant_id,
            deployment_id_of("config-3"),
            &actor_owner,
            plan(true, None),
        ), DeploymentApprove::Approved(deployment) => deployment);
    assert_eq!(approved3.state, DeploymentState::Active);

    let rolled_back = expect!(depot
        .deployment_approve(
            &tenant_id,
            deployment_id_of("config-2"),
            &actor_owner,
            plan(false, None),
        ), DeploymentApprove::Approved(deployment) => deployment);
    assert_eq!(rolled_back.state, DeploymentState::Active);
    assert_eq!(rolled_back.activations.len(), 2);
    let page = ok(depot
        .deployment_list(
            &tenant_id,
            Page {
                limit: 20,
                cursor: None,
            },
        )
        .await);
    let statuses: Vec<(DeploymentId, DeploymentState)> = page
        .items
        .iter()
        .map(|deployment| (deployment.id.clone(), deployment.state))
        .collect();
    let mut expected = vec![
        (deployment_id_of("config-4"), DeploymentState::Superseded),
        (deployment_id_of("config-3"), DeploymentState::Superseded),
        (deployment_id_of("config-2"), DeploymentState::Active),
        (genesis_id(&tenant_id), DeploymentState::Superseded),
    ];
    expected.sort_by(|a, b| b.0.cmp(&a.0));
    assert_eq!(statuses, expected, "newest ID first");

    let warned = Issue::warning("unused-role", "/tenant/access", "stored warning");
    let dep5 = expect!(depot
        .deployment_create(
            &tenant_id,
            NewDeployment { warnings: vec![warned.clone()], ..deployment_of(sha("config-5")) },
            &actor_owner,
        ), DeploymentCreate::Created(deployment) => deployment);
    assert_eq!(
        ok(depot
            .deployment_approve(&tenant_id, dep5.id.clone(), &actor_owner, plan(false, None))
            .await),
        DeploymentApprove::Warnings(vec![warned.clone()])
    );
    let forced = expect!(depot
        .deployment_approve(
            &tenant_id,
            dep5.id.clone(),
            &actor_owner,
            plan(true, None),
        ), DeploymentApprove::Approved(deployment) => deployment);
    assert_eq!(forced.warnings, vec![warned]);

    let domain = "acme.example.test";
    let dep6 = expect!(depot
        .deployment_create(
            &tenant_id,
            deployment_of(sha("config-6")),
            &actor_owner,
        ), DeploymentCreate::Created(deployment) => deployment);
    ok(depot
        .deployment_approve(
            &tenant_id,
            dep6.id.clone(),
            &actor_owner,
            plan(false, Some(domain)),
        )
        .await);
    assert_eq!(
        some(
            ok(depot.tenant_find_by_domain(domain).await),
            "domain holder"
        )
        .id,
        tenant_id
    );
    let rival = new_id::<TenantId>();
    create_tenant(depot, &rival, "Rival", &other).await;
    let rival_deployment = expect!(depot
        .deployment_create(
            &rival,
            deployment_of(sha("config-rival")),
            &actor_other,
        ), DeploymentCreate::Created(deployment) => deployment);
    assert_eq!(
        ok(depot
            .deployment_approve(
                &rival,
                rival_deployment.id.clone(),
                &actor_other,
                plan(false, Some(domain))
            )
            .await),
        DeploymentApprove::DomainTaken
    );
    assert_eq!(
        some(ok(depot.tenant_get(&rival).await), "rival").active_deployment,
        Some(genesis_id(&rival))
    );
    ok(depot
        .deployment_approve(
            &tenant_id,
            deployment_id_of("config-2"),
            &actor_owner,
            plan(false, None),
        )
        .await);
    assert_eq!(ok(depot.tenant_find_by_domain(domain).await), None);
}

/// Creates a deployment without activating it, and returns its version.
pub(crate) async fn create_deployment(
    depot: &Depot,
    tenant: &TenantId,
    owner: &Email,
    tag: &str,
) -> DeploymentId {
    expect!(depot
        .deployment_create(
            tenant,
            deployment_of(sha(tag)),
            &account(owner),
        ), DeploymentCreate::Created(deployment) => deployment.id.clone())
}

/// Creates a deployment and activates it, setting the tenant's domain.
pub(crate) async fn activate_with_domain(
    depot: &Depot,
    tenant: &TenantId,
    owner: &Email,
    tag: &str,
    domain: Option<&str>,
) {
    let version = create_deployment(depot, tenant, owner, tag).await;
    expect!(depot
        .deployment_approve(tenant, version, &account(owner), plan(false, domain))
        , DeploymentApprove::Approved(_) => {})
}

pub(crate) async fn test_android_policies_and_domains(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Android Policies").await;
    let source_key = format!("mdm/policies/{}.yaml", new_id::<TenantId>());
    assert_eq!(
        ok(depot.policy_mapping_get(&tenant, &source_key).await),
        None
    );

    let first = PolicyId::generate(&SystemClock, &SystemEntropy);
    let owner = email("android-policy-actor");
    let manifest = Manifest::from_declarations(&[Declaration::activation(
        declaration_id("android-policy"),
        None,
        Vec::new(),
    )]);
    let created = ok(depot
        .deployment_create(
            &tenant,
            NewDeployment {
                message: Some("android".to_owned()),
                android_manifest: Some(manifest.token.clone()),
                policies: vec![(source_key.clone(), first.clone())],
                ..deployment_of(sha("android-policy-config"))
            },
            &account(&owner),
        )
        .await);
    let deployment = match created {
        DeploymentCreate::Created(deployment) => deployment,
        other => panic!("unexpected deployment create outcome: {other:?}"),
    };
    assert_eq!(
        ok(depot.policy_mapping_get(&tenant, &source_key).await),
        Some(first)
    );
    assert_eq!(
        ok(depot.deployment_artefacts(&tenant, &deployment.id).await),
        Some(mttx_depot::DeploymentArtefacts {
            config: sha("android-policy-config"),
            android_manifest: Some(manifest.token.clone()),
            apple_bundle: None,
            windows_bundle: None,
        })
    );
    let DeploymentCreate::Created(apple) = ok(depot
        .deployment_create(
            &tenant,
            NewDeployment {
                apple_bundle: Some(sha("apple-bundle")),
                ..deployment_of(sha("apple-policy-config"))
            },
            &account(&owner),
        )
        .await)
    else {
        panic!("apple deployment was not created");
    };
    assert_eq!(
        ok(depot.deployment_artefacts(&tenant, &apple.id).await),
        Some(mttx_depot::DeploymentArtefacts {
            config: sha("apple-policy-config"),
            android_manifest: None,
            apple_bundle: Some(sha("apple-bundle")),
            windows_bundle: None,
        })
    );
    let DeploymentCreate::Created(windows) = ok(depot
        .deployment_create(
            &tenant,
            NewDeployment {
                windows_bundle: Some(sha("windows-bundle")),
                ..deployment_of(sha("windows-policy-config"))
            },
            &account(&owner),
        )
        .await)
    else {
        panic!("windows deployment was not created");
    };
    assert_eq!(
        ok(depot.deployment_artefacts(&tenant, &windows.id).await),
        Some(mttx_depot::DeploymentArtefacts {
            config: sha("windows-policy-config"),
            android_manifest: None,
            apple_bundle: None,
            windows_bundle: Some(sha("windows-bundle")),
        })
    );

    let second = PolicyId::generate(&SystemClock, &SystemEntropy);
    ok(depot
        .deployment_create(
            &tenant,
            NewDeployment {
                policies: vec![(source_key.clone(), second.clone())],
                ..deployment_of(sha("android-policy-config-2"))
            },
            &account(&owner),
        )
        .await);
    assert_eq!(
        ok(depot.policy_mapping_get(&tenant, &source_key).await),
        Some(second.clone())
    );

    let rejected = PolicyId::generate(&SystemClock, &SystemEntropy);
    let outcome = ok(depot
        .deployment_create(
            &tenant,
            NewDeployment {
                secrets: vec![SecretRef {
                    name: secret("android-policy-missing-secret"),
                    version: SecretVersion::new(1).expect("version"),
                }],
                policies: vec![(source_key.clone(), rejected)],
                ..deployment_of(sha("android-policy-config-3"))
            },
            &account(&owner),
        )
        .await);
    assert!(matches!(outcome, DeploymentCreate::Rejected(_)));
    assert_eq!(
        ok(depot.policy_mapping_get(&tenant, &source_key).await),
        Some(second)
    );

    let domain = format!(
        "{}.android.example.test",
        new_id::<TenantId>().as_str().to_lowercase()
    );
    assert_eq!(ok(depot.tenant_find_by_domain(&domain).await), None);
    activate_with_domain(depot, &tenant, &owner, "android-domain-1", Some(&domain)).await;
    let found = some(
        ok(depot.tenant_find_by_domain(&domain).await),
        "tenant by domain",
    );
    assert_eq!(found.id, tenant);
    let domain2 = format!(
        "{}.android.example.test",
        new_id::<TenantId>().as_str().to_lowercase()
    );
    activate_with_domain(depot, &tenant, &owner, "android-domain-2", Some(&domain2)).await;
    assert_eq!(ok(depot.tenant_find_by_domain(&domain).await), None);
    assert!(ok(depot.tenant_find_by_domain(&domain2).await).is_some());
    activate_with_domain(depot, &tenant, &owner, "android-domain-3", None).await;
    assert_eq!(ok(depot.tenant_find_by_domain(&domain2).await), None);
}

pub(crate) async fn test_management_hosts(depot: &Depot) {
    let owner = email("management-host-owner");
    let tenant = create_test_tenant(depot, "Management Hosts").await;
    let domain = format!(
        "{}.management.example.test",
        new_id::<TenantId>().as_str().to_lowercase()
    );
    let management = format!("mdm.{domain}");
    let discovery = format!("{}{domain}", mttx_domain::WINDOWS_DISCOVERY_HOST_PREFIX);
    assert_eq!(ok(depot.tenant_find_by_host(&management).await), None);

    let first = create_deployment(depot, &tenant, &owner, "management-host-1").await;
    let mut hosted = plan(false, Some(domain.as_str()));
    hosted.management_host = Some(management.clone());
    assert!(matches!(
        ok(depot
            .deployment_approve(&tenant, first, &account(&owner), hosted)
            .await),
        DeploymentApprove::Approved(_)
    ));
    let by_management = some(
        ok(depot.tenant_find_by_host(&management).await),
        "tenant by management host",
    );
    assert_eq!(by_management.id, tenant);
    assert_eq!(
        by_management.management_host.as_deref(),
        Some(management.as_str())
    );
    let by_discovery = some(
        ok(depot.tenant_find_by_host(&discovery).await),
        "tenant by Windows discovery host",
    );
    assert_eq!(by_discovery.id, tenant);

    let rival = create_test_tenant(depot, "Management Rival").await;
    let rival_version = create_deployment(depot, &rival, &owner, "management-host-rival").await;
    let mut taken = plan(false, None);
    taken.management_host = Some(management.clone());
    assert_eq!(
        ok(depot
            .deployment_approve(&rival, rival_version, &account(&owner), taken)
            .await),
        DeploymentApprove::DomainTaken
    );
    assert_eq!(
        some(ok(depot.tenant_get(&rival).await), "rival").management_host,
        None
    );

    let second = create_deployment(depot, &tenant, &owner, "management-host-2").await;
    let mut changed = plan(false, Some(domain.as_str()));
    changed.warnings = vec![Issue::warning(
        "management-host-changed",
        "/tenant/management_host",
        "devices enrolled with the old host",
    )];
    match ok(depot
        .deployment_approve(&tenant, second.clone(), &account(&owner), changed.clone())
        .await)
    {
        DeploymentApprove::Warnings(issues) => assert_eq!(issues, changed.warnings),
        other => panic!("unacknowledged warning was not refused: {other:?}"),
    }
    assert_eq!(
        some(ok(depot.tenant_get(&tenant).await), "tenant").management_host,
        Some(management.clone())
    );
    changed.force = true;
    assert!(matches!(
        ok(depot
            .deployment_approve(&tenant, second.clone(), &account(&owner), changed)
            .await),
        DeploymentApprove::Approved(_)
    ));
    assert_eq!(
        some(ok(depot.tenant_get(&tenant).await), "tenant").management_host,
        None
    );
    assert_eq!(ok(depot.tenant_find_by_host(&management).await), None);
    assert_eq!(
        some(
            ok(depot.tenant_find_by_host(&discovery).await),
            "tenant by Windows discovery host after clearing"
        )
        .id,
        tenant
    );
}
