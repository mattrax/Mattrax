//! Action trials: a seeded generator picks actions from the state the world is
//! in, and a failing trace shrinks to the shortest sequence that still fails the
//! same property. The actions run through the machine simulator's one driver
//! ([`run_actions`](crate::drive::model::run_actions)), so a trace is a seed and its
//! actions, and it replays exactly.

use crate::domains::apple::AppleWorld;
use crate::domains::saml::SamlWorld;
use crate::domains::services::ServicesWorld;
use crate::state::env::Env;

use crate::access::creators::Creator;
use crate::access::people::{Actor, Grant, Role};
use crate::run::trace::{Action, EnrollTwist};
use crate::seams::source::Prng;
use mttx_domain::DevicePlatform;

/// What a generated creation carries: mostly a creator the world's server
/// trusts, sometimes one it must refuse.
pub(crate) fn creator(prng: &mut Prng, env: &Env) -> Creator {
    let services = env.config().services;
    match prng.below(100) {
        0..=13 => Creator::WrongSecret,
        14..=19 => Creator::Services,
        _ if crate::access::creators::trusts_secret(services)
            && crate::access::creators::trusts_services(services) =>
        {
            if prng.chance(50) {
                Creator::Secret
            } else {
                Creator::Services
            }
        }
        _ if crate::access::creators::trusts_secret(services) => Creator::Secret,
        _ => Creator::Services,
    }
}

/// Chooses the next action from what the world allows. The choices are weighted
/// toward valid actions, and valid-looking invalid ones (stale versions, other
/// people's tenants, signed-out sessions) come up on purpose.
pub(crate) fn generate(
    prng: &mut Prng,
    env: &Env,
    services: &ServicesWorld,
    saml: &SamlWorld,
    apple: &AppleWorld,
) -> Action {
    let actor = prng.pick(&Actor::ALL);
    let replica = prng.below(env.replica_count());
    let tenants = env.tenant_count();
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
            creator: creator(prng, env),
        }
    };
    if env.credentials(actor).is_empty() && prng.chance(70) {
        return Action::SignIn { actor };
    }
    if let Some(action) = match prng.below(100) {
        0..=11 => crate::domains::services::generate(prng, env, services),
        12..=15 => crate::domains::apple::generate(prng, env, apple),
        16..=20 => crate::domains::ci::generate(prng, env),
        21..=24 => crate::domains::saml::generate(prng, env, saml),
        25..=38 => crate::domains::lifecycle::generate(prng, env),
        39..=41 => crate::domains::drafts::generate(prng, env),
        _ => None,
    } {
        return action;
    }
    let roll = prng.below(100);
    if tenants == 0 && roll >= 8 {
        return create(prng);
    }
    if prng.chance(14) {
        let services = env.config().services != crate::access::creators::ServicesMode::Off;
        let account = services && prng.chance(40);
        return if (account && !env.cli_account(actor))
            || (!account && !env.cli_session_usable(actor) && prng.chance(70))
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
        .filter(|&tenant| env.tenant(tenant).platform_count(DevicePlatform::Android) > 0)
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
                let model = env.tenant(tenant);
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
            env.tenant(tenant).creator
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
        let first = prng.below(env.replica_count());
        return Action::RefreshRace {
            actor,
            index: prng.below(4),
            replicas: (first, (first + 1) % env.replica_count()),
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
            if env.credentials(actor).len() >= 3 {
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
            let creator = env.tenant(tenant).creator;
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
                extras: generate_extras(prng, env, saml, apple, tenant),
            }
        }
        50..=73 => {
            let waiting: Vec<usize> = (0..tenants)
                .filter(|&tenant| {
                    let model = env.tenant(tenant);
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
            let model = env.tenant(tenant);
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
                .filter(|&tenant| env.tenant(tenant).deployments.len() >= 2)
                .collect();
            if racing.is_empty() {
                return create(prng);
            }
            let tenant = prng.pick(&racing);
            let versions: Vec<u32> = env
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
            let other_replica = (replica + 1 + prng.below(env.replica_count().max(2) - 1))
                % env.replica_count().max(1);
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
                _ => 3600 + prng.next_u64() % crate::run::config::MAX_ADVANCE,
            },
        },
    }
}

/// Draws the parts of a generated configuration each module owns: the domain
/// claim, Apple enrollment, token providers and a SAML provider.
fn generate_extras(
    prng: &mut Prng,
    env: &Env,
    saml: &SamlWorld,
    apple: &AppleWorld,
    tenant: usize,
) -> crate::access::grants::Extras {
    let mut extras = crate::access::grants::Extras {
        domain: prng.chance(20),
        ..crate::access::grants::Extras::default()
    };
    crate::domains::apple::generate_extras(prng, env, apple, tenant, &mut extras);
    crate::domains::ci::generate_extras(prng, tenant, &mut extras);
    crate::domains::saml::generate_extras(prng, saml, tenant, &mut extras);
    extras
}
