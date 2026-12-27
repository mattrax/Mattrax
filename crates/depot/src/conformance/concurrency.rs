//! Races between replicas or concurrent requests.
//!
//! Each case starts several calls at once so a backend that checks a row and
//! then writes it without holding a lock lets more than one caller through.
//! SQLite serialises writers, so these mostly guard the MySQL backend.

use mttx_domain::Identifier;
use std::future::Future;
use std::pin::Pin;
use std::task::Poll;

use super::{create_tenant, genesis};

use super::actor_for;
use android_dm_policy::ManagementMode;
use android_dm_protocol::DeviceId;
use mttx_domain::{Sha256, TenantId};
use mttx_domain::{SystemClock, SystemEntropy};

use super::{
    action_request, create_enrolled_device, create_test_tenant, email, envelope, ok, secret,
};
use super::{new_enrollment, new_id, test_now};
use crate::{
    DeploymentCreate, Depot, DeviceActionCreateOutcome, DeviceEnrollOutcome, DevicePlatform, Error,
    NewDeployment, NewTenant, TenantCreate,
};

/// How many callers race in each case. Enough to overlap on a pool of ten
/// MySQL connections without exhausting it.
const RACERS: usize = 6;

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + 'a>>;

/// Poll every future until all finish, so their database calls overlap.
async fn join_all<'a, T>(futures: Vec<BoxFuture<'a, T>>) -> Vec<T> {
    let mut pending: Vec<Option<BoxFuture<'a, T>>> = futures.into_iter().map(Some).collect();
    let mut results: Vec<Option<T>> = pending.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut done = true;
        for (slot, result) in pending.iter_mut().zip(results.iter_mut()) {
            if let Some(future) = slot {
                match future.as_mut().poll(cx) {
                    Poll::Ready(value) => {
                        *result = Some(value);
                        *slot = None;
                    }
                    Poll::Pending => done = false,
                }
            }
        }
        if done { Poll::Ready(()) } else { Poll::Pending }
    })
    .await;
    results.into_iter().flatten().collect()
}

/// Run `make(i)` for `0..RACERS` concurrently.
async fn race<'a, T, F>(make: impl Fn(usize) -> F) -> Vec<T>
where
    F: Future<Output = T> + 'a,
{
    join_all(
        (0..RACERS)
            .map(|i| Box::pin(make(i)) as BoxFuture<'a, T>)
            .collect(),
    )
    .await
}

fn count<T>(results: &[T], matches: impl Fn(&T) -> bool) -> usize {
    results.iter().filter(|result| matches(result)).count()
}

/// Every result must succeed: a race may pick a winner but must not surface
/// a database conflict to the caller.
fn successes<T>(results: Vec<Result<T, Error>>, what: &str) -> Vec<T> {
    results
        .into_iter()
        .map(|result| match result {
            Ok(value) => value,
            Err(error) => panic!("{what} failed under concurrency: {error}"),
        })
        .collect()
}

pub(super) async fn run(depot: &dyn Depot) {
    concurrent_creates_of_one_id_create_one_tenant(depot).await;
    concurrent_device_enrollments_of_one_key_create_one_device(depot).await;
    concurrent_device_enrollments_respect_max_devices(depot).await;
    concurrent_lease_acquires_have_one_winner(depot).await;
    concurrent_purge_claims_are_disjoint(depot).await;
    concurrent_deployments_get_distinct_versions(depot).await;
    concurrent_secret_creates_get_distinct_versions(depot).await;
    concurrent_action_creates_queue_one_action(depot).await;
}

async fn concurrent_creates_of_one_id_create_one_tenant(depot: &dyn Depot) {
    let owner = email("race-create");
    let id = new_id::<TenantId>();
    let results = race(|_| {
        let owner = owner.clone();
        let id = id.clone();
        async move {
            depot
                .tenant_create(
                    NewTenant {
                        id: id.clone(),
                        name: "Race".to_owned(),
                        enrollment_token: format!("token-{id}"),
                        created_at: test_now(),
                    },
                    genesis("race-genesis"),
                    &actor_for(owner),
                    &[],
                )
                .await
        }
    })
    .await;
    let created = count(&results, |r| matches!(r, Ok(TenantCreate::Created(_))));
    let exists = count(&results, |r| matches!(r, Ok(TenantCreate::Exists { .. })));
    assert_eq!(
        created, 1,
        "one request must create the tenant: {results:?}"
    );
    assert_eq!(
        exists,
        results.len() - 1,
        "every other request must see it: {results:?}"
    );
}

async fn concurrent_device_enrollments_of_one_key_create_one_device(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "race enrollment").await;
    let key = format!(
        "spki-race-{}",
        DeviceId::generate(&SystemClock, &SystemEntropy)
    );
    let results = race(|_| {
        depot.device_enroll(new_enrollment(
            &tenant,
            ManagementMode::WorkProfile,
            &key,
            "race",
            None,
        ))
    })
    .await;
    assert_eq!(
        count(&results, |result| matches!(
            result,
            Ok(DeviceEnrollOutcome::Enrolled(_))
        )),
        1
    );
    assert_eq!(
        count(&results, |result| matches!(
            result,
            Ok(DeviceEnrollOutcome::Existing(_))
        )),
        RACERS - 1
    );
}

async fn concurrent_device_enrollments_respect_max_devices(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "race limit").await;
    let results = race(|index| {
        let key = format!("spki-limit-{index}");
        depot.device_enroll(new_enrollment(
            &tenant,
            ManagementMode::WorkProfile,
            &key,
            "limit",
            Some(2),
        ))
    })
    .await;
    assert_eq!(
        count(&results, |result| matches!(
            result,
            Ok(DeviceEnrollOutcome::Enrolled(_))
        )),
        2
    );
    assert_eq!(
        count(&results, |result| matches!(
            result,
            Ok(DeviceEnrollOutcome::LimitReached)
        )),
        RACERS - 2
    );
}

async fn concurrent_lease_acquires_have_one_winner(depot: &dyn Depot) {
    let name = format!("race-lease-{}", new_id::<TenantId>());
    let now = test_now();
    let holders: Vec<String> = (0..RACERS).map(|i| format!("replica-{i}")).collect();
    let results = race(|i| depot.lease_acquire(&name, &holders[i], now, now.add_minutes(1))).await;
    let winners = count(&results, |r| matches!(r, Ok(true)));
    assert_eq!(winners, 1, "lease granted {winners} times: {results:?}");
}

async fn concurrent_purge_claims_are_disjoint(depot: &dyn Depot) {
    let owner = email("race-purge");
    let mut tenants = Vec::new();
    for i in 0..3 {
        let id = new_id::<TenantId>();
        create_tenant(depot, &id, &format!("Race purge {i}"), &owner, &[]).await;
        ok(depot.tenant_delete(&id).await);
        tenants.push(id);
    }
    // Earlier cases leave deleted tenants behind too, so only count ours.
    let future = test_now().add_days(31);
    let results = race(|_| depot.tenant_claim_purge(future, 1000)).await;
    let mut claimed: Vec<TenantId> = successes(results, "claim tenant purge")
        .into_iter()
        .flatten()
        .filter(|id| tenants.contains(id))
        .collect();
    let total = claimed.len();
    claimed.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    claimed.dedup();
    assert_eq!(total, claimed.len(), "a tenant was claimed by two replicas");
    assert_eq!(claimed.len(), tenants.len());
    for id in &tenants {
        ok(depot.tenant_purge_finish(id, future).await);
    }
}

async fn concurrent_deployments_get_distinct_versions(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Race deployments").await;
    let actor = actor_for(email("race-deployer"));
    let results = race(|i| {
        let deployment = NewDeployment {
            config: Sha256::from_bytes(format!("race-config-{i}").as_bytes()),
            message: None,
            secrets: Vec::new(),
            files: Vec::new(),
            warnings: Vec::new(),
        };
        depot.deployment_create(&tenant, deployment, &actor)
    })
    .await;
    let mut versions: Vec<u32> = successes(results, "create deployment")
        .into_iter()
        .map(|outcome| match outcome {
            DeploymentCreate::Created(deployment) => deployment.version.get(),
            other => panic!("unexpected deployment outcome: {other:?}"),
        })
        .collect();
    versions.sort_unstable();
    assert_eq!(versions, (2..=RACERS as u32 + 1).collect::<Vec<_>>());
}

async fn concurrent_secret_creates_get_distinct_versions(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Race secrets").await;
    let name = secret("race-secret");
    let envelopes: Vec<_> = (0..RACERS)
        .map(|i| envelope(&format!("racer-{i}")))
        .collect();
    let author = actor_for(email("secret-author"));
    let results = race(|i| depot.secret_create(&tenant, &name, &envelopes[i], &author)).await;
    let mut versions: Vec<u32> = successes(results, "create secret")
        .into_iter()
        .map(|info| info.version)
        .collect();
    versions.sort_unstable();
    assert_eq!(versions, (1..=RACERS as u32).collect::<Vec<_>>());
}

async fn concurrent_action_creates_queue_one_action(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Race actions").await;
    let device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let device_id = device.id.to_string();
    let actor = actor_for(email("race-actions"));
    let now = test_now();
    let ids: Vec<String> = (0..RACERS)
        .map(|_| format!("race-lock-{}", new_id::<TenantId>()))
        .collect();
    let results = race(|i| {
        depot.device_action_create(action_request(
            &tenant,
            &ids[i],
            &device_id,
            DevicePlatform::Android,
            "lock",
            now,
            &actor,
        ))
    })
    .await;
    let outcomes = successes(results, "create device action");
    let created = count(&outcomes, |o| {
        matches!(o, DeviceActionCreateOutcome::Created(_))
    });
    assert_eq!(created, 1, "queued {created} identical pending actions");
    assert_eq!(
        ok(depot.device_action_list(&tenant, &device_id).await).len(),
        1
    );
}
