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

use android_dm_policy::ManagementMode;
use android_dm_protocol::{DeviceId, EnrollmentSessionId};
use mttx_domain::{Sha256, TenantId};
use super::actor_for;
use mttx_domain::{SystemClock, SystemEntropy};

use super::{
    action_request, create_enrolled_device, create_test_tenant, email, envelope, ok, secret,
    unique_bytes,
};
use super::{new_id, test_now};
use crate::apple::{
    AppleAuthenticateInput, AppleAuthenticateOutcome, AppleCertificateBinding,
    NewAppleIssuedCertificate, NewAppleScepChallenge,
};
use crate::{
    DeploymentCreate, Depot, DeviceActionCreateOutcome, DeviceFilter, DevicePlatform,
    EnrollmentCompleteOutcome, EnrollmentCompletion, Error, NewDeployment,
    NewEnrollmentSession, NewEnrollmentToken, NewTenant, TenantCreate,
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
    concurrent_scep_challenge_consumes_succeed_once(depot).await;
    concurrent_apple_enrollments_respect_the_device_limit(depot).await;
    concurrent_lease_acquires_have_one_winner(depot).await;
    concurrent_purge_claims_are_disjoint(depot).await;
    concurrent_deployments_get_distinct_versions(depot).await;
    concurrent_secret_creates_get_distinct_versions(depot).await;
    concurrent_enrollment_completions_enroll_one_device(depot).await;
    concurrent_action_creates_queue_one_action(depot).await;
    concurrent_sessions_on_one_token_enroll_one_device(depot).await;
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
    assert_eq!(created, 1, "one request must create the tenant: {results:?}");
    assert_eq!(exists, results.len() - 1, "every other request must see it: {results:?}");
}

async fn concurrent_scep_challenge_consumes_succeed_once(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Race SCEP").await;
    let now = test_now();
    let challenge = unique_bytes();
    ok(depot
        .apple_scep_challenge_create(NewAppleScepChallenge {
            challenge_sha256: challenge,
            tenant_id: tenant,
            enrollment_id: "enrollment".to_owned(),
            udid: "UDID-RACE".to_owned(),
            serial_number: "SER-RACE".to_owned(),
            expires_at: now.add_minutes(10),
            created_at: now,
        })
        .await);
    let results = race(|_| depot.apple_scep_challenge_consume(&challenge, now)).await;
    let consumed = count(&results, |r| matches!(r, Ok(Some(_))));
    assert_eq!(consumed, 1, "SCEP challenge consumed {consumed} times");
}

async fn concurrent_apple_enrollments_respect_the_device_limit(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Race Apple limit").await;
    let now = test_now();
    let mut inputs = Vec::new();
    for i in 0..RACERS {
        let certificate = format!("race-apple-cert-{}", new_id::<TenantId>());
        ok(depot
            .apple_certificate_create(NewAppleIssuedCertificate {
                id: certificate.clone(),
                tenant_id: tenant.clone(),
                device_id: None,
                serial: format!("race-apple-serial-{}", new_id::<TenantId>()),
                issuer_id: "race-issuer".to_owned(),
                certificate_chain_pem: "chain".to_owned(),
                issued_at: now,
                expires_at: now.add_days(1),
                binding: AppleCertificateBinding {
                    enrollment_id: "race-link".to_owned(),
                    udid: format!("RACE-UDID-{i}"),
                    serial_number: format!("RACE-SER-{i}"),
                },
            })
            .await);
        inputs.push(AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: format!("race-apple-{}", new_id::<TenantId>()),
            udid: format!("RACE-UDID-{i}"),
            certificate_id: certificate,
            enrollment_link_id: "race-link".to_owned(),
            tenant_max_devices: Some(2),
            enrollment_id: None,
            device_name: None,
            model: None,
            model_identifier: None,
            product_name: None,
            os_version: None,
            build_version: None,
            serial_number: Some(format!("RACE-SER-{i}")),
            now,
        });
    }
    let results = successes(
        race(|i| depot.apple_device_authenticate(inputs[i].clone())).await,
        "authenticate Apple device",
    );
    let enrolled = count(&results, |outcome| {
        matches!(outcome, AppleAuthenticateOutcome::Authenticated(_))
    });
    assert_eq!(enrolled, 2, "{enrolled} devices enrolled past a limit of 2");
    assert_eq!(ok(depot.apple_device_count(&tenant).await), 2);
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
        ok(depot.tenant_purge_finish(id).await);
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
    let results = race(|i| depot.secret_create(&tenant, &name, &envelopes[i])).await;
    let mut versions: Vec<u32> = successes(results, "create secret")
        .into_iter()
        .map(|info| info.version)
        .collect();
    versions.sort_unstable();
    assert_eq!(versions, (1..=RACERS as u32).collect::<Vec<_>>());
}

async fn concurrent_enrollment_completions_enroll_one_device(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Race enrollment").await;
    let now = test_now();
    let session_id = EnrollmentSessionId::generate(&SystemClock, &SystemEntropy);
    let csr = format!(
        "spki-{}",
        EnrollmentSessionId::generate(&SystemClock, &SystemEntropy)
    );
    ok(depot
        .enrollment_session_create(NewEnrollmentSession {
            id: session_id.clone(),
            tenant_id: tenant.clone(),
            mode: ManagementMode::WorkProfile,
            device_public_key_spki: csr.clone(),
            pkce_challenge: "challenge".to_owned(),
            state: "state".to_owned(),
            token_sha256: None,
            email: None,
            expires_at: now.add_minutes(10),
            created_at: now,
        })
        .await);
    let results = race(|_| {
        let device_id = DeviceId::generate(&SystemClock, &SystemEntropy);
        depot.enrollment_complete(EnrollmentCompletion {
            session_id: session_id.clone(),
            device_id: device_id.clone(),
            mode: ManagementMode::WorkProfile,
            device_public_key_spki: csr.clone(),
            approved_by: None,
            token_sha256: None,
            now,
        })
    })
    .await;
    let outcomes = successes(results, "complete enrollment");
    let enrolled = count(&outcomes, |o| {
        matches!(o, EnrollmentCompleteOutcome::Enrolled { .. })
    });
    let consumed = count(&outcomes, |o| {
        matches!(o, EnrollmentCompleteOutcome::SessionConsumed)
    });
    assert_eq!(
        (enrolled, consumed),
        (1, RACERS - 1),
        "one enrollment session enrolled {enrolled} devices"
    );
    let devices = ok(depot
        .device_list(
            &tenant,
            DeviceFilter {
                mode: None,
                state: None,
                search: None,
                limit: 100,
                cursor: None,
            },
        )
        .await);
    assert_eq!(devices.items.len(), 1);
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

async fn concurrent_sessions_on_one_token_enroll_one_device(depot: &dyn Depot) {
    let tenant = create_test_tenant(depot, "Race enrollment token").await;
    let now = test_now();
    let token = unique_bytes();
    ok(depot
        .enrollment_token_create(NewEnrollmentToken {
            token_sha256: token,
            tenant_id: tenant.clone(),
            mode: Some(ManagementMode::WorkProfile),
            expires_at: now.add_minutes(10),
            created_at: now,
        })
        .await);
    // Each racer has its own session started with the same one-use token.
    let mut completions = Vec::new();
    for _ in 0..RACERS {
        let session_id = EnrollmentSessionId::generate(&SystemClock, &SystemEntropy);
        let csr = format!(
            "csr-{}",
            EnrollmentSessionId::generate(&SystemClock, &SystemEntropy)
        );
        ok(depot
            .enrollment_session_create(NewEnrollmentSession {
                id: session_id.clone(),
                tenant_id: tenant.clone(),
                mode: ManagementMode::WorkProfile,
                device_public_key_spki: csr.clone(),
                pkce_challenge: "challenge".to_owned(),
                state: "state".to_owned(),
                token_sha256: Some(token),
                email: None,
                expires_at: now.add_minutes(10),
                created_at: now,
            })
            .await);
        let device_id = DeviceId::generate(&SystemClock, &SystemEntropy);
        completions.push(EnrollmentCompletion {
            session_id,
            device_id: device_id.clone(),
            mode: ManagementMode::WorkProfile,
            device_public_key_spki: csr.clone(),
            approved_by: None,
            token_sha256: Some(token),
            now,
        });
    }
    let results = race(|i| depot.enrollment_complete(completions[i].clone())).await;
    let outcomes = successes(results, "complete enrollment");
    let enrolled = count(&outcomes, |o| {
        matches!(o, EnrollmentCompleteOutcome::Enrolled { .. })
    });
    let token_consumed = count(&outcomes, |o| {
        matches!(o, EnrollmentCompleteOutcome::TokenConsumed)
    });
    assert_eq!(
        (enrolled, token_consumed),
        (1, RACERS - 1),
        "one enrollment token enrolled {enrolled} devices"
    );
}
