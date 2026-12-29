use super::*;
use mttx_domain::audit::{
    AuditActor, AuditData, AuditEvent, AuditFilter, AuditKind, Credential, Outcome, SystemTask,
};

async fn lifecycle(
    depot: &Depot,
    id: &TenantId,
    event: LifecycleEvent,
    at: Timestamp,
) -> Result<Result<Option<mttx_domain::Tenant>, LifecycleError>, mttx_depot::Error> {
    let actor = default_actor();
    match event {
        LifecycleEvent::Delete => {
            depot
                .tenant_delete(&grant_as::<TenantsWrite>(id, &actor), at)
                .await
        }
        LifecycleEvent::Restore => {
            depot
                .tenant_restore(&deleted_grant_as::<TenantsWrite>(id, &actor), at)
                .await
        }
        LifecycleEvent::BeginPurge => {
            depot
                .tenant_purge_begin(&system_grant::<Purge>(id), at)
                .await
        }
        LifecycleEvent::FinishPurge => {
            depot
                .tenant_purge_finish(&system_grant::<Purge>(id), at)
                .await
        }
    }
}

pub(crate) async fn test_tenants(depot: &Depot) {
    let owner = email("tenant-owner");
    let other = email("tenant-other");
    let id = new_id::<TenantId>();
    let tenant = match create_tenant(depot, &id, "Acme", &owner).await {
        TenantCreate::Created(tenant) => tenant,
        TenantCreate::Exists { created_by } => panic!("a fresh id exists, created by {created_by}"),
    };
    assert_eq!(tenant.id, id);
    assert_eq!(tenant.name, "Acme");
    assert_eq!(tenant.active_deployment, Some(genesis_id(&id)));
    assert_eq!(tenant.domain, None);
    assert_eq!(tenant.deleted_at, None);
    assert_eq!(ok(depot.tenant_get(&id).await), Some(tenant.clone()));

    match create_tenant(depot, &id, "Acme again", &owner).await {
        TenantCreate::Exists { created_by } => assert_eq!(created_by, actor_for(owner.clone())),
        TenantCreate::Created(_) => panic!("the same id was created twice"),
    }
    match create_tenant(depot, &id, "Intruder", &other).await {
        TenantCreate::Exists { created_by } => assert_eq!(created_by, actor_for(owner.clone())),
        TenantCreate::Created(_) => panic!("another requester took the id"),
    }
    assert_eq!(
        ok(depot.tenant_get(&id).await).map(|tenant| tenant.name),
        Some("Acme".to_owned())
    );

    let genesis = some(
        ok(depot
            .deployment_get(
                &grant_as::<DeploymentsRead>(&id, &default_actor()),
                &genesis_id(&id),
            )
            .await),
        "genesis deployment",
    );
    assert_eq!(genesis.deployment.state, DeploymentState::Active);
    assert_eq!(genesis.deployment.base, None);
    assert_eq!(genesis.deployment.created_by, actor_for(owner.clone()));
    assert_eq!(genesis.deployment.activations.len(), 1);
    assert_eq!(genesis.deployment.activations[0].seq, 1);
    assert_eq!(genesis.deployment.activations[0].actor, actor_for(owner));
}

pub(crate) async fn test_tenant_list(depot: &Depot) {
    let owner = email("list-owner");
    let id = new_id::<TenantId>();
    create_tenant(depot, &id, "Listed", &owner).await;
    let listed = ok(depot.tenant_list(false).await);
    assert!(listed.iter().any(|tenant| tenant.id == id));
    assert!(
        ok(depot
            .tenant_delete(&grant_as::<TenantsWrite>(&id, &default_actor()), test_now())
            .await)
        .is_ok()
    );
    let listed = ok(depot.tenant_list(false).await);
    assert!(!listed.iter().any(|tenant| tenant.id == id));
    let listed = ok(depot.tenant_list(true).await);
    assert!(
        listed
            .iter()
            .any(|tenant| tenant.id == id && tenant.deleted_at.is_some())
    );
}

pub(crate) async fn test_tenant_lifecycle(depot: &Depot) {
    let owner = email("lifecycle-owner");
    let id = new_id::<TenantId>();
    create_tenant(depot, &id, "Lifecycle", &owner).await;
    let now = test_now();
    let late = now.add_days(31);

    let deleted = ok(depot
        .tenant_delete(&grant_as::<TenantsWrite>(&id, &default_actor()), now)
        .await);
    let deleted = some(ok(deleted), "deleted tenant");
    let deleted_at = some(deleted.deleted_at, "deleted_at");
    assert_eq!(deleted.restore_by, Some(deleted_at.add_days(30)));
    assert_eq!(ok(depot.tenant_get(&id).await), None);
    assert_eq!(
        ok(depot.tenant_record(&id).await).map(|record| record.tenant),
        Some(deleted.clone())
    );

    let steps = [
        (LifecycleEvent::Delete, now, Err(LifecycleError::NotFound)),
        (LifecycleEvent::Restore, now, Ok(true)),
        (
            LifecycleEvent::Restore,
            now,
            Err(LifecycleError::NotDeleted),
        ),
        (
            LifecycleEvent::BeginPurge,
            now,
            Err(LifecycleError::NotDeleted),
        ),
        (LifecycleEvent::Delete, now, Ok(true)),
        (LifecycleEvent::BeginPurge, now, Err(LifecycleError::NotDue)),
        (
            LifecycleEvent::FinishPurge,
            now,
            Err(LifecycleError::NotDue),
        ),
        (LifecycleEvent::Restore, late, Err(LifecycleError::Expired)),
        (LifecycleEvent::BeginPurge, late, Ok(true)),
        (LifecycleEvent::Restore, late, Err(LifecycleError::Expired)),
        (LifecycleEvent::FinishPurge, late, Ok(false)),
        (
            LifecycleEvent::FinishPurge,
            late,
            Err(LifecycleError::NotFound),
        ),
        (LifecycleEvent::Restore, late, Err(LifecycleError::NotFound)),
    ];
    for (event, at, expected) in steps {
        let outcome =
            ok(lifecycle(depot, &id, event.clone(), at).await).map(|tenant| tenant.is_some());
        assert_eq!(outcome, expected, "{event:?} at {at:?}");
    }
    assert_eq!(ok(depot.tenant_record(&id).await), None);
}

pub(crate) async fn test_tenant_services_allowance(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Services Allowance").await;
    assert_eq!(
        ok(depot.tenant_record(&tenant).await).and_then(|record| record.services_allowance),
        None
    );
    let allowance = r#"{"allowed_devices":5,"free_devices":5,"valid_until":10}"#;
    assert!(ok(depot
        .tenant_services_allowance_set(&system_grant::<AllowanceRefresh>(&tenant), allowance)
        .await));
    assert_eq!(
        ok(depot.tenant_record(&tenant).await)
            .and_then(|record| record.services_allowance)
            .as_deref(),
        Some(allowance)
    );
    let missing = new_id::<TenantId>();
    assert!(!ok(depot
        .tenant_services_allowance_set(&system_grant::<AllowanceRefresh>(&missing), "{}")
        .await));
    assert_eq!(ok(depot.tenant_record(&missing).await), None);
}

pub(crate) async fn test_server_key_state(depot: &Depot) {
    let key = format!("services/server_key-{}", new_id::<TenantId>());
    assert_eq!(
        ok(depot.pki_state_insert_if_absent(&key, "first").await),
        "first"
    );
    assert_eq!(
        ok(depot.pki_state_insert_if_absent(&key, "second").await),
        "first"
    );
    assert_eq!(
        ok(depot.pki_state_get(&key).await),
        Some("first".to_owned())
    );
}

fn tenant_events(events: Vec<AuditEvent>) -> Vec<AuditEvent> {
    events
        .into_iter()
        .filter(|event| event.data.kind().as_str().starts_with("tenant."))
        .collect()
}

fn kinds_of(events: &[AuditEvent]) -> Vec<AuditKind> {
    let mut kinds: Vec<AuditKind> = events.iter().map(|event| event.data.kind()).collect();
    kinds.sort();
    kinds
}

pub(crate) async fn test_tenant_audit_events(depot: &Depot) {
    let owner = email("tenant-audit-owner");
    let actor = actor_for(owner.clone());
    let id = new_id::<TenantId>();
    let created = ok(depot
        .tenant_create(
            &grant_as::<TenantsCreate>(&id, &actor),
            NewTenant {
                id: id.clone(),
                name: "Audited".to_owned(),
                created_at: test_now(),
                audit_retention_days: 30,
            },
            genesis(&format!("config-tenant-audit-{id}")),
        )
        .await);
    assert!(matches!(created, TenantCreate::Created(_)));
    let (retention,): (i64,) =
        mttx_sql::query("SELECT audit_retention_days FROM tenants WHERE id = ?")
            .bind(&id)
            .fetch_one(depot.pool())
            .await
            .expect("read retention");
    assert_eq!(retention, 30);

    let again = ok(depot
        .tenant_create(
            &grant_as::<TenantsCreate>(&id, &actor),
            NewTenant {
                id: id.clone(),
                name: "Audited again".to_owned(),
                created_at: test_now(),
                audit_retention_days: 30,
            },
            genesis(&format!("config-tenant-audit-{id}")),
        )
        .await);
    assert!(matches!(again, TenantCreate::Exists { .. }));

    let allowance = r#"{"allowed_devices":5,"free_devices":5,"valid_until":10}"#;
    let set = |value: &'static str| {
        let depot = depot.clone();
        let id = id.clone();
        async move {
            ok(depot
                .tenant_services_allowance_set(&system_grant::<AllowanceRefresh>(&id), value)
                .await)
        }
    };
    assert!(set(allowance).await);
    assert!(set(allowance).await);
    assert!(set(r#"{"allowed_devices":6}"#).await);

    let now = test_now();
    assert!(
        ok(depot
            .tenant_restore(&deleted_grant_as::<TenantsWrite>(&id, &actor), now)
            .await)
        .is_err()
    );
    assert!(
        ok(depot
            .tenant_delete(&grant_as::<TenantsWrite>(&id, &actor), now)
            .await)
        .is_ok()
    );
    assert!(
        ok(depot
            .tenant_delete(&grant_as::<TenantsWrite>(&id, &actor), now)
            .await)
        .is_err()
    );
    assert!(
        ok(depot
            .tenant_restore(&deleted_grant_as::<TenantsWrite>(&id, &actor), now)
            .await)
        .is_ok()
    );

    let events = tenant_events(ok(depot.audit_list(&id, &AuditFilter::All, None, 500).await).items);
    let mut expected = vec![
        AuditKind::TenantCreated,
        AuditKind::TenantAllowanceChanged,
        AuditKind::TenantAllowanceChanged,
        AuditKind::TenantDeleted,
        AuditKind::TenantRestored,
    ];
    expected.sort();
    assert_eq!(kinds_of(&events), expected);
    for event in &events {
        assert_eq!(event.tenant, id);
        let expected_actor = match &event.data {
            AuditData::TenantAllowanceChanged { .. } => AuditActor::System {
                task: SystemTask::AllowanceRefresh,
            },
            _ => AuditActor::identity(&actor, Credential::Cookie, None),
        };
        assert_eq!(event.actor, expected_actor);
        assert_eq!(event.outcome, Outcome::Success);
    }
    let changes: Vec<&AuditData> = events
        .iter()
        .map(|event| &event.data)
        .filter(|data| matches!(data, AuditData::TenantAllowanceChanged { .. }))
        .collect();
    assert!(changes.contains(&&AuditData::TenantAllowanceChanged {
        before: None,
        after: Some(allowance.to_owned()),
    }));
    assert!(changes.contains(&&AuditData::TenantAllowanceChanged {
        before: Some(allowance.to_owned()),
        after: Some(r#"{"allowed_devices":6}"#.to_owned()),
    }));
    assert!(events.iter().any(|event| event.data
        == AuditData::TenantCreated {
            name: "Audited".to_owned(),
        }));

    let missing = new_id::<TenantId>();
    assert!(!ok(depot
        .tenant_services_allowance_set(&system_grant::<AllowanceRefresh>(&missing), "{}")
        .await));
    assert!(
        ok(depot
            .audit_list(&missing, &AuditFilter::All, None, 500)
            .await)
        .items
        .is_empty()
    );
}
