//! Goal-directed actions. A tear trial is short, and some notable events
//! need a long chain of the right actions first: a second administrator
//! before one can be locked out, two tenants claiming one domain, an Android
//! deployment before a device can enroll. Each trial picks one goal from its
//! seed, and the `goal` choice generates the next action toward it from
//! the state the world is in. The plain `act` choice still runs alongside,
//! so the goal's chain is interleaved with everything else.

use crate::base::people::{Actor, Grant, Role};
use crate::base::seams::Prng;
use crate::creators::Creator;
use crate::drafts::DraftAction;
use crate::state::grants::Extras;
use crate::state::tenant::DeploymentModel;
use crate::trace::{Action, EnrollTwist, Job};
use crate::world::World;

/// What a trial steers toward.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Goal {
    /// `lockout-refused`: an administrator approves a version without them.
    Lockout,
    /// `domain-taken`: a second tenant approves the domain another holds.
    DomainTaken,
    /// `concurrent-completion`, `agent-crash-after-persist`.
    Enrollment,
    /// `max-devices-reached`.
    MaxDevices,
    /// `refresh-race`.
    RefreshRace,
    /// `commit-after-expiry`: a draft is abandoned, the clock passes its lifetime and a purge runs.
    DraftExpiry,
}

/// Each goal and its weight. A goal whose chain is longer gets more trials,
/// so each required label is reached in a bounded run.
const GOALS: [(Goal, u64); 6] = [
    (Goal::Lockout, 2),
    (Goal::DomainTaken, 4),
    (Goal::Enrollment, 2),
    (Goal::MaxDevices, 2),
    (Goal::RefreshRace, 1),
    (Goal::DraftExpiry, 2),
];

fn goal(world: &World) -> Goal {
    let total: u64 = GOALS.iter().map(|(_, weight)| weight).sum();
    let mut draw = crate::base::seams::splitmix(world.seed() ^ 0x6041_0000) % total;
    for (goal, weight) in GOALS {
        if draw < weight {
            return goal;
        }
        draw -= weight;
    }
    Goal::Lockout
}

/// Whether two actions do the same thing, wherever they're sent.
fn same(one: &Action, other: &Action) -> bool {
    let strip = |action: &Action| {
        let mut value = serde_json::to_value(action).unwrap_or_default();
        if let Some(object) = value.as_object_mut() {
            object.remove("replica");
        }
        value
    };
    strip(one) == strip(other)
}

/// The steps that take an abandoned draft to expiry: it's created, the clock passes its
/// lifetime, a purge runs, then the draft is committed too late.
fn draft_expiry(world: &World, replica: usize) -> Vec<Action> {
    let Some(tenant) = owned(world, Actor::Alice) else {
        return vec![create(world, Actor::Alice, replica)];
    };
    let model = &world.env.tenant(tenant);
    let Some(draft) = model.drafts.first() else {
        return vec![Action::Draft(DraftAction::Create {
            actor: Actor::Alice,
            replica,
            tenant,
            file: Some(0),
            upload: false,
            commit: false,
        })];
    };
    if !crate::drafts::draft_expired(&world.env, draft) {
        return vec![Action::Advance {
            seconds: crate::world::MAX_ADVANCE,
        }];
    }
    vec![
        Action::RunJob {
            replica,
            job: Job::Purge,
        },
        Action::Draft(DraftAction::Resume {
            actor: Actor::Alice,
            replica,
            tenant,
            draft: 0,
        }),
    ]
}

/// The next action toward this trial's goal that isn't already on its way
/// to a replica, or a plain generated action when every step toward it is.
pub(crate) fn directed(prng: &mut Prng, world: &World, in_flight: &[Action]) -> Action {
    let candidates = toward(prng, world);
    candidates
        .into_iter()
        .find(|candidate| !in_flight.iter().any(|sent| same(sent, candidate)))
        .unwrap_or_else(|| crate::trial::generate(prng, world))
}

/// Actions that move the goal forward, the most useful first.
fn toward(prng: &mut Prng, world: &World) -> Vec<Action> {
    let replica = prng.below(world.replicas());
    for actor in Actor::ALL {
        if world.env.credentials(actor).is_empty() {
            return vec![Action::SignIn { actor }];
        }
    }
    vec![match goal(world) {
        Goal::RefreshRace => Action::RefreshRace {
            actor: Actor::Alice,
            index: 0,
            replicas: (replica, (replica + 1) % world.replicas()),
            wait: 400,
        },
        Goal::Lockout => lockout(prng, world, replica),
        Goal::DraftExpiry => return draft_expiry(world, replica),
        Goal::DomainTaken => return domain(world, replica),
        Goal::Enrollment | Goal::MaxDevices => {
            let max = goal(world) == Goal::MaxDevices;
            let Some(tenant) = owned(world, Actor::Alice) else {
                return vec![create(world, Actor::Alice, replica)];
            };
            let wanted = |deployment: &DeploymentModel| {
                deployment.android && (!max || deployment.max_devices == Some(1))
            };
            let model = &world.env.tenant(tenant);
            if model.active_deployment().is_some_and(wanted) {
                return vec![Action::EnrollAndroid {
                    actor: Actor::Alice,
                    replica,
                    tenant,
                    shared: false,
                    twist: if max {
                        EnrollTwist::None
                    } else {
                        prng.pick(&[
                            EnrollTwist::ConcurrentComplete,
                            EnrollTwist::AgentCrashAfterPersist,
                        ])
                    },
                }];
            }
            match model
                .deployments
                .iter()
                .rev()
                .find(|deployment| wanted(deployment))
            {
                Some(deployment) => approve(Actor::Alice, replica, tenant, deployment.version),
                None => deploy(
                    Actor::Alice,
                    replica,
                    tenant,
                    Vec::new(),
                    max.then_some(1),
                    Extras::default(),
                ),
            }
        }
    }]
}

/// A live tenant `creator` made, the newest first.
fn owned(world: &World, creator: Actor) -> Option<usize> {
    world
        .env
        .tenant_indices_where(|tenant| tenant.live() && tenant.creator == creator)
        .last()
        .copied()
}

/// A new tenant for `actor`, with a creator the world's server trusts.
pub(crate) fn create(world: &World, actor: Actor, replica: usize) -> Action {
    Action::CreateTenant {
        actor,
        replica,
        tenant: world.env.tenant_count(),
        creator: if crate::creators::trusts_secret(world.config().services) {
            Creator::Secret
        } else {
            Creator::Services
        },
    }
}

fn approve(actor: Actor, replica: usize, tenant: usize, version: u32) -> Action {
    Action::Approve {
        actor,
        replica,
        tenant,
        version,
        force: true,
    }
}

fn deploy(
    actor: Actor,
    replica: usize,
    tenant: usize,
    grants: Vec<Grant>,
    max_devices: Option<u32>,
    extras: Extras,
) -> Action {
    Action::Deploy {
        actor,
        replica,
        tenant,
        grants,
        max_devices,
        extras,
    }
}

/// Grants Bob administrator, then has him approve a version without him.
fn lockout(prng: &mut Prng, world: &World, replica: usize) -> Action {
    let Some(tenant) = owned(world, Actor::Alice) else {
        return create(world, Actor::Alice, replica);
    };
    let model = &world.env.tenant(tenant);
    let bob_admin = |deployment: &DeploymentModel| {
        deployment.access.get(&Actor::Bob) == Some(&Role::Administrator)
    };
    let active = model.active;
    let pending =
        |want: bool| {
            model.deployments.iter().rev().find(|deployment| {
                Some(deployment.version) != active && bob_admin(deployment) == want
            })
        };
    if model.active_deployment().is_some_and(bob_admin) {
        return match pending(false) {
            Some(deployment) => approve(Actor::Bob, replica, tenant, deployment.version),
            None => deploy(
                Actor::Alice,
                replica,
                tenant,
                Vec::new(),
                None,
                Extras::default(),
            ),
        };
    }
    match pending(true) {
        Some(deployment) => approve(Actor::Alice, replica, tenant, deployment.version),
        None => deploy(
            Actor::Alice,
            replica,
            tenant,
            vec![Grant {
                actor: Actor::Bob,
                role: Role::Administrator,
            }],
            prng.pick(&[None, Some(2)]),
            Extras::default(),
        ),
    }
}

/// Alice's tenant claims the domain, then Bob's tenant approves it too. The
/// two tenants are made and configured side by side.
fn domain(world: &World, replica: usize) -> Vec<Action> {
    let claimable = |tenant: usize| {
        let model = &world.env.tenant(tenant);
        model
            .deployments
            .iter()
            .rev()
            .find(|deployment| Some(deployment.version) != model.active && deployment.extras.domain)
            .map(|deployment| deployment.version)
    };
    let claim = |actor: Actor, tenant: usize| match claimable(tenant) {
        Some(version) => approve(actor, replica, tenant, version),
        None => deploy(
            actor,
            replica,
            tenant,
            Vec::new(),
            None,
            Extras {
                domain: true,
                ..Extras::default()
            },
        ),
    };
    let mut steps = Vec::new();
    let tenants: Vec<(Actor, Option<usize>)> = [Actor::Alice, Actor::Bob]
        .into_iter()
        .map(|actor| (actor, owned(world, actor)))
        .collect();
    for (actor, tenant) in &tenants {
        match tenant {
            None => steps.push(create(world, *actor, replica)),
            Some(tenant)
                if claimable(*tenant).is_none()
                    && crate::lifecycle::domain_holder(&world.env) != Some(*tenant) =>
            {
                steps.push(claim(*actor, *tenant));
            }
            Some(_) => {}
        }
    }
    let holder = crate::lifecycle::domain_holder(&world.env);
    for (actor, tenant) in tenants {
        let Some(tenant) = tenant else { continue };
        if holder.is_none() || holder.is_some_and(|holder| holder != tenant) {
            steps.push(claim(actor, tenant));
        }
    }
    steps
}
