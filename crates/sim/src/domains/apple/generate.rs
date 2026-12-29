use crate::run::trace::AppleAction;
use crate::run::trace::{Answer, ScepTwist, Stage};

use mttx_depot::DevicePlatform;

use super::device::*;
use super::*;
use crate::access::grants::Extras;
use crate::access::people::Actor;
use crate::run::trace::Action;
use crate::seams::source::Prng;
use crate::state::env::Env;

/// Turns Apple enrollment on in some generated configurations, and keeps it on
/// in most once it is. Validation refuses it without an APNs certificate, so
/// only tenants holding one get it.
pub(crate) fn generate_extras(
    prng: &mut Prng,
    env: &Env,
    apple: &AppleWorld,
    tenant: usize,
    extras: &mut Extras,
) {
    if !apple.certified.contains(&tenant) {
        return;
    }
    let model = &env.tenant(tenant);
    let on = model
        .active
        .and_then(|version| model.deployment(version))
        .is_some_and(|deployment| deployment.extras.apple);
    extras.apple = prng.chance(if on { 85 } else { 15 });
}

/// Picks one of this module's actions, or `None` when none applies now.
pub(crate) fn generate(prng: &mut Prng, env: &Env, apple: &AppleWorld) -> Option<Action> {
    let live: Vec<usize> = (0..env.tenant_count())
        .filter(|&tenant| env.tenant(tenant).live())
        .collect();
    if live.is_empty() {
        return None;
    }
    let tenant = prng.pick(&live);
    let replica = prng.below(env.replica_count());
    let model = &env.tenant(tenant);
    let creator = model.creator;
    let apple_on = model
        .active
        .and_then(|version| model.deployment(version))
        .is_some_and(|deployment| deployment.extras.apple);
    let actor = if prng.chance(60) {
        creator
    } else {
        prng.pick(&Actor::ALL)
    };
    let certified = apple.certified.contains(&tenant);
    let action = if !certified && prng.chance(if apple_on { 0 } else { 70 }) {
        if prng.chance(80) {
            AppleAction::InstallApns { tenant }
        } else {
            AppleAction::EnableApple { replica, tenant }
        }
    } else if !apple_on && prng.chance(70) {
        AppleAction::EnableApple { replica, tenant }
    } else {
        let devices = env.tenant(tenant).platform_count(DevicePlatform::Apple);
        let device = prng.below(devices.max(1));
        match prng.below(100) {
            _ if devices == 0 => enroll(prng, actor, replica, tenant, None),
            0..=29 => enroll(prng, actor, replica, tenant, None),
            30..=34 => enroll(prng, actor, replica, tenant, Some(device)),
            35..=59 => AppleAction::CheckIn {
                replica,
                tenant,
                device,
                answer: prng.pick(&[
                    Answer::Acknowledged,
                    Answer::Acknowledged,
                    Answer::Error,
                    Answer::NotNow,
                    Answer::Lost,
                ]),
            },
            60..=84 => AppleAction::QueueAction {
                actor: if prng.chance(80) { creator } else { actor },
                replica,
                tenant,
                device,
                action: prng.pick(&SIMULATED),
            },
            85..=89 => AppleAction::CancelAction {
                actor: if prng.chance(80) { creator } else { actor },
                replica,
                tenant,
                device,
            },
            90..=94 => AppleAction::TokenUpdate {
                replica,
                tenant,
                device,
            },
            _ => AppleAction::CheckOut {
                replica,
                tenant,
                device,
            },
        }
    };
    Some(Action::Apple(action))
}

pub(super) fn enroll(
    prng: &mut Prng,
    actor: Actor,
    replica: usize,
    tenant: usize,
    device: Option<usize>,
) -> AppleAction {
    AppleAction::Enroll {
        actor,
        replica,
        tenant,
        shared: prng.chance(25),
        device,
        scep: prng.pick(&[
            ScepTwist::None,
            ScepTwist::None,
            ScepTwist::None,
            ScepTwist::WrongChallenge,
            ScepTwist::Replay,
            ScepTwist::Concurrent,
        ]),
        stage: prng.pick(&[
            Stage::Enrolled,
            Stage::Enrolled,
            Stage::Enrolled,
            Stage::Enrolled,
            Stage::Authenticated,
            Stage::Certificate,
        ]),
    }
}
