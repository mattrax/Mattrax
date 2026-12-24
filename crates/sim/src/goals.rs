//! Goal-directed actions. A tear trial is short, and some notable events
//! need a long chain of the right actions first: a second administrator
//! before one can be locked out, two tenants claiming one domain, an Android
//! deployment before a device can enroll. Each trial picks one goal from its
//! seed, and the `goal` choice generates the next action toward it from
//! the state the world is in. The plain `act` choice still runs alongside,
//! so the goal's chain is interleaved with everything else.

use crate::actions::{Action, Actor, EnrollTwist, Extras, Grant, Role};
use crate::creators::Creator;
use crate::trial::Prng;
use crate::world::{DeploymentModel, Provider, ServicesMode, World};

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
    /// `link-refused-cleaned-up`.
    LinkRefused,
    /// `webhook-out-of-order`.
    Webhooks,
}

const GOALS: [Goal; 7] = [
    Goal::Lockout,
    Goal::DomainTaken,
    Goal::Enrollment,
    Goal::MaxDevices,
    Goal::RefreshRace,
    Goal::LinkRefused,
    Goal::Webhooks,
];

fn goal(world: &World) -> Goal {
    let services = world.config().services != ServicesMode::Off;
    let mattrax = world.config().provider == Provider::Mattrax;
    let mut goals: Vec<Goal> = GOALS
        .into_iter()
        .filter(|goal| match goal {
            Goal::LinkRefused => mattrax,
            Goal::Webhooks => services,
            _ => true,
        })
        .collect();
    if mattrax {
        goals.push(Goal::LinkRefused);
    }
    let index = crate::seams::splitmix(world.seed ^ 0x6041_0000) % goals.len() as u64;
    goals[index as usize]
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
        if world.credentials(actor).is_empty() {
            return vec![Action::SignIn { actor }];
        }
    }
    vec![match goal(world) {
        Goal::LinkRefused | Goal::Webhooks => {
            match crate::services::directed(prng, world, goal(world) == Goal::Webhooks) {
                Some(action) => action,
                None => return Vec::new(),
            }
        }
        Goal::RefreshRace => Action::RefreshRace {
            actor: Actor::Alice,
            index: 0,
            replicas: (replica, (replica + 1) % world.replicas()),
            wait: 400,
        },
        Goal::Lockout => lockout(prng, world, replica),
        Goal::DomainTaken => return domain(world, replica),
        Goal::Enrollment | Goal::MaxDevices => {
            let max = goal(world) == Goal::MaxDevices;
            let Some(tenant) = owned(world, Actor::Alice) else {
                return vec![create(world, Actor::Alice, replica)];
            };
            let wanted = |deployment: &DeploymentModel| {
                deployment.android && (!max || deployment.max_devices == Some(1))
            };
            let model = &world.tenants[tenant];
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
        .tenants
        .iter()
        .rposition(|tenant| tenant.live() && tenant.creator == creator)
}

/// A new tenant for `actor`, with a grant the world's server trusts.
pub(crate) fn create(world: &World, actor: Actor, replica: usize) -> Action {
    Action::CreateTenant {
        actor,
        replica,
        tenant: world.tenants.len(),
        creator: if crate::creators::trusts_key(world.config().services) {
            Creator::Key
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
    let model = &world.tenants[tenant];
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
        let model = &world.tenants[tenant];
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
                if claimable(*tenant).is_none() && world.domain_holder() != Some(*tenant) =>
            {
                steps.push(claim(*actor, *tenant));
            }
            Some(_) => {}
        }
    }
    let holder = world.domain_holder();
    for (actor, tenant) in tenants {
        let Some(tenant) = tenant else { continue };
        if holder.is_none() || holder.is_some_and(|holder| holder != tenant) {
            steps.push(claim(actor, tenant));
        }
    }
    steps
}
