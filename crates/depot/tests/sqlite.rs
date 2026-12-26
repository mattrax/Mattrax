mod common;

use std::sync::Arc;

use mttx_depot::{Depot, NewDeployment, NewTenant, TenantDelete};
use mttx_domain::{Actor, Clock, Email, Sha256, TenantId, Timestamp};

use common::{new_id, remove_database, system_clock, temp_database_path};

struct FixedClock(Timestamp);

impl Clock for FixedClock {
    fn now(&self) -> Timestamp {
        self.0
    }
}

fn genesis_for_test() -> NewDeployment {
    NewDeployment {
        config: Sha256::from_bytes(b"clock-genesis"),
        message: None,
        secrets: Vec::new(),
        files: Vec::new(),
        warnings: Vec::new(),
        android_manifest: None,
        apple_bundle: None,
        policies: Vec::new(),
    }
}

#[tokio::test]
async fn time_dependent_operations_use_the_injected_clock() {
    let now = Timestamp::parse("2030-05-06T07:08:09Z").expect("parse timestamp");
    let depot = Depot::connect("sqlite::memory:", Arc::new(FixedClock(now)))
        .await
        .expect("connect sqlite depot");
    let owner = Email::parse("clock@example.test").expect("parse email");
    let tenant: TenantId = new_id();
    depot
        .tenant_create(
            NewTenant {
                id: tenant.clone(),
                name: "Clock".to_owned(),
                created_at: now,
            },
            genesis_for_test(),
            &Actor {
                provider: "oidc:https://idp.example.test#clock".to_owned(),
                subject: owner.as_str().to_owned(),
                email: Some(owner.clone()),
            },
            &[],
        )
        .await
        .expect("create tenant");
    let deleted = depot.tenant_delete(&tenant).await.expect("delete tenant");
    match deleted {
        TenantDelete::Deleted(tenant) => {
            assert_eq!(tenant.deleted_at, Some(now));
            assert_eq!(tenant.restore_by, Some(now.add_days(30)));
        }
        other => panic!("unexpected tenant delete outcome: {other:?}"),
    }
}

#[tokio::test]
async fn file_database_uses_wal_and_migrates_indexes() {
    let path = temp_database_path();
    let url = format!("sqlite://{}", path.display());
    let depot = Depot::connect(&url, system_clock())
        .await
        .expect("connect file sqlite depot");
    let (journal_mode,): (String,) = mttx_sql::query("PRAGMA journal_mode")
        .fetch_one(depot.pool())
        .await
        .expect("read journal_mode");
    assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
    let (synchronous,): (i64,) = mttx_sql::query("PRAGMA synchronous")
        .fetch_one(depot.pool())
        .await
        .expect("read synchronous");
    assert_eq!(synchronous, 1);
    let index: Option<(String,)> = mttx_sql::query(
        "SELECT name FROM sqlite_master
         WHERE type = 'index' AND name = 'devices_state'",
    )
    .fetch_optional(depot.pool())
    .await
    .expect("read schema");
    assert!(index.is_some());
    drop(depot);
    remove_database(&path);
}
