//! A change whose audit event can't be written doesn't happen: the write fails, and what it would have
//! changed is the same afterwards. Each backend refuses audit inserts with a trigger, then the same
//! change is retried once the trigger is gone.

use super::*;
use mttx_depot::android::DeviceSyncUpdate;
use mttx_domain::CommandId;

const REFUSAL: &str = "refuse_audit";

async fn refuse_audit_writes(depot: &Depot) {
    let sql = match depot.kind() {
        "mysql" => format!(
            "CREATE TRIGGER {REFUSAL} BEFORE INSERT ON audit_events FOR EACH ROW \
             SIGNAL SQLSTATE '45000' SET MESSAGE_TEXT = 'audit log unavailable'"
        ),
        _ => format!(
            "CREATE TRIGGER {REFUSAL} BEFORE INSERT ON audit_events \
             BEGIN SELECT RAISE(ABORT, 'audit log unavailable'); END"
        ),
    };
    mttx_sql::raw_sql(&sql)
        .execute(depot.pool())
        .await
        .expect("install the audit refusal");
}

async fn accept_audit_writes(depot: &Depot) {
    mttx_sql::raw_sql(&format!("DROP TRIGGER {REFUSAL}"))
        .execute(depot.pool())
        .await
        .expect("remove the audit refusal");
}

pub(crate) async fn audit_writes_fail_closed(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Fail Closed").await;
    let actor = actor_for(email("fail-closed-actor"));
    let device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let pending = expect!(depot
        .deployment_create(
            &grant_as::<DeploymentsWrite>(&tenant, &actor),
            deployment_of(sha("fail-closed")),
        ), DeploymentCreate::Created(deployment) => deployment);

    let writer = grant_as::<SecretsWrite>(&tenant, &actor);
    let reader = grant_as::<SecretsRead>(&tenant, &actor);
    let deployments = grant_as::<DeploymentsRead>(&tenant, &actor);
    let name = secret("fail-closed");
    let deployment_before = ok(depot.deployment_get(&deployments, &pending.id).await);
    let device_before = ok(depot.device_get(&tenant, &device.id).await);
    assert_eq!(ok(depot.secret_detail(&reader, &name).await), None);

    refuse_audit_writes(depot).await;

    assert!(
        depot
            .secret_create(&writer, &name, &envelope("ciphertext-refused"))
            .await
            .is_err()
    );
    assert_eq!(ok(depot.secret_detail(&reader, &name).await), None);

    assert!(
        depot
            .deployment_approve(
                &grant_as::<DeploymentsApprove>(&tenant, &actor),
                pending.id.clone(),
                plan(false, None),
            )
            .await
            .is_err()
    );
    assert_eq!(
        ok(depot.deployment_get(&deployments, &pending.id).await),
        deployment_before
    );

    assert!(
        request_action(
            depot,
            &tenant,
            &device.id,
            "act-refused",
            "sync",
            test_now(),
            &actor
        )
        .await
        .is_err()
    );
    assert_eq!(
        ok(depot
            .device_action_get(
                &bound_read(depot, &tenant, &device.id).await,
                &CommandId::from_label("act-refused"),
            )
            .await),
        None
    );

    let sync = DeviceSyncUpdate {
        manifest_token: None,
        status_token: None,
        statuses: None,
        facts: DeviceFacts::default(),
        command_acks: Vec::new(),
        last_error: None,
        now: test_now().add_seconds(5),
    };
    assert!(
        depot
            .device_sync(&protocol_grant(&tenant, &device.id), sync)
            .await
            .is_err()
    );
    assert_eq!(
        ok(depot.device_get(&tenant, &device.id).await),
        device_before
    );

    accept_audit_writes(depot).await;
    assert!(
        depot
            .secret_create(&writer, &name, &envelope("ciphertext-accepted"))
            .await
            .is_ok()
    );
    assert!(ok(depot.secret_detail(&reader, &name).await).is_some());
}
