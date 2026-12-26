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

mod auth;
#[path = "../common/mod.rs"]
mod common;
mod concurrency;

use std::sync::Arc;

use mttx_sql::Dialect;

use common::new_id;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use android_dm_declarations::{
    Declaration, DeclarationId, DeclarationRef, DeclarationState, DeclarationStatus, Manifest,
    PolicyId,
};
use android_dm_policy::{DeviceFacts, ManagementMode};
use android_dm_protocol::{Command, CommandAck, CommandId, CommandOutcome, DeviceId, WakeReason};
use mttx_domain::{
    Actor, Clock, Deployment, DeploymentState, DeploymentVersion, Email, Envelope, Identifier,
    Issue, SecretName, SecretRef, SessionId, Sha256, SystemClock, SystemEntropy, TenantId,
    Timestamp,
};

use mttx_depot::android::{EnrolledUser, StoredDevice};
use mttx_depot::apple::{
    ApnsCertificate, ApnsImportSource, ApnsState, AppleAuthenticateInput, AppleAuthenticateOutcome,
    AppleCertificateBinding, AppleDeviceRecord, AppleDeviceState, AppleDeviceStateUpdate,
    AppleTokenUpdateInput, NewAppleApnsRequest, NewAppleCa, NewAppleCommand,
    NewAppleIssuedCertificate, NewAppleUserChannel,
};
use mttx_depot::{
    ActivationPlan, CommandState, DeploymentApprove, DeploymentCreate, Depot,
    DeviceActionCancelOutcome, DeviceActionCreateOutcome, DeviceActionCursor,
    DeviceActionListFilter, DeviceDeleteOutcome, DeviceEnrollOutcome, DeviceListFilter,
    DevicePlatform, DeviceRecord, DeviceState, DeviceSyncUpdate, NewDeployment, NewDeviceAction,
    NewDeviceEnrollment, NewSession, NewTenant, Page, SecretRejection, TenantCreate,
};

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

    test_tenants(depot).await;
    test_tenant_list_active(depot).await;
    test_tenant_lifecycle(depot).await;
    test_deployments(depot).await;
    test_secret_versions_are_never_reused(depot).await;
    test_secret_detail(depot).await;
    test_android_policies_and_domains(depot).await;
    test_android_device_enrollment(depot).await;
    test_android_devices(depot).await;
    test_device_actions(depot).await;
    test_device_action_pages(depot).await;
    test_device_delete(depot).await;
    test_android_pki_state(depot).await;
    test_android_wake_rows(depot).await;
    test_android_cleanup(depot).await;
    test_android_deployment_wakes(depot).await;
    test_apple(depot).await;
    test_server_key_state(depot).await;
    test_ephemeral_values(depot).await;
    auth::run(depot).await;
    concurrency::run(depot).await;
}

/// A genesis configuration for a test tenant, tagged so its hash is unique.
fn genesis(tag: &str) -> NewDeployment {
    NewDeployment {
        config: sha(tag),
        message: Some("genesis".to_owned()),
        secrets: Vec::new(),
        android_manifest: None,
        warnings: Vec::new(),
    }
}

/// Creates a tenant the way the API does: genesis activated, with its access index.
pub(crate) async fn create_tenant(
    depot: &Depot,
    id: &TenantId,
    name: &str,
    owner: &Email,
    grants: &[[u8; 32]],
) -> TenantCreate {
    ok(depot
        .tenant_create(
            NewTenant {
                id: id.clone(),
                name: name.to_owned(),
                created_at: test_now(),
            },
            genesis(&format!("config-genesis-{id}")),
            &actor_for(owner.clone()),
            grants,
        )
        .await)
}

fn plan(force: bool, grants: Vec<[u8; 32]>, domain: Option<&str>) -> ActivationPlan {
    ActivationPlan {
        force,
        grants,
        domain: domain.map(str::to_owned),
    }
}

async fn test_tenants(depot: &Depot) {
    let owner = email("tenant-owner");
    let other = email("tenant-other");
    let id = new_id::<TenantId>();
    let grant_hash = unique_bytes();
    let tenant = match create_tenant(depot, &id, "Acme", &owner, &[grant_hash]).await {
        TenantCreate::Created(tenant) => tenant,
        TenantCreate::Exists { created_by } => panic!("a fresh id exists, created by {created_by}"),
    };
    assert_eq!(tenant.id, id);
    assert_eq!(tenant.name, "Acme");
    assert_eq!(tenant.active_deployment, Some(version(1)));
    assert_eq!(tenant.domain, None);
    assert_eq!(tenant.deleted_at, None);
    assert_eq!(ok(depot.tenant_get(&id).await), Some(tenant.clone()));
    assert!(ok(depot.tenant_grants_lookup(&[grant_hash]).await).contains(&id));

    match create_tenant(depot, &id, "Acme again", &owner, &[]).await {
        TenantCreate::Exists { created_by } => assert_eq!(created_by, actor_for(owner.clone())),
        TenantCreate::Created(_) => panic!("the same id was created twice"),
    }
    match create_tenant(depot, &id, "Intruder", &other, &[]).await {
        TenantCreate::Exists { created_by } => assert_eq!(created_by, actor_for(owner.clone())),
        TenantCreate::Created(_) => panic!("another requester took the id"),
    }
    assert_eq!(
        ok(depot.tenant_get(&id).await).map(|tenant| tenant.name),
        Some("Acme".to_owned())
    );

    let genesis = some(
        ok(depot.deployment_get(&id, version(1)).await),
        "genesis deployment",
    );
    assert_eq!(genesis.deployment.state, DeploymentState::Active);
    assert_eq!(genesis.deployment.base, None);
    assert_eq!(genesis.deployment.created_by, actor_for(owner.clone()));
    assert_eq!(genesis.deployment.activations.len(), 1);
    assert_eq!(genesis.deployment.activations[0].seq, 1);
    assert_eq!(genesis.deployment.activations[0].actor, actor_for(owner));
}

async fn test_tenant_list_active(depot: &Depot) {
    let owner = email("active-list-owner");
    let id = new_id::<TenantId>();
    create_tenant(depot, &id, "Active List", &owner, &[]).await;
    let listed = ok(depot.tenant_list_active().await);
    assert!(listed.iter().any(|tenant| tenant.id == id));
    assert!(
        ok(depot
            .tenant_transition(&id, LifecycleEvent::Delete, test_now())
            .await)
        .is_ok()
    );
    let listed = ok(depot.tenant_list_active().await);
    assert!(!listed.iter().any(|tenant| tenant.id == id));
}

async fn test_tenant_lifecycle(depot: &Depot) {
    let owner = email("lifecycle-owner");
    let id = new_id::<TenantId>();
    create_tenant(depot, &id, "Lifecycle", &owner, &[]).await;
    let now = test_now();
    let late = now.add_days(31);

    let deleted = ok(depot
        .tenant_transition(&id, LifecycleEvent::Delete, now)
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
        let outcome = ok(depot.tenant_transition(&id, event.clone(), at).await)
            .map(|tenant| tenant.is_some());
        assert_eq!(outcome, expected, "{event:?} at {at:?}");
    }
    assert_eq!(ok(depot.tenant_record(&id).await), None);
}

async fn test_deployments(depot: &Depot) {
    let owner = email("deploy-owner");
    let other = email("deploy-other");
    let tenant_id = new_id::<TenantId>();
    let genesis_grant = unique_bytes();
    create_tenant(depot, &tenant_id, "Deployments", &owner, &[genesis_grant]).await;
    let actor_owner = actor_for(owner.clone());
    let actor_other = actor_for(other.clone());

    let secret1 = secret("secret-one");
    let secret2 = secret("secret-two");
    let info1 = ok(depot
        .secret_create(
            &tenant_id,
            &secret1,
            &envelope("cipher-1"),
            &actor_for(email("secret-author")),
        )
        .await);
    assert_eq!((info1.name.clone(), info1.version), (secret1.clone(), 1));
    ok(depot
        .secret_create(
            &tenant_id,
            &secret2,
            &envelope("cipher-2"),
            &actor_for(email("secret-author")),
        )
        .await);
    let ref1 = SecretRef {
        name: secret1.clone(),
        version: 1,
    };
    let missing_ref = SecretRef {
        name: secret("missing-secret"),
        version: 1,
    };
    assert_eq!(
        ok(depot
            .deployment_create(
                &tenant_id,
                NewDeployment {
                    config: sha("config-bad-secret"),
                    message: Some("bad".to_owned()),
                    secrets: vec![ref1.clone(), missing_ref.clone()],
                    android_manifest: None,
                    warnings: vec![],
                },
                &actor_owner,
            )
            .await),
        DeploymentCreate::Rejected(vec![SecretRejection::Missing(missing_ref)])
    );

    let dep2 = expect!(depot
        .deployment_create(
            &tenant_id,
            NewDeployment {
                config: sha("config-2"),
                message: Some("two".to_owned()),
                secrets: vec![ref1.clone()],
                android_manifest: None,
                warnings: vec![],
            },
            &actor_owner,
        ), DeploymentCreate::Created(deployment) => deployment);
    assert_eq!(
        dep2,
        Deployment {
            version: version(2),
            state: DeploymentState::Pending,
            base: Some(version(1)),
            message: Some("two".to_owned()),
            created_at: dep2.created_at,
            created_by: actor_owner.clone(),
            activations: Vec::new(),
            warnings: Vec::new(),
        }
    );
    let detail2 = some(
        ok(depot.deployment_get(&tenant_id, version(2)).await),
        "version 2",
    );
    assert_eq!(detail2.secrets, vec![ref1.clone()]);

    let grant2 = unique_bytes();
    let approved2 = expect!(depot
        .deployment_approve(
            &tenant_id,
            version(2),
            &actor_other,
            plan(false, vec![grant2], None),
        ), DeploymentApprove::Approved(deployment) => deployment);
    assert_eq!(approved2.state, DeploymentState::Active);
    assert_eq!(approved2.activations.len(), 1);
    assert_eq!(approved2.activations[0].seq, 2);
    assert_eq!(approved2.activations[0].actor, actor_other);
    assert_eq!(
        some(ok(depot.tenant_get(&tenant_id).await), "tenant").active_deployment,
        Some(version(2))
    );
    assert!(ok(depot.tenant_grants_lookup(&[grant2]).await).contains(&tenant_id));
    assert!(!ok(depot.tenant_grants_lookup(&[genesis_grant]).await).contains(&tenant_id));
    assert_eq!(
        ok(depot
            .deployment_approve(
                &tenant_id,
                version(2),
                &actor_owner,
                plan(false, vec![], None)
            )
            .await),
        DeploymentApprove::AlreadyActive
    );
    assert_eq!(
        ok(depot
            .deployment_approve(
                &tenant_id,
                version(99),
                &actor_owner,
                plan(false, vec![], None)
            )
            .await),
        DeploymentApprove::NotFound
    );

    let dep3 = expect!(depot
        .deployment_create(
            &tenant_id,
            NewDeployment {
                config: sha("config-3"),
                message: None,
                secrets: vec![],
                android_manifest: None,
                warnings: vec![],
            },
            &actor_owner,
        ), DeploymentCreate::Created(deployment) => deployment);
    assert_eq!(dep3.base, Some(version(2)));
    ok(depot
        .deployment_create(
            &tenant_id,
            NewDeployment {
                config: sha("config-4"),
                message: None,
                secrets: vec![],
                android_manifest: None,
                warnings: vec![],
            },
            &actor_owner,
        )
        .await);
    let approved4 = expect!(depot
        .deployment_approve(
            &tenant_id,
            version(4),
            &actor_owner,
            plan(false, vec![], None),
        ), DeploymentApprove::Approved(deployment) => deployment);
    assert_eq!(approved4.state, DeploymentState::Active);
    expect!(depot
    .deployment_approve(
        &tenant_id,
        version(3),
        &actor_owner,
        plan(false, vec![], None),
    ), DeploymentApprove::Warnings(warnings) => {
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].code, "stale-base");
    });
    let approved3 = expect!(depot
        .deployment_approve(
            &tenant_id,
            version(3),
            &actor_owner,
            plan(true, vec![], None),
        ), DeploymentApprove::Approved(deployment) => deployment);
    assert_eq!(approved3.state, DeploymentState::Active);

    let rolled_back = expect!(depot
        .deployment_approve(
            &tenant_id,
            version(2),
            &actor_owner,
            plan(false, vec![], None),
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
    let statuses: Vec<(u32, DeploymentState)> = page
        .items
        .iter()
        .map(|deployment| (deployment.version.get(), deployment.state))
        .collect();
    assert_eq!(
        statuses,
        vec![
            (4, DeploymentState::Superseded),
            (3, DeploymentState::Superseded),
            (2, DeploymentState::Active),
            (1, DeploymentState::Superseded),
        ]
    );

    let warned = Issue {
        code: "risky-change".to_owned(),
        pointer: "/tenant/access".to_owned(),
        message: "stored warning".to_owned(),
    };
    let dep5 = expect!(depot
        .deployment_create(
            &tenant_id,
            NewDeployment {
                config: sha("config-5"),
                message: None,
                secrets: vec![],
                android_manifest: None,
                warnings: vec![warned.clone()],
            },
            &actor_owner,
        ), DeploymentCreate::Created(deployment) => deployment);
    assert_eq!(
        ok(depot
            .deployment_approve(
                &tenant_id,
                dep5.version,
                &actor_owner,
                plan(false, vec![], None)
            )
            .await),
        DeploymentApprove::Warnings(vec![warned.clone()])
    );
    let forced = expect!(depot
        .deployment_approve(
            &tenant_id,
            dep5.version,
            &actor_owner,
            plan(true, vec![], None),
        ), DeploymentApprove::Approved(deployment) => deployment);
    assert_eq!(forced.warnings, vec![warned]);

    let domain = "acme.example.test";
    let dep6 = expect!(depot
        .deployment_create(
            &tenant_id,
            NewDeployment {
                config: sha("config-6"),
                message: None,
                secrets: vec![],
                android_manifest: None,
                warnings: vec![],
            },
            &actor_owner,
        ), DeploymentCreate::Created(deployment) => deployment);
    ok(depot
        .deployment_approve(
            &tenant_id,
            dep6.version,
            &actor_owner,
            plan(false, vec![], Some(domain)),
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
    create_tenant(depot, &rival, "Rival", &other, &[]).await;
    let rival_deployment = expect!(depot
        .deployment_create(
            &rival,
            NewDeployment {
                config: sha("config-rival"),
                message: None,
                secrets: vec![],
                android_manifest: None,
                warnings: vec![],
            },
            &actor_other,
        ), DeploymentCreate::Created(deployment) => deployment);
    assert_eq!(
        ok(depot
            .deployment_approve(
                &rival,
                rival_deployment.version,
                &actor_other,
                plan(false, vec![], Some(domain))
            )
            .await),
        DeploymentApprove::DomainTaken
    );
    assert_eq!(
        some(ok(depot.tenant_get(&rival).await), "rival").active_deployment,
        Some(version(1))
    );
    ok(depot
        .deployment_approve(
            &tenant_id,
            version(2),
            &actor_owner,
            plan(false, vec![], None),
        )
        .await);
    assert_eq!(ok(depot.tenant_find_by_domain(domain).await), None);
}

#[derive(Clone)]
struct Stored {
    value: Vec<u8>,
    expires: Timestamp,
}

struct Xorshift(u64);

impl Xorshift {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % bound
    }
}

async fn test_ephemeral_values(depot: &Depot) {
    for seed in [
        0x9e37_79b9_7f4a_7c15_u64,
        0x2545_f491_4f6c_dd1d,
        0x1234_5678_9abc_def1,
    ] {
        ephemeral_model_run(depot, seed).await;
    }
}

async fn ephemeral_model_run(depot: &Depot, seed: u64) {
    let run = new_id::<TenantId>();
    let kinds: Vec<String> = (0..2)
        .map(|index| format!("prop-kind-{run}-{index}"))
        .collect();
    let keys: Vec<String> = (0..3)
        .map(|index| format!("prop-key-{run}-{index}"))
        .collect();
    let lease = format!("prop-lease-{run}");
    let holders = ["holder-a", "holder-b"];
    let payloads: [&[u8]; 3] = [b"alpha", b"beta", b""];
    let mut rng = Xorshift(seed);
    let mut now = test_now();
    let mut stored: BTreeMap<(usize, usize), Stored> = BTreeMap::new();
    let mut lease_holder: Option<(&str, Timestamp)> = None;

    for _ in 0..150 {
        now = now.add_seconds(rng.below(20) as i64);
        let slot = (rng.below(2) as usize, rng.below(3) as usize);
        let (kind, key) = (kinds[slot.0].as_str(), keys[slot.1].as_str());
        let payload = payloads[rng.below(3) as usize];
        let live = stored
            .get(&slot)
            .filter(|entry| entry.expires > now)
            .cloned();
        let guess = Sha256::from_bytes(
            live.as_ref()
                .map_or(payload, |entry| entry.value.as_slice()),
        );
        let expected = if rng.below(2) == 0 {
            guess
        } else {
            Sha256::from_bytes(payload)
        };
        let matches = live
            .as_ref()
            .is_some_and(|entry| Sha256::from_bytes(&entry.value) == expected);

        match rng.below(7) {
            0 => {
                let expires = now.add_seconds(rng.below(40) as i64);
                let inserted = ok(depot
                    .ephemeral_insert(kind, key, payload, expires, now)
                    .await);
                assert_eq!(inserted, live.is_none());
                if inserted {
                    stored.insert(
                        slot,
                        Stored {
                            value: payload.to_vec(),
                            expires,
                        },
                    );
                }
            }
            1 => assert_eq!(
                ok(depot.ephemeral_get(kind, key, now).await),
                live.map(|entry| entry.value)
            ),
            2 => {
                let swapped = ok(depot
                    .ephemeral_update(kind, key, &expected, payload, now)
                    .await);
                assert_eq!(swapped, matches);
                if swapped {
                    stored.get_mut(&slot).expect("live value").value = payload.to_vec();
                }
            }
            3 => {
                assert_eq!(
                    ok(depot.ephemeral_take(kind, key, now).await),
                    live.map(|entry| entry.value)
                );
                stored.remove(&slot);
            }
            4 => {
                let taken = ok(depot.ephemeral_take_if(kind, key, &expected, now).await);
                assert_eq!(taken, matches);
                if taken {
                    stored.remove(&slot);
                }
            }
            5 => {
                let expired = stored.values().filter(|entry| entry.expires <= now).count() as u64;
                assert!(ok(depot.ephemeral_purge(now).await) >= expired);
                stored.retain(|_, entry| entry.expires > now);
            }
            _ => {
                let holder = holders[rng.below(2) as usize];
                let expires = now.add_seconds(rng.below(60) as i64 + 1);
                let free = lease_holder
                    .as_ref()
                    .is_none_or(|(current, until)| *current == holder || *until <= now);
                assert_eq!(
                    ok(depot.lease_acquire(&lease, holder, now, expires).await),
                    free
                );
                if free {
                    lease_holder = Some((holder, expires));
                }
            }
        }
    }
}

fn unique_bytes() -> [u8; 32] {
    let digest = Sha256::from_bytes(new_id::<TenantId>().as_str().as_bytes());
    let mut out = [0u8; 32];
    for (index, byte) in out.iter_mut().enumerate() {
        let pair = &digest.as_hex()[index * 2..index * 2 + 2];
        match u8::from_str_radix(pair, 16) {
            Ok(value) => *byte = value,
            Err(error) => panic!("invalid hex digest byte: {error}"),
        }
    }
    out
}

fn declaration_id(tag: &str) -> DeclarationId {
    match DeclarationId::new(format!("{tag}-{}", new_id::<TenantId>())) {
        Ok(id) => id,
        Err(error) => panic!("invalid test declaration id: {error}"),
    }
}

/// A secret's detail lists each version with the deployments that reference
/// it. Deleting the secret keeps the versions those deployments still use.
async fn test_secret_detail(depot: &Depot) {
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
            NewDeployment {
                config: sha("config-secret-detail"),
                message: None,
                secrets: vec![SecretRef {
                    name: name.clone(),
                    version: 1,
                }],
                android_manifest: None,
                warnings: vec![],
            },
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
    assert_eq!(detail.secret.latest_version, 2);
    assert_eq!(detail.versions.len(), 2);
    assert_eq!(detail.versions[0].version, 1);
    assert_eq!(detail.versions[0].deployments, vec![created.version]);
    assert_eq!(detail.versions[0].deleted_at, None);
    assert_eq!(detail.versions[0].created_by, first_by);
    assert_eq!(detail.versions[1].version, 2);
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
                version: 1,
            },
            envelope("one"),
        )]
    );
}

/// Deleting a secret clears the envelopes nothing references but keeps the
/// version rows, so a later create must not hand out one of their numbers
/// again: \`name@version\` always refers to the same value.
async fn test_secret_versions_are_never_reused(depot: &Depot) {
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
    assert_eq!(recreated.version, 3);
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
    assert_eq!(again.version, 4);
    let listed = ok(depot.secret_list(&tenant_id, false).await);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].latest_version, 4);

    let other = ok(depot
        .secret_create(
            &tenant_id,
            &secret("other"),
            &envelope("x"),
            &actor_for(email("secret-author")),
        )
        .await);
    assert_eq!(other.version, 1);
    let other_tenant = create_test_tenant(depot, "Other secret versions").await;
    let elsewhere = ok(depot
        .secret_create(
            &other_tenant,
            &name,
            &envelope("x"),
            &actor_for(email("secret-author")),
        )
        .await);
    assert_eq!(elsewhere.version, 1);
}
async fn create_test_tenant(depot: &Depot, name: &str) -> TenantId {
    let owner = email("android-owner");
    let id = new_id::<TenantId>();
    create_tenant(depot, &id, name, &owner, &[]).await;
    id
}

/// Creates a deployment and activates it, setting the tenant's domain.
async fn activate_with_domain(
    depot: &Depot,
    tenant: &TenantId,
    owner: &Email,
    tag: &str,
    domain: Option<&str>,
) {
    let created = expect!(depot
        .deployment_create(
            tenant,
            NewDeployment {
                config: sha(tag),
                message: None,
                secrets: Vec::new(),
                android_manifest: None,
                warnings: Vec::new(),
            },
            &account(owner),
        ), DeploymentCreate::Created(deployment) => deployment);
    expect!(depot
        .deployment_approve(
            tenant,
            created.version,
            &account(owner),
            plan(false, Vec::new(), domain),
        ), DeploymentApprove::Approved(_) => {})
}

async fn test_android_policies_and_domains(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Android Policies").await;
    let source_key = format!("mdm/policies/{}.yaml", new_id::<TenantId>());
    assert_eq!(
        ok(depot.policy_mapping_get(&tenant, &source_key).await),
        None
    );

    let policy_id = PolicyId::generate(&SystemClock, &SystemEntropy);
    ok(depot
        .policy_mapping_put(&tenant, &source_key, &policy_id, "revision-1")
        .await);
    assert_eq!(
        ok(depot.policy_mapping_get(&tenant, &source_key).await),
        Some((policy_id.clone(), "revision-1".to_owned()))
    );
    ok(depot
        .policy_mapping_put(&tenant, &source_key, &policy_id, "revision-2")
        .await);
    assert_eq!(
        ok(depot.policy_mapping_get(&tenant, &source_key).await),
        Some((policy_id.clone(), "revision-2".to_owned()))
    );

    let config_id = DeclarationId::new(format!("{policy_id}:configuration"))
        .unwrap_or_else(|error| panic!("invalid declaration id: {error}"));
    let activation_id = DeclarationId::new(format!("{policy_id}:activation"))
        .unwrap_or_else(|error| panic!("invalid declaration id: {error}"));
    let config = Declaration::configuration(config_id, BTreeMap::new());
    let activation = Declaration::activation(activation_id, None, vec![config.id().clone()]);
    ok(depot.declaration_put(&tenant, &config).await);
    ok(depot.declaration_put(&tenant, &config).await);
    ok(depot.declaration_put(&tenant, &activation).await);
    let missing_ref = DeclarationRef {
        id: declaration_id("missing"),
        token: sha("missing-declaration-token"),
    };
    let loaded = ok(depot
        .declarations_get(
            &tenant,
            &[config.reference(), activation.reference(), missing_ref],
        )
        .await);
    assert_eq!(loaded.len(), 2);
    assert!(loaded.contains(&config));
    assert!(loaded.contains(&activation));

    let manifest = Manifest::from_declarations(&[config.clone(), activation.clone()]);
    ok(depot.manifest_put(&tenant, &manifest).await);
    ok(depot.manifest_put(&tenant, &manifest).await);
    assert_eq!(
        ok(depot.manifest_get(&tenant, &manifest.token).await),
        Some(manifest.clone())
    );
    assert_eq!(
        ok(depot.manifest_get(&tenant, &sha("missing-manifest")).await),
        None
    );

    let owner = email("android-policy-actor");
    let created = ok(depot
        .deployment_create(
            &tenant,
            NewDeployment {
                config: sha("android-policy-config"),
                message: Some("android".to_owned()),
                secrets: Vec::new(),
                android_manifest: Some(manifest.token.clone()),
                warnings: vec![],
            },
            &account(&owner),
        )
        .await);
    let deployment = match created {
        DeploymentCreate::Created(deployment) => deployment,
        other => panic!("unexpected deployment create outcome: {other:?}"),
    };
    assert_eq!(
        ok(depot
            .deployment_manifest_get(&tenant, deployment.version)
            .await),
        Some(manifest.token.clone())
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

async fn create_enrolled_device(
    depot: &Depot,
    tenant: &TenantId,
    mode: ManagementMode,
) -> DeviceRecord {
    let key = format!("spki-{}", DeviceId::generate(&SystemClock, &SystemEntropy));
    let approval = format!(
        "approval-{}",
        DeviceId::generate(&SystemClock, &SystemEntropy)
    );
    expect!(depot
        .device_enroll(new_enrollment(tenant, mode, &key, &approval, None)), DeviceEnrollOutcome::Enrolled(device) => device)
}

/// An approved enrollment for one device key.
fn new_enrollment(
    tenant: &TenantId,
    mode: ManagementMode,
    key: &str,
    approval: &str,
    max_devices: Option<u32>,
) -> NewDeviceEnrollment {
    NewDeviceEnrollment {
        tenant_id: tenant.clone(),
        device_id: DeviceId::generate(&SystemClock, &SystemEntropy),
        mode,
        device_public_key_spki: key.to_owned(),
        approval_id: approval.to_owned(),
        enrolled_user: None,
        max_devices,
        now: test_now(),
    }
}

async fn test_android_device_enrollment(depot: &Depot) {
    let tenant = create_test_tenant(depot, "enrollment").await;
    let key = format!("spki-{}", DeviceId::generate(&SystemClock, &SystemEntropy));
    let mut first = new_enrollment(
        &tenant,
        ManagementMode::WorkProfile,
        &key,
        "approval-a",
        None,
    );
    first.enrolled_user = Some(EnrolledUser {
        provider: "provider".to_owned(),
        subject: "subject".to_owned(),
        email: Some("owner@example.com".to_owned()),
    });
    let device = expect!(depot.device_enroll(first.clone()), DeviceEnrollOutcome::Enrolled(device) => device);
    assert_eq!(device.enrolled_user, first.enrolled_user);
    assert_eq!(device.approval_id, "approval-a");
    assert_eq!(
        ok(depot.device_by_key(&tenant, &key).await).map(|found| found.id),
        Some(device.id.clone())
    );

    let retry = new_enrollment(
        &tenant,
        ManagementMode::WorkProfile,
        &key,
        "approval-a",
        None,
    );
    expect!(depot.device_enroll(retry), DeviceEnrollOutcome::Existing(found) => assert_eq!(found.id, device.id));

    let other = new_enrollment(
        &tenant,
        ManagementMode::WorkProfile,
        &key,
        "approval-b",
        None,
    );
    assert!(matches!(
        ok(depot.device_enroll(other).await),
        DeviceEnrollOutcome::Retired(_)
    ));

    let full = new_enrollment(
        &tenant,
        ManagementMode::WorkProfile,
        &format!("spki-{}", DeviceId::generate(&SystemClock, &SystemEntropy)),
        "approval-c",
        Some(1),
    );
    assert!(matches!(
        ok(depot.device_enroll(full).await),
        DeviceEnrollOutcome::LimitReached
    ));
}

async fn test_android_devices(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Android Devices").await;
    let device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let device2 = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let device3 = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;

    assert_eq!(
        ok(depot.device_get(&tenant, &device.id).await),
        Some(device.clone())
    );
    assert_eq!(
        ok(depot.device_get(&new_id::<TenantId>(), &device.id).await),
        None
    );

    let mut expected_ids = [device.id.clone(), device2.id.clone(), device3.id.clone()];
    expected_ids.sort();
    let page1 = ok(depot
        .device_list_all(
            &tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Android),
                mode: Some(ManagementMode::WorkProfile),
                state: Some(DeviceState::Enrolled),
                search: None,
                limit: 2,
                cursor: None,
            },
        )
        .await);
    assert_eq!(
        page1.items.iter().map(stored_device_id).collect::<Vec<_>>(),
        expected_ids[..2].to_vec()
    );
    assert_eq!(page1.next_cursor, Some(expected_ids[1].clone()));
    let page2 = ok(depot
        .device_list_all(
            &tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Android),
                mode: None,
                state: None,
                search: None,
                limit: 2,
                cursor: Some(expected_ids[1].clone()),
            },
        )
        .await);
    assert_eq!(
        page2.items.iter().map(stored_device_id).collect::<Vec<_>>(),
        expected_ids[2..].to_vec()
    );
    assert_eq!(page2.next_cursor, None);

    let searched = ok(depot
        .device_list_all(
            &tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Android),
                mode: None,
                state: None,
                search: Some(device2.id.as_str().to_uppercase()),
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert_eq!(searched.items.len(), 1);
    assert_eq!(stored_device_id(&searched.items[0]), device2.id);
    assert!(
        ok(depot
            .device_list_all(
                &tenant,
                DeviceListFilter {
                    platform: Some(DevicePlatform::Android),
                    mode: None,
                    state: Some(DeviceState::Unenrolled),
                    search: None,
                    limit: 10,
                    cursor: None,
                },
            )
            .await)
        .items
        .is_empty()
    );

    let manifest_token = sha("android-device-manifest");
    let status_token = sha("android-device-status");
    let statuses = vec![DeclarationStatus {
        id: declaration_id("status"),
        token: sha("status-declaration-token"),
        state: DeclarationState::Active,
    }];
    let facts = DeviceFacts {
        os_version: Some("14".to_owned()),
        sdk_int: Some(34),
        management_mode: Some(ManagementMode::WorkProfile),
        capabilities: BTreeSet::from(["play_services".to_owned()]),
    };
    let now = test_now();
    let outcome = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: device.id.clone(),
                manifest_token: Some(manifest_token.clone()),
                status_token: Some(status_token.clone()),
                statuses: Some(statuses.clone()),
                facts: facts.clone(),
                command_acks: Vec::new(),
                last_error: Some("first-error".to_owned()),
                now,
            })
            .await),
        "sync outcome",
    );
    assert_eq!(outcome.device.manifest_token, Some(manifest_token.clone()));
    assert_eq!(outcome.device.last_status_token, Some(status_token.clone()));
    assert_eq!(outcome.device.statuses, statuses);
    assert_eq!(outcome.device.facts, facts);
    assert_eq!(outcome.device.last_error, Some("first-error".to_owned()));
    assert_eq!(outcome.device.last_check_in_at, Some(now));
    assert!(outcome.commands.is_empty());
    assert_eq!(outcome.stored_status_token, Some(status_token.clone()));

    let now2 = now.add_seconds(5);
    let outcome2 = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: device.id.clone(),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: facts.clone(),
                command_acks: Vec::new(),
                last_error: None,
                now: now2,
            })
            .await),
        "second sync outcome",
    );
    assert_eq!(outcome2.device.manifest_token, Some(manifest_token));
    assert_eq!(
        outcome2.device.last_status_token,
        Some(status_token.clone())
    );
    assert_eq!(outcome2.device.statuses, statuses);
    assert_eq!(outcome2.device.last_error, None);
    assert_eq!(outcome2.device.last_check_in_at, Some(now2));
    assert_eq!(outcome2.stored_status_token, Some(status_token));
    assert!(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: DeviceId::generate(&SystemClock, &SystemEntropy),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: Vec::new(),
                last_error: None,
                now: now2,
            })
            .await)
        .is_none()
    );

    let facts_search = ok(depot
        .device_list_all(
            &tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Android),
                mode: None,
                state: None,
                search: Some("PLAY_SERV".to_owned()),
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert!(
        facts_search
            .items
            .iter()
            .any(|item| stored_device_id(item) == device.id)
    );
}
fn stored_device_id(device: &StoredDevice) -> DeviceId {
    match device {
        StoredDevice::Android(device) => device.id.clone(),
        StoredDevice::Apple(device) => DeviceId::new(device.id.clone()),
    }
}

async fn apple_search(depot: &Depot, tenant: &TenantId, search: &str) -> Vec<String> {
    ok(depot
        .device_list_all(
            tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Apple),
                mode: None,
                state: None,
                search: Some(search.to_owned()),
                limit: 100,
                cursor: None,
            },
        )
        .await)
    .items
    .iter()
    .map(|device| stored_device_id(device).to_string())
    .collect()
}

fn action_request(
    tenant: &TenantId,
    id: &str,
    device_id: &str,
    action_type: &str,
    requested_at: Timestamp,
    actor: &Actor,
) -> NewDeviceAction {
    NewDeviceAction {
        id: id.to_owned(),
        tenant_id: tenant.clone(),
        device_id: device_id.to_owned(),
        action_type: action_type.to_owned(),
        parameters: "{}".to_owned(),
        encrypted_secret: None,
        requested_at,
        requested_by: actor.clone(),
    }
}

async fn test_device_actions(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Device Actions").await;
    let actor = actor_for(email("actions-actor"));
    let device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let device_id = device.id.to_string();
    let now = test_now();

    assert_eq!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-missing",
                &DeviceId::generate(&SystemClock, &SystemEntropy).to_string(),
                "wipe",
                now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::DeviceNotFound
    );
    let before_wake = ok(depot.wake_latest_id().await);
    let wipe = expect!(depot
        .device_action_create(action_request(
            &tenant,
            "act-wipe-1",
            &device_id,
            "wipe",
            now,
            &actor,
        )), DeviceActionCreateOutcome::Created(record) => record);
    assert_eq!(wipe.id, "act-wipe-1");
    assert_eq!(wipe.tenant_id, tenant);
    assert_eq!(wipe.device_id, device_id);
    assert_eq!(wipe.platform, DevicePlatform::Android);
    assert_eq!(wipe.action_type, "wipe");
    assert_eq!(wipe.requested_at, now);
    assert_eq!(wipe.requested_by, actor);
    assert_eq!(wipe.delivered_at, None);
    assert_eq!(wipe.acknowledged_at, None);
    assert_eq!(wipe.completed_at, None);
    assert_eq!(wipe.cancelled_at, None);
    assert_eq!(wipe.failed_at, None);
    assert_eq!(wipe.error, None);
    assert_eq!(
        ok(depot
            .device_action_get(&tenant, &device_id, "act-wipe-1")
            .await),
        Some(wipe.clone())
    );
    assert_eq!(
        ok(depot.device_action_list(&tenant, &device_id).await),
        vec![wipe.clone()]
    );
    let wakes = ok(depot.wake_list_after(&device.id, before_wake, 10).await);
    assert_eq!(wakes.len(), 1);
    assert_eq!(wakes[0].reason, WakeReason::CommandQueued);

    expect!(depot
    .device_action_create(action_request(
        &tenant,
        "act-wipe-duplicate",
        &device_id,
        "wipe",
        now.add_seconds(1),
        &actor,
    )), DeviceActionCreateOutcome::AlreadyPending(record) => {
        assert_eq!(record.id, "act-wipe-1");
    });
    let _lock = expect!(depot
        .device_action_create(action_request(
            &tenant,
            "act-lock-1",
            &device_id,
            "lock",
            now,
            &actor,
        )), DeviceActionCreateOutcome::Created(record) => record);

    let cancel_now = now.add_seconds(2);
    let cancelled = expect!(depot
        .device_action_cancel(&tenant, &device_id, "act-wipe-1", cancel_now), DeviceActionCancelOutcome::Cancelled(record) => record);
    assert_eq!(cancelled.cancelled_at, Some(cancel_now));
    assert_eq!(
        ok(depot
            .device_action_cancel(&tenant, &device_id, "act-missing", cancel_now)
            .await),
        DeviceActionCancelOutcome::NotFound
    );
    expect!(depot
    .device_action_cancel(&tenant, &device_id, "act-wipe-1", cancel_now), DeviceActionCancelOutcome::InvalidState(record) => {
        assert_eq!(record.cancelled_at, Some(cancel_now));
    });

    let wipe_now = now.add_seconds(3);
    expect!(depot
        .device_action_create(action_request(
            &tenant,
            "act-wipe-2",
            &device_id,
            "wipe",
            wipe_now,
            &actor,
        )), DeviceActionCreateOutcome::Created(_) => {});

    let deliver_now = now.add_seconds(4);
    let delivered = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: device.id.clone(),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: Vec::new(),
                last_error: None,
                now: deliver_now,
            })
            .await),
        "deliver actions",
    );
    assert_eq!(delivered.commands.len(), 2);
    assert!(delivered.commands.contains(&Command::Lock {
        id: CommandId::new("act-lock-1"),
    }));
    assert!(delivered.commands.contains(&Command::Wipe {
        id: CommandId::new("act-wipe-2"),
    }));
    assert_eq!(delivered.device.state, DeviceState::Enrolled);
    let delivered_action = some(
        ok(depot
            .device_action_get(&tenant, &device_id, "act-wipe-2")
            .await),
        "delivered action",
    );
    assert_eq!(delivered_action.delivered_at, Some(deliver_now));
    expect!(depot
        .device_action_cancel(
            &tenant,
            &device_id,
            "act-wipe-2",
            deliver_now.add_seconds(1),
        ), DeviceActionCancelOutcome::InvalidState(_) => {});

    let ack_now = now.add_seconds(5);
    let acknowledged = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: device.id.clone(),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: vec![CommandAck {
                    id: CommandId::new("act-wipe-2"),
                    outcome: CommandOutcome::Received,
                    detail: None,
                }],
                last_error: None,
                now: ack_now,
            })
            .await),
        "acknowledge action",
    );
    assert_eq!(acknowledged.device.state, DeviceState::Unenrolling);
    let acked_action = some(
        ok(depot
            .device_action_get(&tenant, &device_id, "act-wipe-2")
            .await),
        "acknowledged action",
    );
    assert_eq!(acked_action.acknowledged_at, Some(ack_now));

    let complete_now = now.add_seconds(6);
    let completed = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: device.id.clone(),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: vec![
                    CommandAck {
                        id: CommandId::new("act-wipe-2"),
                        outcome: CommandOutcome::Completed,
                        detail: Some("done".to_owned()),
                    },
                    CommandAck {
                        id: CommandId::new("act-lock-1"),
                        outcome: CommandOutcome::Completed,
                        detail: None,
                    },
                ],
                last_error: None,
                now: complete_now,
            })
            .await),
        "complete actions",
    );
    assert_eq!(completed.device.state, DeviceState::Unenrolled);
    let completed_action = some(
        ok(depot
            .device_action_get(&tenant, &device_id, "act-wipe-2")
            .await),
        "completed action",
    );
    assert_eq!(completed_action.completed_at, Some(complete_now));
    let lock_action = some(
        ok(depot
            .device_action_get(&tenant, &device_id, "act-lock-1")
            .await),
        "completed lock",
    );
    assert_eq!(lock_action.completed_at, Some(complete_now));
    assert_eq!(
        ok(depot.device_action_list(&tenant, &device_id).await).len(),
        3
    );

    let failed_device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let failed_device_id = failed_device.id.to_string();
    let failed_now = test_now();
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-fail-1",
                &failed_device_id,
                "unenroll",
                failed_now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let delivered = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: failed_device.id.clone(),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: Vec::new(),
                last_error: None,
                now: failed_now.add_seconds(1),
            })
            .await),
        "deliver failed action",
    );
    assert_eq!(
        delivered.commands,
        vec![Command::Unenroll {
            id: CommandId::new("act-fail-1"),
        }]
    );
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: failed_device.id.clone(),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: DeviceFacts::default(),
            command_acks: vec![CommandAck {
                id: CommandId::new("act-fail-1"),
                outcome: CommandOutcome::Failed,
                detail: Some("boom".to_owned()),
            }],
            last_error: None,
            now: failed_now.add_seconds(2),
        })
        .await);
    let failed_action = some(
        ok(depot
            .device_action_get(&tenant, &failed_device_id, "act-fail-1")
            .await),
        "failed action",
    );
    assert_eq!(failed_action.failed_at, Some(failed_now.add_seconds(2)));
    assert_eq!(failed_action.error, Some("boom".to_owned()));
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-fail-2",
                &failed_device_id,
                "unenroll",
                failed_now.add_seconds(3),
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: failed_device.id.clone(),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: DeviceFacts::default(),
            command_acks: Vec::new(),
            last_error: None,
            now: failed_now.add_seconds(4),
        })
        .await);
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: failed_device.id.clone(),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: DeviceFacts::default(),
            command_acks: vec![CommandAck {
                id: CommandId::new("act-fail-2"),
                outcome: CommandOutcome::Unsupported,
                detail: None,
            }],
            last_error: None,
            now: failed_now.add_seconds(5),
        })
        .await);
    let unsupported_action = some(
        ok(depot
            .device_action_get(&tenant, &failed_device_id, "act-fail-2")
            .await),
        "unsupported action",
    );
    assert_eq!(
        unsupported_action.failed_at,
        Some(failed_now.add_seconds(5))
    );
    assert_eq!(unsupported_action.error, Some("unsupported".to_owned()));

    let sync_device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let sync_device_id = sync_device.id.to_string();
    let sync_now = test_now();
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-sync-1",
                &sync_device_id,
                "sync",
                sync_now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let delivered = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: sync_device.id.clone(),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: Vec::new(),
                last_error: None,
                now: sync_now.add_seconds(1),
            })
            .await),
        "sync outcome",
    );
    assert_eq!(
        delivered.commands,
        vec![Command::Sync {
            id: CommandId::new("act-sync-1"),
        }]
    );
    let sync_action = some(
        ok(depot
            .device_action_get(&tenant, &sync_device_id, "act-sync-1")
            .await),
        "sync action",
    );
    assert_eq!(sync_action.delivered_at, Some(sync_now.add_seconds(1)));
    assert_eq!(sync_action.completed_at, None);
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: sync_device.id.clone(),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: DeviceFacts::default(),
            command_acks: vec![CommandAck {
                id: CommandId::new("act-sync-1"),
                outcome: CommandOutcome::Completed,
                detail: None,
            }],
            last_error: None,
            now: sync_now.add_seconds(2),
        })
        .await);
    let sync_action = some(
        ok(depot
            .device_action_get(&tenant, &sync_device_id, "act-sync-1")
            .await),
        "sync action",
    );
    assert_eq!(sync_action.completed_at, Some(sync_now.add_seconds(2)));
    assert_eq!(sync_action.acknowledged_at, Some(sync_now.add_seconds(2)));

    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-sync-2",
                &sync_device_id,
                "sync",
                sync_now.add_seconds(2),
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let completed_pending = ok(depot
        .device_action_complete_pending(&tenant, &sync_device_id, "sync", sync_now.add_seconds(3))
        .await);
    assert_eq!(completed_pending.len(), 1);
    assert_eq!(completed_pending[0].id, "act-sync-2");
    assert_eq!(
        completed_pending[0].completed_at,
        Some(sync_now.add_seconds(3))
    );

    for (id, at) in [("act-sync-3", 4), ("act-sync-4", 6)] {
        assert!(matches!(
            ok(depot
                .device_action_create(action_request(
                    &tenant,
                    id,
                    &sync_device_id,
                    "sync",
                    sync_now.add_seconds(at),
                    &actor,
                ))
                .await),
            DeviceActionCreateOutcome::Created(_)
        ));
        if id == "act-sync-3" {
            let marked = some(
                ok(depot
                    .device_action_mark_delivered(
                        &tenant,
                        &sync_device_id,
                        id,
                        sync_now.add_seconds(5),
                    )
                    .await),
                "delivered sync action",
            );
            assert_eq!(marked.delivered_at, Some(sync_now.add_seconds(5)));
            assert_eq!(marked.completed_at, None);
            ok(depot
                .device_action_complete_pending(
                    &tenant,
                    &sync_device_id,
                    "sync",
                    sync_now.add_seconds(5),
                )
                .await);
        }
    }
    let failed = some(
        ok(depot
            .device_action_fail(
                &tenant,
                &sync_device_id,
                "act-sync-4",
                "no push token",
                sync_now.add_seconds(7),
            )
            .await),
        "failed sync action",
    );
    assert_eq!(failed.failed_at, Some(sync_now.add_seconds(7)));
    assert_eq!(failed.error.as_deref(), Some("no push token"));
    let unchanged = some(
        ok(depot
            .device_action_fail(
                &tenant,
                &sync_device_id,
                "act-sync-3",
                "too late",
                sync_now.add_seconds(8),
            )
            .await),
        "completed sync action",
    );
    assert_eq!(unchanged.failed_at, None);
    assert_eq!(unchanged.completed_at, Some(sync_now.add_seconds(5)));

    let user_device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let user_device_id = user_device.id.to_string();
    let user_now = test_now();
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-user-1",
                &user_device_id,
                "unenroll",
                user_now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let user_updated = some(
        ok(depot
            .device_unenrolled(&tenant, &user_device.id, user_now.add_seconds(1))
            .await),
        "user unenroll",
    );
    assert_eq!(user_updated.state, DeviceState::Unenrolled);
    let user_action = some(
        ok(depot
            .device_action_get(&tenant, &user_device_id, "act-user-1")
            .await),
        "user action",
    );
    assert_eq!(user_action.completed_at, Some(user_now.add_seconds(1)));

    let unconfirmed_device =
        create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let unconfirmed_device_id = unconfirmed_device.id.to_string();
    let base = test_now();
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-unconfirmed-1",
                &unconfirmed_device_id,
                "unenroll",
                base,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: unconfirmed_device.id.clone(),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: DeviceFacts::default(),
            command_acks: Vec::new(),
            last_error: None,
            now: base.add_seconds(1),
        })
        .await);
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: unconfirmed_device.id.clone(),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: DeviceFacts::default(),
            command_acks: vec![CommandAck {
                id: CommandId::new("act-unconfirmed-1"),
                outcome: CommandOutcome::Received,
                detail: None,
            }],
            last_error: None,
            now: base.add_seconds(2),
        })
        .await);
    ok(depot
        .android_cleanup(base.add_days(1), base.add_days(1), base.add_seconds(3))
        .await);
    let unconfirmed = some(
        ok(depot.device_get(&tenant, &unconfirmed_device.id).await),
        "unconfirmed device",
    );
    assert_eq!(unconfirmed.state, DeviceState::UnenrollUnconfirmed);

    let apple_now = test_now();
    let apple = apple_authenticated(
        depot,
        AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: "apple-action-device".to_owned(),
            udid: "UDID-ACTION".to_owned(),
            certificate_id: "cert-action".to_owned(),
            tenant_max_devices: None,
            device_name: None,
            model: None,
            model_identifier: None,
            product_name: None,
            os_version: None,
            build_version: None,
            serial_number: None,
            now: apple_now,
        },
    )
    .await;
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-apple-wipe",
                &apple.id,
                "wipe",
                apple_now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .apple_command_queue(NewAppleCommand {
            id: "act-apple-wipe".to_owned(),
            tenant_id: tenant.clone(),
            device_id: apple.id.clone(),
            user_id: None,
            command_type: "wipe".to_owned(),
            payload: "{}".to_owned(),
            created_at: apple_now,
        })
        .await);
    let next = some(
        ok(depot
            .apple_command_next(&tenant, &apple.id, apple_now.add_seconds(1))
            .await),
        "apple command next",
    );
    assert_eq!(next.id, "act-apple-wipe");
    let delivered_apple_action = some(
        ok(depot
            .device_action_get(&tenant, &apple.id, "act-apple-wipe")
            .await),
        "delivered apple action",
    );
    assert_eq!(
        delivered_apple_action.delivered_at,
        Some(apple_now.add_seconds(1))
    );
    assert!(ok(depot
        .apple_command_complete(
            &tenant,
            "act-apple-wipe",
            "Acknowledged",
            Some("{}"),
            apple_now.add_seconds(2),
        )
        .await));
    let apple_action = some(
        ok(depot
            .device_action_get(&tenant, &apple.id, "act-apple-wipe")
            .await),
        "apple action",
    );
    assert_eq!(apple_action.acknowledged_at, Some(apple_now.add_seconds(2)));
    assert_eq!(apple_action.completed_at, Some(apple_now.add_seconds(2)));

    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-apple-error",
                &apple.id,
                "restart",
                apple_now.add_seconds(3),
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .apple_command_queue(NewAppleCommand {
            id: "act-apple-error".to_owned(),
            tenant_id: tenant.clone(),
            device_id: apple.id.clone(),
            user_id: None,
            command_type: "restart".to_owned(),
            payload: "{}".to_owned(),
            created_at: apple_now.add_seconds(3),
        })
        .await);
    ok(depot
        .apple_command_next(&tenant, &apple.id, apple_now.add_seconds(4))
        .await);
    assert!(ok(depot
        .apple_command_complete(
            &tenant,
            "act-apple-error",
            "Error",
            Some("nope"),
            apple_now.add_seconds(5),
        )
        .await));
    let apple_error = some(
        ok(depot
            .device_action_get(&tenant, &apple.id, "act-apple-error")
            .await),
        "apple error action",
    );
    assert_eq!(apple_error.failed_at, Some(apple_now.add_seconds(5)));
    assert_eq!(apple_error.error, Some("nope".to_owned()));

    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-apple-cancel",
                &apple.id,
                "lock",
                apple_now.add_seconds(6),
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .apple_command_queue(NewAppleCommand {
            id: "act-apple-cancel".to_owned(),
            tenant_id: tenant.clone(),
            device_id: apple.id.clone(),
            user_id: None,
            command_type: "lock".to_owned(),
            payload: "{}".to_owned(),
            created_at: apple_now.add_seconds(6),
        })
        .await);
    assert!(matches!(
        ok(depot
            .device_action_cancel(
                &tenant,
                &apple.id,
                "act-apple-cancel",
                apple_now.add_seconds(7),
            )
            .await),
        DeviceActionCancelOutcome::Cancelled(_)
    ));
    assert!(
        ok(depot
            .apple_command_next(&tenant, &apple.id, apple_now.add_seconds(8))
            .await)
        .is_none()
    );
}

async fn test_device_action_pages(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Device Action Pages").await;
    let actor = actor_for(email("action-pages-actor"));
    let device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let device_id = device.id.to_string();
    let other = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let other_id = other.id.to_string();
    let now = test_now();
    for (id, action_type, offset) in [
        ("act-page-1", "wipe", 0),
        ("act-page-2", "lock", 1),
        ("act-page-3", "restart", 2),
    ] {
        ok(depot
            .device_action_create(action_request(
                &tenant,
                id,
                &device_id,
                action_type,
                now.add_seconds(offset),
                &actor,
            ))
            .await);
    }
    let completed = ok(depot
        .device_action_complete_pending(&tenant, &device_id, "wipe", now.add_seconds(3))
        .await);
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0].id, "act-page-1");

    assert_eq!(
        ok(depot
            .device_action_pending_counts(&tenant, std::slice::from_ref(&device_id))
            .await),
        BTreeMap::from([(device_id.clone(), 2)])
    );
    assert_eq!(
        ok(depot
            .device_action_pending_counts(&tenant, &[device_id.clone(), other_id])
            .await),
        BTreeMap::from([(device_id.clone(), 2)])
    );
    assert!(ok(depot.device_action_pending_counts(&tenant, &[]).await).is_empty());

    let page_filter = |state, cursor| DeviceActionListFilter {
        state,
        limit: 2,
        cursor,
    };
    let first = ok(depot
        .device_action_page(&tenant, &device_id, page_filter(None, None))
        .await);
    assert_eq!(
        first
            .items
            .iter()
            .map(|action| action.id.as_str())
            .collect::<Vec<_>>(),
        ["act-page-3", "act-page-2"]
    );
    let cursor_id = some(first.next_cursor.clone(), "next cursor");
    let cursor_action = some(
        ok(depot
            .device_action_get(&tenant, &device_id, &cursor_id)
            .await),
        "cursor action",
    );
    let second = ok(depot
        .device_action_page(
            &tenant,
            &device_id,
            page_filter(
                None,
                Some(DeviceActionCursor {
                    requested_at: cursor_action.requested_at,
                    id: cursor_action.id,
                }),
            ),
        )
        .await);
    assert_eq!(
        second
            .items
            .iter()
            .map(|action| action.id.as_str())
            .collect::<Vec<_>>(),
        ["act-page-1"]
    );
    assert_eq!(second.next_cursor, None);

    let completed_only = ok(depot
        .device_action_page(
            &tenant,
            &device_id,
            page_filter(Some(CommandState::Completed), None),
        )
        .await);
    assert_eq!(
        completed_only
            .items
            .iter()
            .map(|action| action.id.as_str())
            .collect::<Vec<_>>(),
        ["act-page-1"]
    );
}

async fn test_device_delete(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Device Delete").await;
    let actor = actor_for(email("delete-actor"));
    let android = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    assert_eq!(
        ok(depot.device_delete(&tenant, android.id.as_str()).await),
        DeviceDeleteOutcome::StillManaged
    );
    let now = test_now();
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-delete-1",
                android.id.as_str(),
                "unenroll",
                now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .device_unenrolled(&tenant, &android.id, now.add_seconds(1))
        .await);
    assert_eq!(
        ok(depot.device_delete(&tenant, android.id.as_str()).await),
        DeviceDeleteOutcome::Deleted
    );
    assert_eq!(ok(depot.device_get(&tenant, &android.id).await), None);
    assert_eq!(
        ok(depot.device_action_list(&tenant, android.id.as_str()).await),
        Vec::new()
    );
    assert_eq!(
        ok(depot.device_delete(&tenant, android.id.as_str()).await),
        DeviceDeleteOutcome::NotFound
    );

    let enrolling = apple_authenticated(
        depot,
        AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: "apple-enrolling-delete".to_owned(),
            udid: "UDID-DELETE-1".to_owned(),
            certificate_id: "cert-delete-1".to_owned(),
            tenant_max_devices: None,
            device_name: None,
            model: None,
            model_identifier: None,
            product_name: None,
            os_version: None,
            build_version: None,
            serial_number: None,
            now,
        },
    )
    .await;
    assert_eq!(
        ok(depot.device_delete(&tenant, &enrolling.id).await),
        DeviceDeleteOutcome::Deleted
    );
    assert_eq!(
        ok(depot.apple_device_get(&tenant, &enrolling.id).await),
        None
    );

    let apple = apple_authenticated(
        depot,
        AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: "apple-enrolled-delete".to_owned(),
            udid: "UDID-DELETE-2".to_owned(),
            certificate_id: "cert-delete-2".to_owned(),
            tenant_max_devices: None,
            device_name: None,
            model: None,
            model_identifier: None,
            product_name: None,
            os_version: None,
            build_version: None,
            serial_number: None,
            now,
        },
    )
    .await;
    ok(depot
        .apple_device_token_update(
            &tenant,
            &apple.id,
            AppleTokenUpdateInput {
                topic: "com.apple.mgmt.test".to_owned(),
                token: vec![1, 2, 3],
                push_magic: "magic".to_owned(),
                unlock_token: None,
                awaiting_configuration: None,
                now: now.add_seconds(1),
            },
        )
        .await);
    assert_eq!(
        ok(depot.device_delete(&tenant, &apple.id).await),
        DeviceDeleteOutcome::StillManaged
    );
    ok(depot
        .apple_device_checkout(&tenant, &apple.id, now.add_seconds(2))
        .await);
    assert_eq!(
        ok(depot.device_delete(&tenant, &apple.id).await),
        DeviceDeleteOutcome::Deleted
    );
    assert_eq!(ok(depot.apple_device_get(&tenant, &apple.id).await), None);
    assert!(ok(depot.apple_command_list(&tenant, &apple.id).await).is_empty());
}

async fn test_android_pki_state(depot: &Depot) {
    let key = format!("pki-{}", new_id::<TenantId>());
    let now = test_now();
    assert_eq!(ok(depot.pki_state_get(&key).await), None);
    ok(depot.pki_state_put(&key, "value-1", now).await);
    let record = some(ok(depot.pki_state_get(&key).await), "pki state record");
    assert_eq!(record.key, key);
    assert_eq!(record.value, "value-1");
    assert_eq!(record.updated_at, now);
    let now2 = now.add_seconds(1);
    ok(depot.pki_state_put(&key, "value-2", now2).await);
    let record = some(
        ok(depot.pki_state_get(&key).await),
        "updated pki state record",
    );
    assert_eq!(record.value, "value-2");
    assert_eq!(record.updated_at, now2);
    assert_eq!(
        ok(depot.pki_state_get(&format!("{key}-missing")).await),
        None
    );
}

async fn test_android_wake_rows(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Android Wake Rows").await;
    let actor = actor_for(email("wake-actor"));
    let device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let before = ok(depot.wake_latest_id().await);
    let now = test_now();
    let mut times = Vec::new();
    for offset in 0..3 {
        let at = now.add_seconds(offset);
        let id = format!("act-wake-{offset}");
        assert!(matches!(
            ok(depot
                .device_action_create(action_request(
                    &tenant,
                    &id,
                    device.id.as_str(),
                    "unenroll",
                    at,
                    &actor,
                ))
                .await),
            DeviceActionCreateOutcome::Created(_)
        ));
        assert!(matches!(
            ok(depot
                .device_action_cancel(&tenant, device.id.as_str(), &id, at.add_seconds(1))
                .await),
            DeviceActionCancelOutcome::Cancelled(_)
        ));
        times.push(at);
    }
    let rows = ok(depot.wake_list_after(&device.id, before, 10).await);
    assert_eq!(rows.len(), 3);
    for row in &rows {
        assert_eq!(row.device_id, device.id);
        assert_eq!(row.tenant_id, tenant);
        assert_eq!(row.reason, WakeReason::CommandQueued);
    }
    assert!(rows[0].id < rows[1].id);
    assert!(rows[1].id < rows[2].id);
    assert_eq!(rows[0].created_at, times[0]);
    assert_eq!(rows[1].created_at, times[1]);
    assert_eq!(rows[2].created_at, times[2]);
    assert!(ok(depot.wake_latest_id().await) >= rows[2].id);

    let limited = ok(depot.wake_list_after(&device.id, before, 1).await);
    assert_eq!(limited.len(), 1);
    assert_eq!(limited[0].id, rows[0].id);
    let after_first = ok(depot.wake_list_after(&device.id, rows[0].id, 10).await);
    assert_eq!(
        after_first.iter().map(|row| row.id).collect::<Vec<_>>(),
        vec![rows[1].id, rows[2].id]
    );
}

async fn test_android_cleanup(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Android Cleanup").await;
    let now = test_now();
    let device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;

    let unref_manifest = Manifest::from_declarations(&[Declaration::activation(
        declaration_id("cleanup-unref"),
        None,
        Vec::new(),
    )]);
    let deployment_manifest = Manifest::from_declarations(&[Declaration::activation(
        declaration_id("cleanup-deployment"),
        None,
        Vec::new(),
    )]);
    let device_manifest = Manifest::from_declarations(&[Declaration::activation(
        declaration_id("cleanup-device"),
        None,
        Vec::new(),
    )]);
    for manifest in [&unref_manifest, &deployment_manifest, &device_manifest] {
        ok(depot.manifest_put(&tenant, manifest).await);
    }
    let owner = email("android-cleanup-actor");
    let created = ok(depot
        .deployment_create(
            &tenant,
            NewDeployment {
                config: sha("android-cleanup-config"),
                message: None,
                secrets: Vec::new(),
                android_manifest: Some(deployment_manifest.token.clone()),
                warnings: vec![],
            },
            &account(&owner),
        )
        .await);
    assert!(
        matches!(created, DeploymentCreate::Created(_)),
        "unexpected deployment create outcome: {created:?}"
    );
    let sync_now = test_now();
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: device.id.clone(),
            manifest_token: Some(device_manifest.token.clone()),
            status_token: None,
            statuses: None,
            facts: DeviceFacts::default(),
            command_acks: Vec::new(),
            last_error: None,
            now: sync_now,
        })
        .await);

    let counts = ok(depot
        .android_cleanup(now, now.add_days(1), now.add_days(-1))
        .await);
    assert!(counts.manifests >= 1);

    let device_manifest_token = device_manifest.token.clone();
    assert_eq!(
        ok(depot.manifest_get(&tenant, &unref_manifest.token).await),
        None
    );
    assert_eq!(
        ok(depot
            .manifest_get(&tenant, &deployment_manifest.token)
            .await),
        Some(deployment_manifest)
    );
    assert_eq!(
        ok(depot.manifest_get(&tenant, &device_manifest.token).await),
        Some(device_manifest)
    );
    let cleaned_device = some(
        ok(depot.device_get(&tenant, &device.id).await),
        "cleaned device",
    );
    assert_eq!(cleaned_device.manifest_token, Some(device_manifest_token));
}

async fn test_android_deployment_wakes(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Android Deployment Wakes").await;
    let device_a = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let device_b = create_enrolled_device(depot, &tenant, ManagementMode::DeviceOwner).await;
    let owner = email("android-deployment-wakes");
    let actor = account(&owner);
    let make_deployment = |config: Sha256| NewDeployment {
        config,
        message: None,
        secrets: Vec::new(),
        android_manifest: None,
        warnings: vec![],
    };
    let dep1 = expect!(depot
        .deployment_create(&tenant, make_deployment(sha("android-wake-1")), &actor), DeploymentCreate::Created(deployment) => deployment);
    let dep2 = expect!(depot
        .deployment_create(&tenant, make_deployment(sha("android-wake-2")), &actor), DeploymentCreate::Created(deployment) => deployment);

    let base = ok(depot.wake_latest_id().await);
    expect!(depot
        .deployment_approve(&tenant, dep1.version, &actor, plan(false, Vec::new(), None)), DeploymentApprove::Approved(_) => {});
    let wakes_a = ok(depot.wake_list_after(&device_a.id, base, 200).await);
    assert_eq!(wakes_a.len(), 1);
    assert_eq!(wakes_a[0].reason, WakeReason::DesiredStateChanged);
    let wakes_b = ok(depot.wake_list_after(&device_b.id, base, 200).await);
    assert_eq!(wakes_b.len(), 1);
    assert_eq!(wakes_b[0].reason, WakeReason::DesiredStateChanged);
    let after_approve_a = wakes_a[0].id;
    let after_approve_b = wakes_b[0].id;

    expect!(depot
        .deployment_approve(&tenant, dep2.version, &actor, plan(true, Vec::new(), None)), DeploymentApprove::Approved(_) => {});
    let wakes_a2 = ok(depot
        .wake_list_after(&device_a.id, after_approve_a, 200)
        .await);
    assert_eq!(wakes_a2.len(), 1);
    assert_eq!(wakes_a2[0].reason, WakeReason::DesiredStateChanged);
    let wakes_b2 = ok(depot
        .wake_list_after(&device_b.id, after_approve_b, 200)
        .await);
    assert_eq!(wakes_b2.len(), 1);
    assert_eq!(wakes_b2[0].reason, WakeReason::DesiredStateChanged);
    let after_force_a = wakes_a2[0].id;
    let after_force_b = wakes_b2[0].id;

    expect!(depot
        .deployment_approve(&tenant, dep1.version, &actor, plan(false, Vec::new(), None)), DeploymentApprove::Approved(_) => {});
    let wakes_a3 = ok(depot
        .wake_list_after(&device_a.id, after_force_a, 200)
        .await);
    assert_eq!(wakes_a3.len(), 1);
    assert_eq!(wakes_a3[0].reason, WakeReason::DesiredStateChanged);
    let wakes_b3 = ok(depot
        .wake_list_after(&device_b.id, after_force_b, 200)
        .await);
    assert_eq!(wakes_b3.len(), 1);
    assert_eq!(wakes_b3[0].reason, WakeReason::DesiredStateChanged);
    let after_promote_a = wakes_a3[0].id;

    assert_eq!(
        ok(depot
            .deployment_approve(&tenant, dep1.version, &actor, plan(false, Vec::new(), None))
            .await),
        DeploymentApprove::AlreadyActive
    );
    assert!(
        ok(depot
            .wake_list_after(&device_a.id, after_promote_a, 200)
            .await)
        .is_empty()
    );
}

fn apple_timestamp(value: &str) -> Timestamp {
    match Timestamp::parse(value) {
        Ok(timestamp) => timestamp,
        Err(error) => panic!("invalid test timestamp: {error}"),
    }
}

fn apple_binding() -> AppleCertificateBinding {
    AppleCertificateBinding {
        enrolled_user: None,
        udid: "UDID-BOUND".to_owned(),
        serial_number: "SER-BOUND".to_owned(),
    }
}

/// Authenticate `udid` as a new or known device through `APPLE_LINK`, with
/// serial number `SER-{udid}` and no device limit.
fn apple_input(
    tenant: &TenantId,
    udid: &str,
    certificate_id: &str,
    now: Timestamp,
) -> AppleAuthenticateInput {
    AppleAuthenticateInput {
        tenant_id: tenant.clone(),
        new_device_id: format!("apd-{}", new_id::<TenantId>()),
        udid: udid.to_owned(),
        certificate_id: certificate_id.to_owned(),
        tenant_max_devices: None,
        device_name: None,
        model: None,
        model_identifier: None,
        product_name: None,
        os_version: None,
        build_version: None,
        serial_number: Some(format!("SER-{udid}")),
        now,
    }
}

/// Send `input`, first issuing its certificate if it does not exist.
async fn apple_authenticate(
    depot: &Depot,
    input: AppleAuthenticateInput,
) -> AppleAuthenticateOutcome {
    if ok(depot
        .apple_certificate_get(&input.tenant_id, &input.certificate_id)
        .await)
    .is_none()
    {
        ok(depot
            .apple_certificate_create(NewAppleIssuedCertificate {
                id: input.certificate_id.clone(),
                tenant_id: input.tenant_id.clone(),
                device_id: None,
                serial: format!("apple-serial-{}", new_id::<TenantId>()),
                issuer_id: "apple-issuer".to_owned(),
                certificate_chain_pem: "chain".to_owned(),
                issued_at: input.now,
                expires_at: input.now.add_days(365),
                binding: apple_binding(),
            })
            .await);
    }
    ok(depot.apple_device_authenticate(input).await)
}

async fn apple_authenticated(depot: &Depot, input: AppleAuthenticateInput) -> AppleDeviceRecord {
    match apple_authenticate(depot, input).await {
        AppleAuthenticateOutcome::Authenticated(device) => *device,
        other => panic!("Apple device was not authenticated: {other:?}"),
    }
}

fn unique_certificate() -> String {
    format!("apple-cert-{}", new_id::<TenantId>())
}

async fn test_apple(depot: &Depot) {
    test_apple_devices(depot).await;
    test_apple_certificate_stays_with_its_device(depot).await;
    test_apple_device_limits(depot).await;
    test_tenant_services_allowance(depot).await;
    test_apple_ca_certs(depot).await;
    test_apple_commands(depot).await;
    test_apple_command_not_now(depot).await;
    test_apple_apns_requests(depot).await;
    test_apple_purge(depot).await;
}

async fn test_apple_certificate_stays_with_its_device(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Apple Certificate Binding").await;
    let now = test_now();
    let certificate = unique_certificate();
    let first = apple_authenticated(depot, apple_input(&tenant, "UDID-A", &certificate, now)).await;

    assert_eq!(
        apple_authenticate(depot, apple_input(&tenant, "UDID-B", &certificate, now)).await,
        AppleAuthenticateOutcome::CertificateBoundToAnotherDevice
    );
    let resent =
        apple_authenticated(depot, apple_input(&tenant, "UDID-A", &certificate, now)).await;
    assert_eq!(resent.id, first.id);

    let mut other_serial = apple_input(&tenant, "UDID-A", &unique_certificate(), now);
    other_serial.serial_number = Some("SER-OTHER".to_owned());
    assert_eq!(
        apple_authenticate(depot, other_serial).await,
        AppleAuthenticateOutcome::SerialNumberMismatch
    );
    let renewed_certificate = unique_certificate();
    let reenrolled = apple_authenticated(
        depot,
        apple_input(&tenant, "UDID-A", &renewed_certificate, now),
    )
    .await;
    assert_eq!(reenrolled.id, first.id);
    assert_eq!(reenrolled.certificate_id, Some(renewed_certificate));
}

async fn test_tenant_services_allowance(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Services Allowance").await;
    assert_eq!(
        ok(depot.tenant_record(&tenant).await).and_then(|record| record.services_allowance),
        None
    );
    let allowance = r#"{"allowed_devices":5,"free_devices":5,"valid_until":10}"#;
    assert!(ok(depot
        .tenant_services_allowance_set(&tenant, allowance)
        .await));
    assert_eq!(
        ok(depot.tenant_record(&tenant).await)
            .and_then(|record| record.services_allowance)
            .as_deref(),
        Some(allowance)
    );
    let missing = new_id::<TenantId>();
    assert!(!ok(depot
        .tenant_services_allowance_set(&missing, "{}")
        .await));
    assert_eq!(ok(depot.tenant_record(&missing).await), None);
}

async fn test_apple_device_limits(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Apple Device Limits").await;
    let now = test_now();
    let through = |udid: &str| {
        let mut input = apple_input(&tenant, udid, &unique_certificate(), now);
        input.tenant_max_devices = Some(2);
        input
    };

    let first = apple_authenticated(depot, through("LIMIT-1")).await;
    apple_authenticated(depot, through("LIMIT-2")).await;
    assert_eq!(
        apple_authenticate(depot, through("LIMIT-3")).await,
        AppleAuthenticateOutcome::DeviceLimitReached
    );

    ok(depot.apple_device_checkout(&tenant, &first.id, now).await);
    apple_authenticated(depot, through("LIMIT-3")).await;
}

async fn test_apple_devices(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Apple Devices").await;
    let now = apple_timestamp("2026-03-01T00:00:00Z");

    let cert = ok(depot
        .apple_certificate_create(NewAppleIssuedCertificate {
            id: "apple-cert-device-1".to_owned(),
            tenant_id: tenant.clone(),
            device_id: None,
            serial: format!("apple-serial-{}", new_id::<TenantId>()),
            issuer_id: "apple-issuer".to_owned(),
            certificate_chain_pem: "-----BEGIN CERTIFICATE-----\ntest\n-----END CERTIFICATE-----"
                .to_owned(),
            issued_at: now,
            expires_at: now.add_days(365),
            binding: apple_binding(),
        })
        .await);
    assert_eq!(cert.device_id, None);
    assert_eq!(cert.revoked_at, None);

    let first = apple_authenticated(
        depot,
        AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: "apple-dev-1".to_owned(),
            udid: "UDID-APPLE-1".to_owned(),
            certificate_id: cert.id.clone(),
            tenant_max_devices: None,
            device_name: Some("Bob iPad".to_owned()),
            model: Some("iPad14,3".to_owned()),
            model_identifier: Some("iPad14,3".to_owned()),
            product_name: Some("iPad Pro".to_owned()),
            os_version: Some("18.1".to_owned()),
            build_version: Some("22B83".to_owned()),
            serial_number: Some("SER-ONE".to_owned()),
            now,
        },
    )
    .await;
    assert_eq!(first.id, "apple-dev-1");
    assert_eq!(first.tenant_id, tenant);
    assert_eq!(first.udid, "UDID-APPLE-1");
    assert_eq!(first.serial_number, Some("SER-ONE".to_owned()));
    assert_eq!(first.device_name, Some("Bob iPad".to_owned()));
    assert_eq!(first.model, Some("iPad14,3".to_owned()));
    assert_eq!(first.model_identifier, Some("iPad14,3".to_owned()));
    assert_eq!(first.product_name, Some("iPad Pro".to_owned()));
    assert_eq!(first.os_version, Some("18.1".to_owned()));
    assert_eq!(first.build_version, Some("22B83".to_owned()));
    assert_eq!(first.supervised, None);
    assert_eq!(first.state, AppleDeviceState::Enrolling);
    assert_eq!(first.certificate_id, Some(cert.id.clone()));
    assert_eq!(first.topic, None);
    assert_eq!(first.push_token, None);
    assert_eq!(first.push_magic, None);
    assert_eq!(first.unlock_token, None);
    assert_eq!(first.bootstrap_token, None);
    let first_facts: serde_json::Value =
        serde_json::from_str(&first.facts).expect("first Apple device facts");
    assert_eq!(first_facts["product_name"], "iPad Pro");
    assert_eq!(first_facts["os_version"], "18.1");
    assert_eq!(first_facts["model_identifier"], "iPad14,3");
    assert_eq!(first_facts["build_version"], "22B83");
    assert_eq!(first.manifest_token, None);
    assert_eq!(first.last_check_in_at, Some(now));
    assert_eq!(first.enrolled_at, Some(now));
    assert_eq!(first.unenrolled_at, None);
    assert_eq!(first.created_at, now);

    let bound_cert = some(
        ok(depot.apple_certificate_get(&tenant, &cert.id).await),
        "bound certificate",
    );
    assert_eq!(bound_cert.device_id, Some("apple-dev-1".to_owned()));

    assert_eq!(
        ok(depot.apple_device_get(&tenant, "apple-dev-1").await),
        Some(first.clone())
    );
    assert_eq!(
        apple_search(depot, &tenant, "UDID-APPLE-1").await,
        [first.id.as_str()]
    );
    assert_eq!(
        ok(depot.apple_device_get_by_certificate(&cert.id).await),
        Some(first.clone())
    );
    assert_eq!(ok(depot.apple_device_get(&tenant, "missing").await), None);
    assert!(apple_search(depot, &tenant, "MISSING").await.is_empty());

    let now2 = now.add_minutes(1);
    let enrolled = some(
        ok(depot
            .apple_device_token_update(
                &tenant,
                "apple-dev-1",
                AppleTokenUpdateInput {
                    topic: "com.apple.mgmt.External.topic".to_owned(),
                    token: vec![1, 2, 3, 4],
                    push_magic: "magic-1".to_owned(),
                    unlock_token: Some(vec![9, 9, 9]),
                    awaiting_configuration: Some(false),
                    now: now2,
                },
            )
            .await),
        "token updated device",
    );
    assert_eq!(enrolled.state, AppleDeviceState::Enrolled);
    assert_eq!(enrolled.enrolled_at, Some(now2));
    assert_eq!(enrolled.last_check_in_at, Some(now2));
    assert_eq!(
        enrolled.topic,
        Some("com.apple.mgmt.External.topic".to_owned())
    );
    assert_eq!(enrolled.push_token, Some(vec![1, 2, 3, 4]));
    assert_eq!(enrolled.push_magic, Some("magic-1".to_owned()));
    assert_eq!(enrolled.unlock_token, Some(vec![9, 9, 9]));
    assert_eq!(enrolled.supervised, None);
    let now_supervised = now2.add_seconds(1);
    assert!(ok(depot
        .apple_device_set_supervised(&tenant, "apple-dev-1", true, now_supervised)
        .await));
    let supervised = some(
        ok(depot.apple_device_get(&tenant, "apple-dev-1").await),
        "supervised device",
    );
    assert_eq!(supervised.supervised, Some(true));
    assert_eq!(supervised.last_check_in_at, Some(now_supervised));
    assert!(ok(depot
        .apple_device_set_supervised(&tenant, "apple-dev-1", false, now_supervised)
        .await));
    assert_eq!(
        some(
            ok(depot.apple_device_get(&tenant, "apple-dev-1").await),
            "unsupervised device",
        )
        .supervised,
        Some(false)
    );
    assert!(!ok(depot
        .apple_device_set_supervised(&tenant, "missing", true, now_supervised)
        .await));
    assert_eq!(
        ok(depot
            .apple_device_token_update(
                &tenant,
                "missing",
                AppleTokenUpdateInput {
                    topic: "topic".to_owned(),
                    token: vec![1],
                    push_magic: "magic".to_owned(),
                    unlock_token: None,
                    awaiting_configuration: None,
                    now: now2,
                },
            )
            .await),
        None
    );

    let second = apple_authenticated(
        depot,
        AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: "apple-dev-2".to_owned(),
            udid: "UDID-APPLE-2".to_owned(),
            certificate_id: "cert-other".to_owned(),
            tenant_max_devices: None,
            device_name: Some("Alice Café iPhone".to_owned()),
            model: Some("iPhone15,2".to_owned()),
            model_identifier: None,
            product_name: Some("iPhone".to_owned()),
            os_version: Some("18.0".to_owned()),
            build_version: None,
            serial_number: Some("SER-ABC".to_owned()),
            now: now2,
        },
    )
    .await;
    assert_eq!(second.id, "apple-dev-2");
    assert_eq!(second.state, AppleDeviceState::Enrolling);
    assert_eq!(ok(depot.tenant_enrolled_device_count(&tenant).await), 2);

    let page1 = ok(depot
        .device_list_all(
            &tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Apple),
                mode: None,
                state: None,
                search: None,
                limit: 1,
                cursor: None,
            },
        )
        .await);
    assert_eq!(page1.items.len(), 1);
    assert_eq!(stored_device_id(&page1.items[0]).as_str(), "apple-dev-1");
    assert_eq!(
        page1.next_cursor,
        Some(DeviceId::new("apple-dev-1".to_owned()))
    );
    let page2 = ok(depot
        .device_list_all(
            &tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Apple),
                mode: None,
                state: None,
                search: None,
                limit: 1,
                cursor: page1.next_cursor.clone(),
            },
        )
        .await);
    assert_eq!(page2.items.len(), 1);
    assert_eq!(stored_device_id(&page2.items[0]).as_str(), "apple-dev-2");
    assert_eq!(page2.next_cursor, None);

    let searched = ok(depot
        .device_list_all(
            &tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Apple),
                mode: None,
                state: None,
                search: Some("aLiCe".to_owned()),
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert_eq!(searched.items.len(), 1);
    assert_eq!(stored_device_id(&searched.items[0]).as_str(), "apple-dev-2");
    let searched_serial = ok(depot
        .device_list_all(
            &tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Apple),
                mode: None,
                state: None,
                search: Some("ser-abc".to_owned()),
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert_eq!(searched_serial.items.len(), 1);
    assert_eq!(
        stored_device_id(&searched_serial.items[0]).as_str(),
        "apple-dev-2"
    );
    let searched_unicode = ok(depot
        .device_list_all(
            &tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Apple),
                mode: None,
                state: None,
                search: Some("CAFÉ".to_owned()),
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert_eq!(searched_unicode.items.len(), 1);
    assert_eq!(
        stored_device_id(&searched_unicode.items[0]).as_str(),
        "apple-dev-2"
    );
    let enrolling = ok(depot
        .device_list_all(
            &tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Apple),
                mode: None,
                state: Some(DeviceState::Enrolling),
                search: None,
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert_eq!(enrolling.items.len(), 1);
    assert_eq!(
        stored_device_id(&enrolling.items[0]).as_str(),
        "apple-dev-2"
    );
    let enrolled_list = ok(depot
        .device_list_all(
            &tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Apple),
                mode: None,
                state: Some(DeviceState::Enrolled),
                search: None,
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert_eq!(enrolled_list.items.len(), 1);
    assert_eq!(
        stored_device_id(&enrolled_list.items[0]).as_str(),
        "apple-dev-1"
    );

    let now3 = now.add_minutes(3);
    assert!(ok(depot
        .apple_device_set_bootstrap_token(&tenant, "apple-dev-1", Some(vec![7, 8]), now3)
        .await));
    let updated = some(
        ok(depot.apple_device_get(&tenant, "apple-dev-1").await),
        "bootstrap device",
    );
    assert_eq!(updated.bootstrap_token, Some(vec![7, 8]));
    assert_eq!(updated.last_check_in_at, Some(now3));
    assert!(!ok(depot
        .apple_device_set_bootstrap_token(&tenant, "missing", Some(vec![7]), now3)
        .await));
    assert!(ok(depot
        .apple_device_set_bootstrap_token(&tenant, "apple-dev-1", None, now3)
        .await));
    assert_eq!(
        some(
            ok(depot.apple_device_get(&tenant, "apple-dev-1").await),
            "device"
        )
        .bootstrap_token,
        None
    );

    let now4 = now.add_minutes(4);
    let manifest = sha("apple-manifest-1");
    assert!(ok(depot
        .apple_device_set_facts(
            &tenant,
            "apple-dev-1",
            "{\"os\":\"18.1\"}",
            Some(&manifest),
            now4
        )
        .await));
    let updated = some(
        ok(depot.apple_device_get(&tenant, "apple-dev-1").await),
        "facts device",
    );
    let updated_facts: serde_json::Value =
        serde_json::from_str(&updated.facts).expect("updated Apple device facts");
    assert_eq!(updated_facts["os"], "18.1");
    assert_eq!(updated_facts["product_name"], "iPad Pro");
    assert_eq!(updated_facts["model_identifier"], "iPad14,3");
    assert_eq!(updated.manifest_token, Some(manifest.clone()));
    assert_eq!(updated.last_check_in_at, Some(now4));
    assert!(!ok(depot
        .apple_device_set_facts(&tenant, "missing", "{}", None, now4)
        .await));

    let now5 = now.add_minutes(5);
    let manifest2 = sha("apple-manifest-2");
    assert!(ok(depot
        .apple_device_set_manifest(&tenant, "apple-dev-1", &manifest2, now5)
        .await));
    assert_eq!(
        some(
            ok(depot.apple_device_get(&tenant, "apple-dev-1").await),
            "device"
        )
        .manifest_token,
        Some(manifest2.clone())
    );
    assert!(!ok(depot
        .apple_device_set_manifest(&tenant, "missing", &manifest2, now5)
        .await));

    assert!(ok(depot
        .apple_device_clear_push(&tenant, "apple-dev-1")
        .await));
    let cleared = some(
        ok(depot.apple_device_get(&tenant, "apple-dev-1").await),
        "cleared device",
    );
    assert_eq!(cleared.topic, None);
    assert_eq!(cleared.push_token, None);
    assert_eq!(cleared.push_magic, None);
    assert_eq!(cleared.unlock_token, Some(vec![9, 9, 9]));
    assert!(!ok(depot.apple_device_clear_push(&tenant, "missing").await));

    let now7 = now.add_minutes(7);
    let unenrolling = expect!(depot
        .apple_device_set_state(&tenant, "apple-dev-1", AppleDeviceState::Unenrolling, now7), AppleDeviceStateUpdate::Updated(device) => device);
    assert_eq!(unenrolling.state, AppleDeviceState::Unenrolling);
    assert_eq!(unenrolling.unenrolled_at, None);
    let now8 = now.add_minutes(8);
    let unenrolled = expect!(depot
        .apple_device_set_state(&tenant, "apple-dev-1", AppleDeviceState::Unenrolled, now8), AppleDeviceStateUpdate::Updated(device) => device);
    assert_eq!(unenrolled.state, AppleDeviceState::Unenrolled);
    assert_eq!(unenrolled.unenrolled_at, Some(now8));
    assert_eq!(
        ok(depot
            .apple_device_set_state(&tenant, "missing", AppleDeviceState::Revoked, now8)
            .await),
        AppleDeviceStateUpdate::NotFound
    );
    assert!(matches!(
        ok(depot
            .apple_device_set_state(&tenant, "apple-dev-1", AppleDeviceState::Revoked, now8)
            .await),
        AppleDeviceStateUpdate::InvalidTransition(device)
            if device.state == AppleDeviceState::Unenrolled
    ));

    let checked_out = some(
        ok(depot
            .apple_device_checkout(&tenant, "apple-dev-2", now8)
            .await),
        "checked out device",
    );
    assert_eq!(checked_out.state, AppleDeviceState::Unenrolled);
    assert_eq!(checked_out.unenrolled_at, Some(now8));
    assert_eq!(checked_out.last_check_in_at, Some(now8));
    assert_eq!(checked_out.topic, None);
    assert_eq!(ok(depot.tenant_enrolled_device_count(&tenant).await), 0);
    assert_eq!(
        ok(depot.apple_device_checkout(&tenant, "missing", now8).await),
        None
    );

    let now9 = now.add_minutes(9);
    let reauthenticated = apple_authenticated(
        depot,
        AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: "should-not-be-used".to_owned(),
            udid: "UDID-APPLE-1".to_owned(),
            certificate_id: "cert-reenroll".to_owned(),
            tenant_max_devices: None,
            device_name: Some("Bob iPad 2".to_owned()),
            model: Some("iPad14,3".to_owned()),
            model_identifier: None,
            product_name: None,
            os_version: Some("18.2".to_owned()),
            build_version: None,
            serial_number: Some("SER-ONE".to_owned()),
            now: now9,
        },
    )
    .await;
    assert_eq!(reauthenticated.id, "apple-dev-1");
    assert_eq!(reauthenticated.created_at, now);
    assert_eq!(reauthenticated.state, AppleDeviceState::Enrolling);
    assert_eq!(
        reauthenticated.certificate_id,
        Some("cert-reenroll".to_owned())
    );
    assert_eq!(reauthenticated.device_name, Some("Bob iPad 2".to_owned()));
    assert_eq!(reauthenticated.os_version, Some("18.2".to_owned()));
    assert_eq!(reauthenticated.model_identifier, None);
    assert_eq!(reauthenticated.product_name, None);
    let reauthenticated_facts: serde_json::Value =
        serde_json::from_str(&reauthenticated.facts).expect("reauthenticated Apple device facts");
    assert_eq!(reauthenticated_facts["os_version"], "18.2");
    assert_eq!(
        reauthenticated_facts["product_name"],
        serde_json::Value::Null
    );
    assert_eq!(reauthenticated.manifest_token, None);
    assert_eq!(reauthenticated.topic, None);
    assert_eq!(reauthenticated.push_token, None);
    assert_eq!(reauthenticated.push_magic, None);
    assert_eq!(reauthenticated.unlock_token, None);
    assert_eq!(reauthenticated.bootstrap_token, None);
    assert_eq!(reauthenticated.enrolled_at, Some(now9));
    assert_eq!(reauthenticated.unenrolled_at, None);
    assert_eq!(reauthenticated.last_check_in_at, Some(now9));
    let checked_out1 = some(
        ok(depot
            .apple_device_checkout(&tenant, "apple-dev-1", now.add_minutes(10))
            .await),
        "checked out first device",
    );
    assert_eq!(checked_out1.state, AppleDeviceState::Unenrolled);

    let channel_time = now.add_minutes(20);
    let channel = ok(depot
        .apple_user_channel_upsert(NewAppleUserChannel {
            tenant_id: tenant.clone(),
            device_id: "apple-dev-1".to_owned(),
            user_id: "user-1".to_owned(),
            user_short_name: Some("bob".to_owned()),
            user_long_name: Some("Bob iPad".to_owned()),
            topic: Some("com.apple.mgmt.User.topic".to_owned()),
            push_token: Some(vec![5, 6]),
            push_magic: Some("user-magic".to_owned()),
            configured: false,
            now: channel_time,
        })
        .await);
    assert_eq!(channel.tenant_id, tenant);
    assert_eq!(channel.device_id, "apple-dev-1");
    assert_eq!(channel.user_id, "user-1");
    assert_eq!(channel.user_short_name, Some("bob".to_owned()));
    assert_eq!(channel.user_long_name, Some("Bob iPad".to_owned()));
    assert_eq!(channel.topic, Some("com.apple.mgmt.User.topic".to_owned()));
    assert_eq!(channel.push_token, Some(vec![5, 6]));
    assert_eq!(channel.push_magic, Some("user-magic".to_owned()));
    assert!(!channel.configured);
    assert_eq!(channel.created_at, channel_time);
    assert_eq!(channel.updated_at, channel_time);

    let channel_time2 = channel_time.add_minutes(1);
    let updated_channel = ok(depot
        .apple_user_channel_upsert(NewAppleUserChannel {
            tenant_id: tenant.clone(),
            device_id: "apple-dev-1".to_owned(),
            user_id: "user-1".to_owned(),
            user_short_name: Some("bobby".to_owned()),
            user_long_name: Some("Bob iPad 2".to_owned()),
            topic: Some("com.apple.mgmt.User.topic2".to_owned()),
            push_token: Some(vec![5, 6, 7]),
            push_magic: Some("user-magic-2".to_owned()),
            configured: true,
            now: channel_time2,
        })
        .await);
    assert_eq!(updated_channel.created_at, channel_time);
    assert_eq!(updated_channel.updated_at, channel_time2);
    assert_eq!(updated_channel.user_short_name, Some("bobby".to_owned()));
    assert_eq!(
        updated_channel.user_long_name,
        Some("Bob iPad 2".to_owned())
    );
    assert_eq!(
        updated_channel.topic,
        Some("com.apple.mgmt.User.topic2".to_owned())
    );
    assert_eq!(updated_channel.push_token, Some(vec![5, 6, 7]));
    assert_eq!(updated_channel.push_magic, Some("user-magic-2".to_owned()));
    assert!(updated_channel.configured);

    ok(depot
        .apple_user_channel_upsert(NewAppleUserChannel {
            tenant_id: tenant.clone(),
            device_id: "apple-dev-1".to_owned(),
            user_id: "user-2".to_owned(),
            user_short_name: Some("alice".to_owned()),
            user_long_name: None,
            topic: None,
            push_token: None,
            push_magic: None,
            configured: false,
            now: channel_time2,
        })
        .await);
    let channels = ok(depot.apple_user_channel_list(&tenant, "apple-dev-1").await);
    assert_eq!(channels.len(), 2);
    assert_eq!(channels[0].user_id, "user-1");
    assert_eq!(channels[1].user_id, "user-2");
    assert!(ok(depot
        .apple_user_channel_clear_push(&tenant, "apple-dev-1", "user-1")
        .await));
    let cleared_channel = some(
        ok(depot.apple_user_channel_list(&tenant, "apple-dev-1").await)
            .into_iter()
            .find(|channel| channel.user_id == "user-1"),
        "cleared channel",
    );
    assert_eq!(cleared_channel.topic, None);
    assert_eq!(cleared_channel.push_token, None);
    assert_eq!(cleared_channel.push_magic, None);
    assert!(cleared_channel.configured);
    assert!(!ok(depot
        .apple_user_channel_clear_push(&tenant, "apple-dev-1", "missing")
        .await));
}

async fn test_apple_ca_certs(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Apple CA").await;
    let now = apple_timestamp("2026-03-03T00:00:00Z");
    assert_eq!(ok(depot.apple_ca_current(&tenant).await), None);
    assert!(ok(depot.apple_ca_history(&tenant).await).is_empty());

    let first = ok(depot
        .apple_ca_add(NewAppleCa {
            tenant_id: tenant.clone(),
            issuer_id: "issuer-1".to_owned(),
            generation: 1,
            cert_pem: "-----BEGIN CERTIFICATE-----\nca1\n-----END CERTIFICATE-----".to_owned(),
            key_storage_key: "apple-ca-key-1".to_owned(),
            created_at: now,
            not_after: now.add_days(365),
        })
        .await);
    assert_eq!(first.generation, 1);
    assert!(first.is_current);
    assert_eq!(first.retired_at, None);
    assert_eq!(
        ok(depot.apple_ca_current(&tenant).await),
        Some(first.clone())
    );

    let now2 = now.add_days(30);
    let second = ok(depot
        .apple_ca_add(NewAppleCa {
            tenant_id: tenant.clone(),
            issuer_id: "issuer-2".to_owned(),
            generation: 2,
            cert_pem: "-----BEGIN CERTIFICATE-----\nca2\n-----END CERTIFICATE-----".to_owned(),
            key_storage_key: "apple-ca-key-2".to_owned(),
            created_at: now2,
            not_after: now2.add_days(365),
        })
        .await);
    assert_eq!(second.generation, 2);
    assert!(second.is_current);
    assert_eq!(second.retired_at, None);
    assert_eq!(
        ok(depot.apple_ca_current(&tenant).await),
        Some(second.clone())
    );
    let history = ok(depot.apple_ca_history(&tenant).await);
    assert_eq!(history.len(), 2);
    assert_eq!(history[0], second);
    assert_eq!(history[1].generation, 1);
    assert!(!history[1].is_current);
    assert_eq!(history[1].retired_at, Some(now2));

    let serial = format!("apple-cert-serial-{}", new_id::<TenantId>());
    let certificate = ok(depot
        .apple_certificate_create(NewAppleIssuedCertificate {
            id: "apple-cert-1".to_owned(),
            tenant_id: tenant.clone(),
            device_id: Some("apple-device-a".to_owned()),
            serial: serial.clone(),
            issuer_id: "issuer-2".to_owned(),
            certificate_chain_pem: "-----BEGIN CERTIFICATE-----\ndev\n-----END CERTIFICATE-----"
                .to_owned(),
            issued_at: now2,
            expires_at: now2.add_days(90),
            binding: apple_binding(),
        })
        .await);
    assert_eq!(certificate.device_id, Some("apple-device-a".to_owned()));
    assert_eq!(certificate.revoked_at, None);
    assert_eq!(
        ok(depot.apple_certificate_find_by_serial(&serial).await),
        Some(certificate.clone())
    );
    assert_eq!(
        ok(depot
            .apple_certificate_find_by_serial("missing-serial")
            .await),
        None
    );
    assert_eq!(
        ok(depot.apple_certificate_get(&tenant, "apple-cert-1").await),
        Some(certificate.clone())
    );
    assert_eq!(
        ok(depot.apple_certificate_get(&tenant, "missing").await),
        None
    );

    let now3 = now2.add_days(1);
    assert_eq!(
        ok(depot
            .apple_certificate_revoke_for_device(&tenant, "apple-device-a", now3)
            .await),
        1
    );
    assert_eq!(
        ok(depot
            .apple_certificate_revoke_for_device(&tenant, "apple-device-a", now3)
            .await),
        0
    );
    let revoked = some(
        ok(depot.apple_certificate_get(&tenant, "apple-cert-1").await),
        "revoked certificate",
    );
    assert_eq!(revoked.revoked_at, Some(now3));
    assert_eq!(
        ok(depot
            .apple_certificate_revoke_for_device(&tenant, "other-device", now3)
            .await),
        0
    );
}

async fn test_apple_commands(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Apple Commands").await;
    let now = apple_timestamp("2026-03-04T00:00:00Z");
    let device_id = "apple-device-commands";

    let first = ok(depot
        .apple_command_queue(NewAppleCommand {
            id: "apple-cmd-1".to_owned(),
            tenant_id: tenant.clone(),
            device_id: device_id.to_owned(),
            user_id: None,
            command_type: "InstalledApplicationList".to_owned(),
            payload: "{}".to_owned(),
            created_at: now,
        })
        .await);
    assert_eq!(first.state, mttx_depot::AppleCommandStatus::Queued);
    assert_eq!(first.delivered_at, None);
    assert_eq!(first.acknowledged_at, None);
    assert_eq!(first.result, None);

    let user_command = ok(depot
        .apple_command_queue(NewAppleCommand {
            id: "apple-cmd-user".to_owned(),
            tenant_id: tenant.clone(),
            device_id: device_id.to_owned(),
            user_id: Some("user-1".to_owned()),
            command_type: "UserList".to_owned(),
            payload: "{}".to_owned(),
            created_at: now.add_seconds(-1),
        })
        .await);
    assert_eq!(user_command.user_id, Some("user-1".to_owned()));

    let second = ok(depot
        .apple_command_queue(NewAppleCommand {
            id: "apple-cmd-2".to_owned(),
            tenant_id: tenant.clone(),
            device_id: device_id.to_owned(),
            user_id: None,
            command_type: "DeviceInformation".to_owned(),
            payload: "{\"queries\":[]}".to_owned(),
            created_at: now.add_seconds(1),
        })
        .await);
    assert_eq!(second.id, "apple-cmd-2");

    let now2 = now.add_minutes(1);
    let delivered = some(
        ok(depot.apple_command_next(&tenant, device_id, now2).await),
        "first delivered command",
    );
    assert_eq!(delivered.id, "apple-cmd-1");
    assert_eq!(delivered.state, mttx_depot::AppleCommandStatus::Delivered);
    assert_eq!(delivered.delivered_at, Some(now2));
    assert_eq!(delivered.acknowledged_at, None);
    assert_eq!(
        ok(depot.apple_command_next(&tenant, device_id, now2).await).map(|command| command.id),
        Some("apple-cmd-2".to_owned())
    );
    assert_eq!(
        ok(depot.apple_command_next(&tenant, device_id, now2).await),
        None
    );

    let now3 = now.add_minutes(2);
    assert!(ok(depot
        .apple_command_complete(
            &tenant,
            "apple-cmd-1",
            "acknowledged",
            Some("{\"ok\":true}"),
            now3
        )
        .await));
    assert!(!ok(depot
        .apple_command_complete(
            &tenant,
            "apple-cmd-1",
            "acknowledged",
            Some("{\"ok\":true}"),
            now3
        )
        .await));
    assert!(!ok(depot
        .apple_command_complete(&tenant, "missing", "acknowledged", None, now3)
        .await));

    let listed = ok(depot.apple_command_list(&tenant, device_id).await);
    assert_eq!(listed.len(), 3);
    assert_eq!(listed[0].id, "apple-cmd-user");
    assert_eq!(listed[1].id, "apple-cmd-1");
    assert_eq!(listed[2].id, "apple-cmd-2");
    assert_eq!(listed[1].state, mttx_depot::AppleCommandStatus::Done);
    assert_eq!(listed[1].acknowledged_at, Some(now3));
    assert_eq!(listed[1].result, Some("{\"ok\":true}".to_owned()));
    assert_eq!(listed[2].state, mttx_depot::AppleCommandStatus::Delivered);
}

async fn test_apple_command_not_now(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Apple Command NotNow").await;
    let actor = actor_for(email("notnow-actor"));
    let now = test_now();
    let device = apple_authenticated(
        depot,
        AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: "apple-notnow-device".to_owned(),
            udid: "UDID-NOTNOW".to_owned(),
            certificate_id: "cert-notnow".to_owned(),
            tenant_max_devices: None,
            device_name: None,
            model: None,
            model_identifier: None,
            product_name: None,
            os_version: None,
            build_version: None,
            serial_number: None,
            now,
        },
    )
    .await;
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-apple-notnow",
                &device.id,
                "restart",
                now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .apple_command_queue(NewAppleCommand {
            id: "act-apple-notnow".to_owned(),
            tenant_id: tenant.clone(),
            device_id: device.id.clone(),
            user_id: None,
            command_type: "restart".to_owned(),
            payload: "{}".to_owned(),
            created_at: now,
        })
        .await);

    let delivered = some(
        ok(depot
            .apple_command_next(&tenant, &device.id, now.add_seconds(1))
            .await),
        "initial delivery",
    );
    assert_eq!(delivered.state, mttx_depot::AppleCommandStatus::Delivered);

    assert!(ok(depot
        .apple_command_complete(
            &tenant,
            "act-apple-notnow",
            "NotNow",
            Some("[]"),
            now.add_seconds(2),
        )
        .await));

    let command = some(
        ok(depot.apple_command_list(&tenant, &device.id).await)
            .into_iter()
            .find(|command| command.id == "act-apple-notnow"),
        "NotNow command",
    );
    assert_eq!(command.state, mttx_depot::AppleCommandStatus::Queued);
    assert_eq!(command.acknowledged_at, None);
    assert_eq!(command.result, None);

    let action = some(
        ok(depot
            .device_action_get(&tenant, &device.id, "act-apple-notnow")
            .await),
        "NotNow action",
    );
    assert_eq!(action.delivered_at, Some(now.add_seconds(1)));
    assert_eq!(action.acknowledged_at, None);
    assert_eq!(action.completed_at, None);
    assert_eq!(action.failed_at, None);
    assert_eq!(action.error, None);

    let redelivered = some(
        ok(depot
            .apple_command_next(&tenant, &device.id, now.add_seconds(3))
            .await),
        "redelivered command",
    );
    assert_eq!(redelivered.id, "act-apple-notnow");
    assert_eq!(redelivered.state, mttx_depot::AppleCommandStatus::Delivered);
    assert_eq!(redelivered.delivered_at, Some(now.add_seconds(3)));

    assert!(ok(depot
        .apple_command_complete(
            &tenant,
            "act-apple-notnow",
            "Acknowledged",
            Some("{}"),
            now.add_seconds(4),
        )
        .await));
    let completed_action = some(
        ok(depot
            .device_action_get(&tenant, &device.id, "act-apple-notnow")
            .await),
        "completed action",
    );
    assert_eq!(completed_action.acknowledged_at, Some(now.add_seconds(4)));
    assert_eq!(completed_action.completed_at, Some(now.add_seconds(4)));
    assert_eq!(completed_action.failed_at, None);
}

async fn test_apple_apns_requests(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Apple APNs").await;
    let now = apple_timestamp("2026-03-05T00:00:00Z");
    let creator = account(&email("apple-apns-creator"));
    let created = ok(depot
        .apple_apns_request_create(NewAppleApnsRequest {
            id: "apple-apns-1".to_owned(),
            tenant_id: tenant.clone(),
            apple_id: "apple-id-1".to_owned(),
            encrypted_key: "encrypted-key".to_owned(),
            csr_der: vec![0x30, 0x82, 0x01],
            plist: vec![0x42],
            created_by: creator.clone(),
            created_at: now,
        })
        .await);
    assert_eq!(
        created.state,
        ApnsState::Signed {
            csr_der: vec![0x30, 0x82, 0x01],
            plist: vec![0x42],
        }
    );
    assert_eq!(created.created_by, creator);
    assert_eq!(
        ok(depot.apple_apns_request_list(&tenant).await),
        vec![created.clone()]
    );

    let importer = account(&email("apple-apns-importer"));
    let certificate = ApnsCertificate {
        certificate_pem: "-----BEGIN CERTIFICATE-----".to_owned(),
        topic: "com.apple.mgmt.External.topic".to_owned(),
        fingerprint: "fingerprint-1".to_owned(),
        not_before: now.add_days(-1),
        not_after: now.add_days(364),
        imported_by: importer.clone(),
        imported_at: now.add_minutes(3),
    };
    assert_eq!(
        ok(depot
            .apple_apns_import(
                &tenant,
                ApnsImportSource::Pending {
                    id: "missing".to_owned()
                },
                certificate.clone(),
            )
            .await),
        None
    );
    assert_eq!(
        ok(depot
            .apple_apns_import(
                &new_id::<TenantId>(),
                ApnsImportSource::Pending {
                    id: "apple-apns-1".to_owned()
                },
                certificate.clone(),
            )
            .await),
        None
    );
    let imported = some(
        ok(depot
            .apple_apns_import(
                &tenant,
                ApnsImportSource::Pending {
                    id: "apple-apns-1".to_owned(),
                },
                certificate.clone(),
            )
            .await),
        "imported APNs request",
    );
    assert_eq!(imported.id, "apple-apns-1");
    assert_eq!(imported.state, ApnsState::Imported(certificate.clone()));
    assert_eq!(
        ok(depot
            .apple_apns_import(
                &tenant,
                ApnsImportSource::Pending {
                    id: "apple-apns-1".to_owned()
                },
                certificate.clone(),
            )
            .await),
        None,
        "an imported request can't be imported again"
    );

    let own_key = ok(depot
        .apple_apns_import(
            &tenant,
            ApnsImportSource::OwnKey {
                id: "apple-apns-2".to_owned(),
                apple_id: "apple-id-2".to_owned(),
                encrypted_key: "encrypted-key-2".to_owned(),
                created_by: creator,
                created_at: now.add_minutes(1),
            },
            ApnsCertificate {
                imported_at: now.add_minutes(4),
                ..certificate.clone()
            },
        )
        .await);
    let own_key = some(own_key, "own-key APNs request");
    assert_eq!(
        own_key.state,
        ApnsState::Imported(ApnsCertificate {
            imported_at: now.add_minutes(4),
            ..certificate
        })
    );

    let listed = ok(depot.apple_apns_request_list(&tenant).await);
    assert_eq!(listed, vec![own_key, imported]);
}

async fn test_server_key_state(depot: &Depot) {
    let key = format!("services/server_key-{}", new_id::<TenantId>());
    let now = test_now();
    assert_eq!(
        ok(depot.pki_state_insert_if_absent(&key, "first", now).await),
        "first"
    );
    assert_eq!(
        ok(depot
            .pki_state_insert_if_absent(&key, "second", now.add_seconds(1))
            .await),
        "first"
    );
    let record = some(ok(depot.pki_state_get(&key).await), "server key record");
    assert_eq!(record.value, "first");
    assert_eq!(record.updated_at, now);
}

async fn test_apple_purge(depot: &Depot) {
    let owner = email("apple-purge-owner");
    let tenant = new_id::<TenantId>();
    let now = test_now();
    create_tenant(depot, &tenant, "Apple Purge", &owner, &[]).await;

    let certificate = ok(depot
        .apple_certificate_create(NewAppleIssuedCertificate {
            id: "apple-purge-cert".to_owned(),
            tenant_id: tenant.clone(),
            device_id: None,
            serial: format!("apple-purge-serial-{}", new_id::<TenantId>()),
            issuer_id: "apple-purge-issuer".to_owned(),
            certificate_chain_pem: "chain".to_owned(),
            issued_at: now,
            expires_at: now.add_days(30),
            binding: apple_binding(),
        })
        .await);
    apple_authenticated(
        depot,
        AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: "apple-purge-device".to_owned(),
            udid: "apple-purge-udid".to_owned(),
            certificate_id: certificate.id.clone(),
            tenant_max_devices: None,
            device_name: Some("Purge Device".to_owned()),
            model: None,
            model_identifier: None,
            product_name: None,
            os_version: None,
            build_version: None,
            serial_number: None,
            now,
        },
    )
    .await;
    ok(depot
        .apple_user_channel_upsert(NewAppleUserChannel {
            tenant_id: tenant.clone(),
            device_id: "apple-purge-device".to_owned(),
            user_id: "apple-purge-user".to_owned(),
            user_short_name: Some("purge".to_owned()),
            user_long_name: None,
            topic: Some("topic".to_owned()),
            push_token: Some(vec![1]),
            push_magic: Some("magic".to_owned()),
            configured: true,
            now,
        })
        .await);
    ok(depot
        .apple_ca_add(NewAppleCa {
            tenant_id: tenant.clone(),
            issuer_id: "apple-purge-ca".to_owned(),
            generation: 1,
            cert_pem: "ca-pem".to_owned(),
            key_storage_key: "ca-key".to_owned(),
            created_at: now,
            not_after: now.add_days(365),
        })
        .await);
    ok(depot
        .apple_command_queue(NewAppleCommand {
            id: "apple-purge-command".to_owned(),
            tenant_id: tenant.clone(),
            device_id: "apple-purge-device".to_owned(),
            user_id: None,
            command_type: "DeviceInformation".to_owned(),
            payload: "{}".to_owned(),
            created_at: now,
        })
        .await);
    ok(depot
        .apple_apns_request_create(NewAppleApnsRequest {
            id: "apple-purge-apns".to_owned(),
            tenant_id: tenant.clone(),
            apple_id: "apple-id".to_owned(),
            encrypted_key: "encrypted".to_owned(),
            csr_der: vec![0x30],
            plist: vec![0x31],
            created_by: account(&owner),
            created_at: now,
        })
        .await);

    let now = test_now();
    let later = now.add_days(31);
    let deleted = ok(depot
        .tenant_transition(&tenant, LifecycleEvent::Delete, now)
        .await);
    assert!(deleted.is_ok_and(|deleted| deleted.is_some()));
    assert!(
        ok(depot
            .tenant_transition(&tenant, LifecycleEvent::BeginPurge, later)
            .await)
        .is_ok()
    );
    assert!(ok(depot.tenant_purge_due(later, 10_000).await).contains(&tenant));
    assert_eq!(
        ok(depot
            .tenant_transition(&tenant, LifecycleEvent::FinishPurge, later)
            .await),
        Ok(None)
    );

    assert_eq!(
        ok(depot.apple_device_get(&tenant, "apple-purge-device").await),
        None
    );
    assert!(
        apple_search(depot, &tenant, "apple-purge-udid")
            .await
            .is_empty()
    );
    assert_eq!(
        ok(depot
            .device_list_all(
                &tenant,
                DeviceListFilter {
                    platform: Some(DevicePlatform::Apple),
                    mode: None,
                    state: None,
                    search: None,
                    limit: 10,
                    cursor: None,
                },
            )
            .await)
        .items
        .len(),
        0
    );
    assert_eq!(ok(depot.tenant_enrolled_device_count(&tenant).await), 0);
    assert!(
        ok(depot
            .apple_user_channel_list(&tenant, "apple-purge-device")
            .await)
        .is_empty()
    );
    assert_eq!(ok(depot.apple_ca_current(&tenant).await), None);
    assert!(ok(depot.apple_ca_history(&tenant).await).is_empty());
    assert_eq!(
        ok(depot.apple_certificate_get(&tenant, &certificate.id).await),
        None
    );
    assert!(
        ok(depot
            .apple_command_list(&tenant, "apple-purge-device")
            .await)
        .is_empty()
    );
    assert!(ok(depot.apple_apns_request_list(&tenant).await).is_empty());
}

#[tokio::test]
async fn sqlite_memory() {
    let depot = Depot::connect("sqlite::memory:", common::system_clock())
        .await
        .expect("connect sqlite depot");
    run(&depot).await;
    purge_leaves_no_tenant_rows(&depot).await;
}

#[tokio::test]
async fn sqlite_memory_same_thread() {
    let depot = Depot::connect_sqlite_same_thread("sqlite::memory:", common::system_clock())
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
    let depot = Depot::connect(&url, Arc::new(SystemClock))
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
                .tenant_transition(&id, LifecycleEvent::Delete, now)
                .await
                .expect("delete tenant")
                .expect("delete tenant");
        }
        let later = now.add_days(31);
        depot
            .tenant_transition(&id, LifecycleEvent::BeginPurge, later)
            .await
            .expect("begin purge")
            .expect("begin purge");
        assert_eq!(
            depot
                .tenant_transition(&id, LifecycleEvent::FinishPurge, later)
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
    assert!(tables.len() >= 16, "found only {tables:?}");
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
