//! Shared conformance suite for every `Depot` backend.
//!
#![allow(
    clippy::disallowed_methods,
    reason = "test code reads the test database URL from the environment"
)]

//! SQLite runs this in memory and MySQL runs it when `MATTRAX_TEST_MYSQL_URL`
//! is configured. Each case creates fresh unique identifiers so the suite can
//! be run repeatedly against the same database.

macro_rules! expect {
    ($e:expr, $p:pat => $v:expr) => {
        match ok($e.await) {
            $p => $v,
            other => panic!("unexpected outcome: {other:?}"),
        }
    };
}

mod actions;
mod apple;
mod audit;
mod collation;
#[path = "../common/mod.rs"]
mod common;
mod concurrency;
mod deployments;
mod devices;
mod drafts;
mod ephemeral;
mod fail_closed;
mod secrets;
mod tenants;

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use mttx_sql::Dialect;

use actions::*;
use apple::*;
use common::{deployment_of, genesis, new_id};
use deployments::*;
use devices::*;
use ephemeral::*;
use mttx_authz::{
    AllowanceRefresh, CallerIdentity, DeletedTenant, DeploymentsApprove, DeploymentsRead,
    DeploymentsWrite, DeviceProtocol, DevicesManage, Grant, Identity, Purge, Requirement,
    SecretsRead, SecretsWrite, Server, Sweep, System, SystemCapability, Tenant, TenantsCreate,
    TenantsWrite, testing::mint,
};
use mttx_domain::audit::{CheckinMessage, Credential};
use secrets::*;
use tenants::*;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use android_dm_declarations::{
    Declaration, DeclarationId, DeclarationState, DeclarationStatus, Manifest, PolicyId,
};
use android_dm_policy::{DeviceFacts, ManagementMode};
use android_dm_protocol::{Command, CommandAck, CommandId, CommandOutcome, DeviceId, WakeReason};
use mttx_domain::{
    Actor, Clock, Deployment, DeploymentId, DeploymentState, Email, Envelope, Identifier, Issue,
    SecretName, SecretRef, SecretVersion, Sha256, SystemClock, SystemEntropy, TenantId, Timestamp,
};

use mttx_depot::android::DeviceWake;
use mttx_depot::apple::{
    ApnsCertificate, ApnsImportSource, ApnsState, AppleAuthenticateInput, AppleAuthenticateOutcome,
    AppleCertificateBinding, AppleTokenUpdateInput, NewAppleApnsRequest, NewAppleCa,
    NewAppleIssuedCertificate, NewAppleUserChannel,
};
use mttx_depot::machines::device::Event as DeviceEvent;
use mttx_depot::{
    ActivationPlan, AppleFacts, AppleStatus, CommandState, DeploymentApprove, DeploymentCreate,
    Depot, Device, DeviceActionCancelOutcome, DeviceActionCreateOutcome, DeviceActionCursor,
    DeviceActionListFilter, DeviceChange, DeviceDeleteOutcome, DeviceEnrollOutcome,
    DeviceListFilter, DevicePlatform, DeviceState, DeviceSyncUpdate, EnrolledUser, Expect,
    NewDeployment, NewDeviceEnrollment, NewTenant, Page, Resume, SecretRejection, TenantCreate,
};
use mttx_domain::{CertificateId, CommandKind, DeviceActionKind, EnrollmentSessionId};

use mttx_depot::machines::tenant::{Error as LifecycleError, Event as LifecycleEvent};

fn test_now() -> Timestamp {
    SystemClock.now()
}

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
    let unique = new_id::<TenantId>();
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

/// A grant for `actor` in `tenant`, minted without a check. The depot checks nothing itself, so a
/// The grant a system purge runs under, for tests of the purge methods.
fn purge_grant() -> Grant<Purge, Server, System> {
    mint(
        System {
            task: mttx_domain::audit::SystemTask::Purge,
        },
        Server,
    )
}

/// The grant the sweep runs under, for tests of the Android cleanup.
fn sweep_grant() -> Grant<Sweep, Server, System> {
    mint(
        System {
            task: mttx_domain::audit::SystemTask::Sweep,
        },
        Server,
    )
}

/// test needs a grant of the right shape, not a proof that the actor holds the permission.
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
        Tenant { id: tenant.clone() },
    )
}

fn default_actor() -> Actor {
    actor_for(email("depot-test"))
}

fn deleted_grant_as<R: Requirement>(tenant: &TenantId, actor: &Actor) -> Grant<R, DeletedTenant> {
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
        DeletedTenant { id: tenant.clone() },
    )
}

fn system_grant<C: SystemCapability>(tenant: &TenantId) -> Grant<C, Tenant, System> {
    mint(System { task: C::TASK }, Tenant { id: tenant.clone() })
}

fn sha(tag: &str) -> Sha256 {
    Sha256::from_bytes(tag.as_bytes())
}

/// The identifier `deployment_of(sha(tag))` gives.
pub fn deployment_id_of(tag: &str) -> DeploymentId {
    DeploymentId::from_label(Sha256::from_bytes(tag.as_bytes()).as_hex())
}

/// The identifier of a tenant's genesis deployment.
pub fn genesis_id(tenant: &TenantId) -> DeploymentId {
    deployment_id_of(&format!("config-genesis-{tenant}"))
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
    actor_for(email.clone())
}

pub(crate) fn actor_for(email: Email) -> Actor {
    Actor {
        provider: "oidc:https://idp.example.test#depot".to_owned(),
        subject: email.as_str().to_owned(),
        email: Some(email),
    }
}

/// Run every backend-independent depot test against `depot`.
pub async fn run(depot: &Depot) {
    ok(depot.health().await);

    boxed(depot, collation::run).await;
    boxed(depot, test_tenants).await;
    boxed(depot, test_tenant_list).await;
    boxed(depot, test_tenant_lifecycle).await;
    boxed(depot, test_tenant_audit_events).await;
    boxed(depot, test_deployment_audit_events).await;
    boxed(depot, test_domain_and_file_audit_events).await;
    boxed(depot, test_deployments).await;
    boxed(depot, drafts::test_drafts).await;
    boxed(depot, test_secret_versions_are_never_reused).await;
    boxed(depot, test_secret_detail).await;
    boxed(depot, test_secret_mutations_record_audit_events).await;
    boxed(depot, test_android_policies_and_domains).await;
    boxed(depot, test_management_hosts).await;
    boxed(depot, test_android_device_enrollment).await;
    boxed(depot, test_android_device_audit).await;
    boxed(depot, test_android_cleanup_audit).await;
    boxed(depot, test_android_devices).await;
    boxed(depot, test_device_actions).await;
    boxed(depot, test_device_action_pages).await;
    boxed(depot, test_device_delete).await;
    boxed(depot, test_device_admin_mutations_record_audit_events).await;
    boxed(depot, test_android_pki_state).await;
    boxed(depot, test_android_wake_sequence).await;
    boxed(depot, test_android_deployment_wakes).await;
    boxed(depot, test_apple).await;
    boxed(depot, test_server_key_state).await;
    boxed(depot, test_ephemeral_values).await;
    boxed(depot, audit::run).await;
    boxed(depot, fail_closed::audit_writes_fail_closed).await;
    boxed(depot, concurrency::run).await;
}

/// Builds a step's future on the heap, so each step's state never sits in the caller's stack frame.
pub(crate) fn boxed<'a, F, Fut>(depot: &'a Depot, step: F) -> Pin<Box<dyn Future<Output = ()> + 'a>>
where
    F: FnOnce(&'a Depot) -> Fut,
    Fut: Future<Output = ()> + 'a,
{
    Box::pin(step(depot))
}

/// Creates a tenant the way the API does: genesis activated.
pub(crate) async fn create_tenant(
    depot: &Depot,
    id: &TenantId,
    name: &str,
    owner: &Email,
) -> TenantCreate {
    ok(depot
        .tenant_create(
            &grant_as::<TenantsCreate>(&id.clone(), &actor_for(owner.clone())),
            NewTenant {
                id: id.clone(),
                name: name.to_owned(),
                created_at: test_now(),
                audit_retention_days: 90,
            },
            genesis(&format!("config-genesis-{id}")),
        )
        .await)
}

pub(crate) async fn create_test_tenant(depot: &Depot, name: &str) -> TenantId {
    let owner = email("android-owner");
    let id = new_id::<TenantId>();
    create_tenant(depot, &id, name, &owner).await;
    id
}

pub(crate) fn declaration_id(tag: &str) -> DeclarationId {
    match DeclarationId::new(format!("{tag}-{}", new_id::<TenantId>())) {
        Ok(id) => id,
        Err(error) => panic!("invalid test declaration id: {error}"),
    }
}

fn plan(force: bool, domain: Option<&str>) -> ActivationPlan {
    ActivationPlan {
        force,
        domain: domain.map(str::to_owned),
        management_host: None,
        warnings: Vec::new(),
        audit_retention_days: 90,
        verified_domain: false,
    }
}

#[tokio::test]
async fn sqlite_memory() {
    let depot = Depot::connect(
        "sqlite::memory:",
        common::system_clock(),
        Arc::new(SystemEntropy),
    )
    .await
    .expect("connect sqlite depot");
    run(&depot).await;
    purge_leaves_no_tenant_rows(&depot).await;
}

#[tokio::test]
async fn sqlite_memory_same_thread() {
    let depot = Depot::connect_sqlite_same_thread(
        "sqlite::memory:",
        common::system_clock(),
        Arc::new(SystemEntropy),
    )
    .await
    .expect("connect same-thread sqlite depot");
    run(&depot).await;
    purge_leaves_no_tenant_rows(&depot).await;
}

#[tokio::test]
async fn sqlite_file() {
    let path = common::temp_database_path();
    let depot = Depot::connect(
        &format!("sqlite://{}", path.display()),
        common::system_clock(),
        Arc::new(SystemEntropy),
    )
    .await
    .expect("connect file sqlite depot");
    run(&depot).await;
    drop(depot);
    common::remove_database(&path);
}

#[tokio::test]
async fn mysql() {
    let Ok(url) = std::env::var("MATTRAX_TEST_MYSQL_URL") else {
        return;
    };
    let (url, database) = fresh_database(&url).await;
    let depot = Depot::connect(&url, Arc::new(SystemClock), Arc::new(SystemEntropy))
        .await
        .expect("connect mysql depot");
    run(&depot).await;
    purge_leaves_no_tenant_rows(&depot).await;
    drop_database(&depot, &database).await;
}

/// Purging every tenant the suite created must leave no row behind in any
/// table keyed by tenant, including tables added after the purge list.
async fn purge_leaves_no_tenant_rows(depot: &Depot) {
    let tenants: Vec<(String,)> = mttx_sql::query("SELECT id FROM tenants")
        .fetch_all(depot.pool())
        .await
        .expect("list tenants");
    assert!(!tenants.is_empty());
    for (id,) in tenants {
        let id = TenantId::parse(&id).expect("tenant id");
        let now = test_now();
        if depot.tenant_get(&id).await.expect("read tenant").is_some() {
            depot
                .tenant_delete(&grant_as::<TenantsWrite>(&id, &default_actor()), now)
                .await
                .expect("delete tenant")
                .expect("delete tenant");
        }
        let later = now.add_days(31);
        depot
            .tenant_purge_begin(&system_grant::<Purge>(&id), later)
            .await
            .expect("begin purge")
            .expect("begin purge");
        assert_eq!(
            depot
                .tenant_purge_finish(&system_grant::<Purge>(&id), later)
                .await
                .expect("purge tenant"),
            Ok(None)
        );
    }
    let dialect = depot.pool().dialect();
    let tables: Vec<(String,)> = match dialect {
        Dialect::Mysql => mttx_sql::query(
            "SELECT CAST(table_name AS CHAR) FROM information_schema.columns
             WHERE table_schema = DATABASE() AND column_name = 'tenant_id'",
        ),
        Dialect::Sqlite => mttx_sql::query(
            "SELECT m.name FROM sqlite_master m
             JOIN pragma_table_info(m.name) c
             WHERE m.type = 'table' AND c.name = 'tenant_id'",
        ),
    }
    .fetch_all(depot.pool())
    .await
    .expect("list tenant tables");
    assert!(tables.len() >= 11, "found only {tables:?}");
    for (table,) in tables {
        let sql = match dialect {
            Dialect::Mysql => format!("SELECT COUNT(*) FROM `{table}`"),
            Dialect::Sqlite => format!("SELECT COUNT(*) FROM \"{table}\""),
        };
        let (rows,): (i64,) = mttx_sql::query(sql)
            .fetch_one(depot.pool())
            .await
            .expect("count rows");
        assert_eq!(rows, 0, "purge left rows in {table}");
    }
}

/// Create an empty database next to the one in `url`, so every run starts
/// from a fresh migration and fixed ids in the suite never collide.
async fn fresh_database(url: &str) -> (String, String) {
    let database = format!("mttx_test_{}", new_id::<TenantId>().as_str().to_lowercase());
    let pool = mttx_sql::mysql::MysqlPool::connect(url, 1, 0)
        .await
        .expect("connect mysql server");
    mttx_sql::query(format!("CREATE DATABASE `{database}`"))
        .execute(&pool)
        .await
        .expect("create test database");
    pool.close().await.expect("close mysql server pool");
    let (base, query) = url
        .split_once('?')
        .map_or((url, None), |(b, q)| (b, Some(q)));
    let server = base.rsplit_once('/').map_or(base, |(server, _)| server);
    let url = match query {
        Some(query) => format!("{server}/{database}?{query}"),
        None => format!("{server}/{database}"),
    };
    (url, database)
}

async fn drop_database(depot: &Depot, database: &str) {
    mttx_sql::query(format!("DROP DATABASE `{database}`"))
        .execute(depot.pool())
        .await
        .expect("drop test database");
}
