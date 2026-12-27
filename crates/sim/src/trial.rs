//! Running trials: a seeded generator picks actions from the state the world is
//! in, the executor runs them on a paused current-thread runtime, and a failing
//! trace shrinks to the shortest prefix-free sequence that still fails the same
//! property. A trace is a seed and its actions, so it replays exactly.

use std::collections::BTreeSet;
use std::future::Future;
use std::time::Duration;

use mttx_domain::DevicePlatform;
use serde::{Deserialize, Serialize};

use crate::actions::{Action, Actor, EnrollTwist, Grant, Role};
use crate::creators::Creator;
use crate::seams::splitmix;
use crate::world::{Failure, World};

/// Replicas per world. Two are enough to race approvals; a third adds a cache
/// that restarts independently.
pub const REPLICAS: usize = 3;

/// How long one step may take in virtual time. A step that waits on a permit
/// it already holds sits idle, so the runtime jumps here and the step fails.
const STEP_DEADLINE: Duration = Duration::from_secs(600);

/// A recorded trial: enough to replay it under `cargo test`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trace {
    pub seed: u64,
    /// The property the trace failed, or `None` for a trace that passes.
    pub property: Option<String>,
    pub actions: Vec<Action>,
}

/// The result of one trial.
pub struct Explored {
    pub actions: Vec<Action>,
    pub result: Result<(), Failure>,
    pub coverage: BTreeSet<&'static str>,
}

/// Runs `future` to completion on a fresh paused current-thread runtime. Nothing
/// in the world starts threads or other runtimes, so the runtime is the whole
/// world's scheduler.
pub fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .expect("the simulation runtime starts")
        .block_on(future)
}

/// A small deterministic generator for choosing actions.
#[derive(Debug)]
pub struct Prng(u64);

impl Prng {
    pub fn new(seed: u64) -> Self {
        Self(splitmix(seed ^ 0xA5A5_5A5A_1234_5678))
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(crate::seams::GAMMA);
        splitmix(self.0)
    }

    /// A number in `0..n`. `n` must be positive.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    /// True with probability `percent` / 100.
    pub fn chance(&mut self, percent: u64) -> bool {
        self.next_u64() % 100 < percent
    }

    pub fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

/// What a generated creation carries: mostly a creator the world's server
/// trusts, sometimes one it must refuse.
pub(crate) fn creator(prng: &mut Prng, world: &World) -> Creator {
    let services = world.config().services;
    match prng.below(100) {
        0..=13 => Creator::WrongSecret,
        14..=19 => Creator::Services,
        _ if crate::creators::trusts_secret(services)
            && crate::creators::trusts_services(services) =>
        {
            if prng.chance(50) {
                Creator::Secret
            } else {
                Creator::Services
            }
        }
        _ if crate::creators::trusts_secret(services) => Creator::Secret,
        _ => Creator::Services,
    }
}

/// Chooses the next action from what the world allows. The choices are weighted
/// toward valid actions, and valid-looking invalid ones (stale versions, other
/// people's tenants, signed-out sessions) come up on purpose.
pub(crate) fn generate(prng: &mut Prng, world: &World) -> Action {
    let actor = prng.pick(&Actor::ALL);
    let replica = prng.below(world.replicas());
    let tenants = world.tenants.len();
    let create = |prng: &mut Prng| {
        let tenant = if tenants == 0 || (tenants < 3 && prng.chance(60)) {
            tenants
        } else {
            prng.below(tenants)
        };
        Action::CreateTenant {
            actor,
            replica,
            tenant,
            creator: creator(prng, world),
        }
    };
    if world.credentials(actor).is_empty() && prng.chance(70) {
        return Action::SignIn { actor };
    }
    let module: fn(&mut Prng, &World) -> Option<Action> = match prng.below(100) {
        0..=11 => crate::services::generate,
        12..=15 => crate::apple::generate,
        16..=20 => crate::ci::generate,
        21..=24 => crate::saml::generate,
        25..=38 => crate::lifecycle::generate,
        _ => |_, _| None,
    };
    if let Some(action) = module(prng, world) {
        return action;
    }
    let roll = prng.below(100);
    if tenants == 0 && roll >= 8 {
        return create(prng);
    }
    if prng.chance(14) {
        let services = world.config().services != crate::world::ServicesMode::Off;
        let account = services && prng.chance(40);
        return if (account && !world.cli_account(actor))
            || (!account && !world.cli_session_usable(actor) && prng.chance(70))
        {
            Action::CliSignIn {
                actor,
                replica,
                wrong_code: prng.chance(25),
                account,
            }
        } else if tenants > 0 && prng.chance(35) {
            Action::CliShowTenant {
                actor,
                replica,
                tenant: prng.below(tenants),
            }
        } else if prng.chance(70) {
            Action::CliListTenants { actor, replica }
        } else {
            Action::CliSignOut {
                actor,
                replica,
                account,
            }
        };
    }
    let enrolled: Vec<usize> = (0..tenants)
        .filter(|&tenant| world.tenants[tenant].platform_count(DevicePlatform::Android) > 0)
        .collect();
    if !enrolled.is_empty() && prng.chance(10) {
        return Action::CheckIn {
            replica,
            tenant: prng.pick(&enrolled),
            device: prng.below(4),
            replay: prng.chance(25),
        };
    }
    if tenants > 0 && prng.chance(12) {
        let enrollable: Vec<usize> = (0..tenants)
            .filter(|&tenant| {
                let model = &world.tenants[tenant];
                model.live()
                    && model
                        .active_deployment()
                        .is_some_and(|deployment| deployment.android)
            })
            .collect();
        let tenant = if !enrollable.is_empty() && prng.chance(70) {
            prng.pick(&enrollable)
        } else {
            prng.below(tenants)
        };
        let actor = if prng.chance(50) {
            world.tenants[tenant].creator
        } else {
            actor
        };
        return Action::EnrollAndroid {
            actor,
            replica,
            tenant,
            shared: prng.chance(30),
            twist: prng.pick(&[
                EnrollTwist::None,
                EnrollTwist::None,
                EnrollTwist::CompleteEarly,
                EnrollTwist::CompleteTwice,
                EnrollTwist::ConcurrentComplete,
                EnrollTwist::AgentCrashAfterPersist,
            ]),
        };
    }
    if prng.chance(5) {
        let first = prng.below(world.replicas());
        return Action::RefreshRace {
            actor,
            index: prng.below(4),
            replicas: (first, (first + 1) % world.replicas()),
            wait: prng.pick(&[0, 0, 400]),
        };
    }
    if prng.chance(10) {
        return match prng.below(20) {
            0..=6 => Action::IdpRemove { actor },
            7..=11 => Action::IdpRestore { actor },
            12..=14 => Action::IdpOutage { down: true },
            _ => Action::IdpOutage { down: false },
        };
    }
    match roll {
        0..=7 => {
            if world.credentials(actor).len() >= 3 {
                Action::Advance { seconds: 60 }
            } else {
                Action::SignIn { actor }
            }
        }
        8..=15 => Action::SignOut {
            actor,
            replica,
            index: prng.below(4),
        },
        16..=27 => create(prng),
        28..=49 => {
            let tenant = prng.below(tenants);
            let creator = world.tenants[tenant].creator;
            let mut grants = Vec::new();
            for other in [Actor::Bob, Actor::Mallory] {
                if other != creator && prng.chance(40) {
                    let role = prng.pick(&[Role::Administrator, Role::SelfEnrollment]);
                    grants.push(Grant { actor: other, role });
                }
            }
            let actor = if prng.chance(75) { creator } else { actor };
            let max_devices = prng.pick(&[None, None, Some(1), Some(2)]);
            Action::Deploy {
                actor,
                replica,
                tenant,
                grants,
                max_devices,
                extras: generate_extras(prng, world, tenant),
            }
        }
        50..=73 => {
            let waiting: Vec<usize> = (0..tenants)
                .filter(|&tenant| {
                    let model = &world.tenants[tenant];
                    model.live()
                        && model
                            .deployments
                            .iter()
                            .any(|deployment| Some(deployment.version) > model.active)
                })
                .collect();
            let tenant = if !waiting.is_empty() && prng.chance(70) {
                prng.pick(&waiting)
            } else {
                prng.below(tenants)
            };
            let model = &world.tenants[tenant];
            let versions: Vec<u32> = model
                .deployments
                .iter()
                .map(|deployment| deployment.version)
                .collect();
            let newest = versions.iter().max().copied().unwrap_or(0);
            let version = match prng.below(100) {
                0..=14 => newest + 1,
                15..=54 => newest,
                _ => prng.pick(&versions),
            };
            let actor = if prng.chance(80) {
                model.creator
            } else {
                actor
            };
            Action::Approve {
                actor,
                replica,
                tenant,
                version,
                force: prng.chance(50),
            }
        }
        74..=79 => {
            let racing: Vec<usize> = (0..tenants)
                .filter(|&tenant| world.tenants[tenant].deployments.len() >= 2)
                .collect();
            if racing.is_empty() {
                return create(prng);
            }
            let tenant = prng.pick(&racing);
            let versions: Vec<u32> = world.tenants[tenant]
                .deployments
                .iter()
                .map(|deployment| deployment.version)
                .collect();
            let first = prng.pick(&versions);
            let mut second = prng.pick(&versions);
            if second == first {
                second = versions
                    [(versions.iter().position(|&v| v == first).unwrap_or(0) + 1) % versions.len()];
            }
            let other_replica =
                (replica + 1 + prng.below(world.replicas().max(2) - 1)) % world.replicas().max(1);
            Action::ConcurrentApprove {
                tenant,
                first,
                second,
                replicas: (replica, other_replica),
            }
        }
        80..=87 => {
            let tenant = prng.below(tenants);
            let index = prng.below(4);
            Action::CrossSiteWrite {
                actor,
                replica,
                tenant,
                index,
            }
        }
        88..=93 => Action::Restart { replica },
        _ => Action::Advance {
            seconds: match prng.below(10) {
                0..=5 => 1 + prng.next_u64() % 240,
                6..=8 => 240 + prng.next_u64() % 3600,
                _ => 3600 + prng.next_u64() % crate::world::MAX_ADVANCE,
            },
        },
    }
}

/// Draws the parts of a generated configuration each module owns: the domain
/// claim, Apple enrollment, token providers and a SAML provider.
fn generate_extras(prng: &mut Prng, world: &World, tenant: usize) -> crate::actions::Extras {
    let mut extras = crate::actions::Extras {
        domain: prng.chance(20),
        ..crate::actions::Extras::default()
    };
    crate::apple::generate_extras(prng, world, tenant, &mut extras);
    crate::ci::generate_extras(prng, world, tenant, &mut extras);
    crate::saml::generate_extras(prng, world, tenant, &mut extras);
    extras
}

/// Runs steps until `next` returns `None`, checking the properties after each.
async fn drive(seed: u64, mut next: impl FnMut(&World, usize) -> Option<Action>) -> Explored {
    let mut world = match World::new(seed, REPLICAS).await {
        Ok(world) => world,
        Err(failure) => {
            return Explored {
                actions: Vec::new(),
                result: Err(failure),
                coverage: BTreeSet::new(),
            };
        }
    };
    let mut actions = Vec::new();
    let mut result = world.check().await;
    let mut step = 0;
    while result.is_ok() {
        let Some(action) = next(&world, step) else {
            break;
        };
        actions.push(action.clone());
        let acted = tokio::time::timeout(STEP_DEADLINE, world.act(&action)).await;
        result = match acted {
            Ok(Ok(_)) => match world.quiet().await {
                Ok(()) => world.check().await,
                Err(failure) => Err(failure),
            },
            Ok(Err(failure)) => Err(failure),
            Err(_) => Err(Failure::new(
                "no-quiet",
                "a step did not finish within its virtual-time deadline",
            )),
        };
        if let Err(failure) = &mut result {
            failure.step = Some(step);
        }
        step += 1;
    }
    Explored {
        actions,
        result,
        coverage: world.coverage().clone(),
    }
}

/// A random trial of `steps` steps. Returns the actions it took, so a failure
/// can be recorded and shrunk.
pub fn explore(seed: u64, steps: usize) -> Explored {
    block_on(async move {
        let mut prng = Prng::new(seed);
        drive(seed, move |world, step| {
            (step < steps).then(|| generate(&mut prng, world))
        })
        .await
    })
}

/// Replays `actions` from `seed`. Fails with the same property the recording did.
pub fn replay(seed: u64, actions: &[Action]) -> Result<(), Failure> {
    replay_run(seed, actions).result
}

/// Replays `actions` from `seed`, keeping the coverage the run reached.
pub fn replay_run(seed: u64, actions: &[Action]) -> Explored {
    block_on(async move {
        let mut remaining = actions.iter();
        drive(seed, move |_, _| remaining.next().cloned()).await
    })
}

/// Removes steps while the trace still fails `property`, from the end back.
pub fn shrink(seed: u64, actions: &[Action], property: &str) -> Vec<Action> {
    let mut best = actions.to_vec();
    let mut index = best.len();
    while index > 0 {
        index -= 1;
        if index >= best.len() {
            continue;
        }
        let mut candidate = best.clone();
        candidate.remove(index);
        if matches!(replay(seed, &candidate), Err(failure) if failure.property == property) {
            best = candidate;
        }
    }
    best
}
