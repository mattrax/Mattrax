//! Action trials: a seeded generator picks actions from the state the world is
//! in, and a failing trace shrinks to the shortest sequence that still fails the
//! same property. The actions run through the machine simulator's one driver
//! ([`run_actions`](crate::model::run_actions)), so a trace is a seed and its
//! actions, and it replays exactly.

use std::collections::BTreeSet;

use serde::Deserialize;

use crate::base::failure::Failure;
use crate::base::people::{Actor, Grant, Role};
use crate::base::seams::Prng;
use crate::creators::Creator;
use crate::model::{ActionRun, ChoiceRun, replay_choices, run_actions};
use crate::trace::{Action, EnrollTwist};
use crate::world::World;
use mttx_domain::DevicePlatform;
use mttx_machine::sim::Trace as ChoiceTrace;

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
    let tenants = world.env.tenant_count();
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
    if world.env.credentials(actor).is_empty() && prng.chance(70) {
        return Action::SignIn { actor };
    }
    let module: fn(&mut Prng, &World) -> Option<Action> = match prng.below(100) {
        0..=11 => crate::services::generate,
        12..=15 => |prng, world| crate::apple::generate(prng, &world.env, &world.apple),
        16..=20 => crate::ci::generate,
        21..=24 => crate::saml::generate,
        25..=38 => crate::lifecycle::generate,
        39..=41 => crate::drafts::generate,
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
        let services = world.config().services != crate::base::config::ServicesMode::Off;
        let account = services && prng.chance(40);
        return if (account && !crate::world::cli_account(&world.env, actor))
            || (!account && !crate::world::cli_session_usable(&world.env, actor) && prng.chance(70))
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
        .filter(|&tenant| {
            world
                .env
                .tenant(tenant)
                .platform_count(DevicePlatform::Android)
                > 0
        })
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
                let model = &world.env.tenant(tenant);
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
            world.env.tenant(tenant).creator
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
            if world.env.credentials(actor).len() >= 3 {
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
            let creator = world.env.tenant(tenant).creator;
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
                    let model = &world.env.tenant(tenant);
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
            let model = &world.env.tenant(tenant);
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
                .filter(|&tenant| world.env.tenant(tenant).deployments.len() >= 2)
                .collect();
            if racing.is_empty() {
                return create(prng);
            }
            let tenant = prng.pick(&racing);
            let versions: Vec<u32> = world
                .env
                .tenant(tenant)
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
        _ if prng.below(50) == 0 => Action::OpenTail,
        _ if prng.below(70) == 0 => Action::CloseTail,
        _ if prng.below(40) == 0 => Action::AgeDays {
            days: 85 + prng.next_u64() % 25,
        },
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
fn generate_extras(prng: &mut Prng, world: &World, tenant: usize) -> crate::state::grants::Extras {
    let mut extras = crate::state::grants::Extras {
        domain: prng.chance(20),
        ..crate::state::grants::Extras::default()
    };
    crate::apple::generate_extras(prng, &world.env, &world.apple, tenant, &mut extras);
    crate::ci::generate_extras(prng, world, tenant, &mut extras);
    crate::saml::generate_extras(prng, world, tenant, &mut extras);
    extras
}

/// A random trial of `steps` actions, taken from the state the world is in.
/// Returns the actions it took, so a failure can be recorded and shrunk.
pub fn explore(seed: u64, steps: usize) -> ActionRun {
    let mut prng = Prng::new(seed);
    let mut remaining = steps;
    run_actions(seed, move |model| {
        if remaining == 0 {
            return None;
        }
        remaining -= 1;
        Some(model.with_world(|world| generate(&mut prng, world)))
    })
}

/// Replays `actions` from `seed`. Fails with the same property the recording did.
pub fn replay(seed: u64, actions: &[Action]) -> Result<(), Failure> {
    replay_run(seed, actions).result
}

/// Replays `actions` from `seed`, keeping the coverage the run reached.
pub fn replay_run(seed: u64, actions: &[Action]) -> ActionRun {
    let mut remaining = actions.iter();
    run_actions(seed, move |_| remaining.next().cloned())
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

/// A trace saved under `regressions/`: a labelled choice trace through the
/// machine simulator, or a seed and the actions it took.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum Recorded {
    Choices(ChoiceTrace),
    Actions(crate::trace::Trace),
}

/// What replaying a recorded trace did.
pub struct RecordedRun {
    pub result: Result<(), String>,
    pub coverage: BTreeSet<&'static str>,
}

impl Recorded {
    /// Replays the trace, healing at the end of a choice trace.
    pub fn replay(&self) -> RecordedRun {
        match self {
            Recorded::Choices(trace) => {
                let run = replay_choices(trace);
                RecordedRun {
                    result: match run.result {
                        Ok(outcome) if outcome.healed => Ok(()),
                        Ok(_) => Err("the trace stopped before healing".to_owned()),
                        Err(failure) => Err(failure.reason),
                    },
                    coverage: run.coverage.into_iter().collect(),
                }
            }
            Recorded::Actions(trace) => {
                let run = replay_run(trace.seed, &trace.actions);
                RecordedRun {
                    result: run.result.map_err(|failure| failure.to_string()),
                    coverage: run.coverage.into_iter().collect(),
                }
            }
        }
    }
}

/// Random choices through the machine simulator, from `seed`, for `steps` steps.
pub fn explore_choices(seed: u64, steps: u64) -> ChoiceRun {
    crate::model::explore_choices(seed, steps, generate)
}
