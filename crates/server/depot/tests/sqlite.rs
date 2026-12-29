mod common;

use std::sync::Arc;

use mttx_authz::{
    CallerIdentity, Grant, Identity, Requirement, Tenant as AuthzTenant, TenantsCreate,
    TenantsWrite, testing::mint,
};
use mttx_depot::{Depot, NewTenant};
use mttx_domain::audit::Credential;
use mttx_domain::{Actor, Clock, Email, TenantId, Timestamp};
use std::collections::BTreeMap;

fn default_actor() -> Actor {
    Actor {
        provider: "oidc:https://idp.example.test#sqlite".to_owned(),
        subject: "sqlite".to_owned(),
        email: None,
    }
}

fn grant_as<R: Requirement>(tenant: &TenantId, actor: &Actor) -> Grant<R> {
    mint(
        Identity::new(
            CallerIdentity {
                actor: actor.clone(),
                claims: BTreeMap::new(),
            },
            Credential::Cookie,
            None,
            None,
            None,
        ),
        AuthzTenant { id: tenant.clone() },
    )
}

use common::{genesis, new_id, remove_database, system_clock, temp_database_path};

struct FixedClock(Timestamp);

impl Clock for FixedClock {
    fn now(&self) -> Timestamp {
        self.0
    }
}

#[tokio::test]
async fn time_dependent_operations_use_the_injected_clock() {
    let now = Timestamp::parse("2030-05-06T07:08:09Z").expect("parse timestamp");
    let depot = Depot::connect(
        "sqlite::memory:",
        Arc::new(FixedClock(now)),
        Arc::new(mttx_domain::SystemEntropy),
    )
    .await
    .expect("connect sqlite depot");
    let owner = Email::parse("clock@example.test").expect("parse email");
    let tenant: TenantId = new_id();
    depot
        .tenant_create(
            &grant_as::<TenantsCreate>(
                &tenant.clone(),
                &Actor {
                    provider: "oidc:https://idp.example.test#clock".to_owned(),
                    subject: owner.as_str().to_owned(),
                    email: Some(owner.clone()),
                },
            ),
            NewTenant {
                id: tenant.clone(),
                name: "Clock".to_owned(),
                created_at: now,
                audit_retention_days: 90,
            },
            genesis("clock-genesis"),
        )
        .await
        .expect("create tenant");
    let deleted = depot
        .tenant_delete(&grant_as::<TenantsWrite>(&tenant, &default_actor()), now)
        .await
        .expect("delete tenant")
        .expect("delete tenant")
        .expect("deleted tenant");
    assert_eq!(deleted.deleted_at, Some(now));
    assert_eq!(deleted.restore_by, Some(now.add_days(30)));
}

#[tokio::test]
async fn file_database_uses_wal_and_migrates_indexes() {
    let path = temp_database_path();
    let url = format!("sqlite://{}", path.display());
    let depot = Depot::connect(&url, system_clock(), Arc::new(mttx_domain::SystemEntropy))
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
