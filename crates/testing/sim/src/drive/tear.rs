//! The world as a tear host. tear drives the same machine-simulator run as
//! [`explore_choices`](crate::drive::model::explore_choices): each step is one offer
//! by label, its delivery fate and the draw behind a generated action come
//! from tear's tape. A concurrent step (`round`) runs its deliveries and
//! generated actions together, and racing work is ordered by tear's
//! `StepScheduler`. Healing is the last step, so every passing trial also
//! passed the liveness check.
#![expect(
    clippy::disallowed_types,
    reason = "tear's scheduler hook hands out a std mutex; it is only locked between awaits"
)]

use std::sync::{Arc, Mutex, PoisonError};

use mttx_machine::sim::{self, Choice as SimChoice, Delivery, Driver, Offer, Part, Picker};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tear_host::{
    Choice, CoverRequirement, Failure, Host, HostCtx, Hosts, StepScheduler, Task, Test, TestInfo,
    World, g,
};

use crate::drive::model::{Input, Node, SimModel};
use crate::run::trace::Action;
use crate::seams::source::Prng;

/// The test's id.
pub const TEST_ID: &str = "mattrax";
/// The host's name.
pub const HOST: &str = "mattrax";
/// Steps per trial, the last of them healing.
pub const MAX_STEPS: u32 = 24;

/// One step: an offer by label. A delivery may carry a fate; the generated
/// action carries the draw its action is generated from.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Step {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fate: Option<Delivery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draw: Option<i64>,
    /// Whether the draw generates an action toward the trial's goal.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub goal: bool,
}

/// What a step did.
#[derive(Clone, Debug, Serialize)]
pub struct StepReply {
    pub applied: bool,
    pub healed: bool,
}

/// Picks with tear's scheduler.
struct TearPicker(Arc<Mutex<StepScheduler>>);

impl Picker for TearPicker {
    fn pick(&mut self, ready: &[&str]) -> Result<usize, String> {
        let tasks: Vec<Task> = ready.iter().map(|label| Task::new(*label)).collect();
        Ok(self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pick(&tasks))
    }
}

/// One trial's world, with the scheduler tear drives.
pub struct App {
    world: sim::World<SimModel>,
    sched: Arc<Mutex<StepScheduler>>,
}

/// One offer of a step, by label, with its fate and payload.
struct Wanted {
    label: String,
    fate: Option<Delivery>,
    payload: Option<String>,
}

/// Takes one step, then stops. Several offers make it a concurrent step;
/// one that is no longer on offer, or a message already taken, is left out.
struct Once(Option<Vec<Wanted>>);

impl Driver<SimModel> for Once {
    fn choose(
        &mut self,
        _world: &sim::World<SimModel>,
        offers: &[Offer<Node, Input>],
    ) -> Result<Option<SimChoice>, String> {
        let Some(wanted) = self.0.take() else {
            return Ok(None);
        };
        let mut parts: Vec<Part> = Vec::new();
        for want in wanted {
            let Some(index) = offers.iter().position(|offer| offer.label == want.label) else {
                continue;
            };
            let repeatable = matches!(offers[index].action, sim::Action::Input(_));
            if !repeatable && parts.iter().any(|part| part.index == index) {
                continue;
            }
            parts.push(Part {
                index,
                fate: want.fate,
                payload: want.payload,
            });
        }
        if parts.is_empty() {
            return Ok(None);
        }
        let first = parts.remove(0);
        Ok(Some(SimChoice {
            index: first.index,
            fate: first.fate,
            payload: first.payload,
            picks: Vec::new(),
            with: parts,
        }))
    }
}

/// Whether an offer can share a concurrent step.
fn shares(label: &str) -> bool {
    label == "act" || label.starts_with("deliver ")
}

/// The world's single host.
pub struct MattraxHost;

/// A tear failure naming the property, with the labelled choice trace to save
/// under `crates/testing/sim/regressions/` once the bug is fixed.
fn failure(failure: &sim::Failure) -> Failure {
    let trace = serde_json::to_string(&failure.trace).unwrap_or_default();
    Failure::assert(
        crate::drive::model::property_of(failure),
        format!("{}\nchoice trace: {trace}", failure.reason),
    )
}

/// Runs `steps` as one simulator step, concurrent when there are several.
fn run_step(app: &mut App, steps: Vec<Step>) -> Result<Vec<StepReply>, Failure> {
    let count = steps.len();
    if app.world.healed() {
        return Ok(vec![
            StepReply {
                applied: false,
                healed: true,
            };
            count
        ]);
    }
    let in_flight: Vec<Action> = app
        .world
        .net()
        .ready(app.world.now)
        .map(|message| message.body.clone())
        .collect();
    let mut wanted = Vec::with_capacity(count);
    for step in steps {
        let payload = match step.draw {
            Some(draw) => {
                let mut prng = Prng::new(draw.unsigned_abs());
                let action = app.world.model.with_world(|world| {
                    if step.goal {
                        world.directed_action(&mut prng, &in_flight)
                    } else {
                        world.generated_action(&mut prng)
                    }
                });
                Some(
                    serde_json::to_string(&action)
                        .map_err(|error| Failure::assert("driver", error.to_string()))?,
                )
            }
            None => None,
        };
        wanted.push(Wanted {
            label: step.label,
            fate: step.fate,
            payload,
        });
    }
    let before = app.world.steps();
    let outcome =
        sim::run(&mut app.world, &mut Once(Some(wanted))).map_err(|error| failure(&error))?;
    Ok(vec![
        StepReply {
            applied: outcome.steps > before,
            healed: outcome.healed,
        };
        count
    ])
}

impl Host for MattraxHost {
    type App = App;
    type Action = Step;
    type Reply = StepReply;
    type Snap = Value;

    fn open(&self, ctx: &HostCtx) -> Result<App, Failure> {
        let mut world = crate::drive::model::start(ctx.seed, u64::from(MAX_STEPS - 1))
            .map_err(|error| failure(&error))?;
        let sched = Arc::new(Mutex::new(StepScheduler::default()));
        let picker = Arc::clone(&sched);
        world
            .model
            .use_picker(Box::new(move || Box::new(TearPicker(Arc::clone(&picker)))));
        Ok(App { world, sched })
    }

    fn act(&self, app: &mut App, step: Step, _ctx: &HostCtx) -> Result<StepReply, Failure> {
        let mut replies = run_step(app, vec![step])?;
        Ok(replies.remove(0))
    }

    /// A concurrent step: deliveries and generated actions run together on
    /// the trial's runtime, interleaved by tear's scheduler at their real
    /// `.await` points. Anything else in the round runs first, on its own.
    fn round(
        &self,
        app: &mut App,
        steps: Vec<Step>,
        _ctx: &HostCtx,
    ) -> Result<Vec<StepReply>, Failure> {
        let mut replies: Vec<Option<StepReply>> = vec![None; steps.len()];
        let mut together = Vec::new();
        for (index, step) in steps.into_iter().enumerate() {
            if shares(&step.label) {
                together.push((index, step));
            } else {
                replies[index] = run_step(app, vec![step])?.pop();
            }
        }
        let (indexes, together): (Vec<usize>, Vec<Step>) = together.into_iter().unzip();
        if !together.is_empty() {
            for (index, reply) in indexes.into_iter().zip(run_step(app, together)?) {
                replies[index] = Some(reply);
            }
        }
        Ok(replies
            .into_iter()
            .map(|reply| {
                reply.unwrap_or(StepReply {
                    applied: false,
                    healed: false,
                })
            })
            .collect())
    }

    fn settle(&self, app: &mut App, _ctx: &HostCtx) -> Result<(), String> {
        app.world.model.settle()
    }

    fn observe(&self, app: &App, _ctx: &HostCtx) -> Option<Value> {
        Some(json!({
            "steps": app.world.steps(),
            "healed": app.world.healed(),
            "in_flight": app.world.net().len(),
        }))
    }

    fn scheduler<'a>(&'a self, app: &'a App) -> Option<&'a Mutex<StepScheduler>> {
        Some(&app.sched)
    }

    fn next_timer_ns(&self, app: &App) -> Option<u64> {
        app.world
            .timers()
            .earliest()
            .and_then(|at| u64::try_from(at.unix_timestamp_nanos()).ok())
    }
}

/// The labels every bounded tear run must reach in at least one trial. Tear's
/// steps drive the world, not the CLI or replay paths, so those labels are
/// required of the random trials only.
pub const COVER: &[&str] = &[
    "concurrent-completion",
    "refresh-race",
    "concurrent-approve",
    "lockout-refused",
    "wrong-code",
    "session-too-old",
    "domain-taken",
    "max-devices-reached",
    "response-dropped-after-commit",
    "crash-after-commit",
    "agent-crash-after-persist",
    "duplicate-delivery",
    "healed",
];

/// The Mattrax world under tear.
pub struct MattraxTest;

impl Test for MattraxTest {
    type State = ();
    type Action = Step;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: TEST_ID.to_owned(),
            description: Some(
                "Mattrax replicas on one depot: lost, copied, delayed and crashed requests, timers, restarts, then 97 hours of healing".to_owned(),
            ),
            max_steps: Some(MAX_STEPS),
            bug: None,
            services: None,
            hosts: vec![HOST.to_owned()],
            concurrency: Some(3),
            allow_pending: None,
            processes: None,
            cover: Some(
                COVER
                    .iter()
                    .map(|label| CoverRequirement {
                        label: (*label).to_owned(),
                        min_percent: 0.0,
                    })
                    .collect(),
            ),
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host(HOST, MattraxHost)
    }

    fn state(&self) {}

    fn choices(&self, w: &World<'_, ()>) -> Vec<Choice<Step>> {
        let app = w.app::<App>(HOST);
        if app.world.healed() {
            return Vec::new();
        }
        let exact = |label: &str| Step {
            label: label.to_owned(),
            fate: None,
            draw: None,
            goal: false,
        };
        if app.world.steps() + 1 >= u64::from(MAX_STEPS) {
            return vec![Choice::exact(exact("heal"))];
        }
        let mut choices = Vec::new();
        for offer in sim::offers(&app.world) {
            let label = offer.label.as_str();
            match offer.action {
                sim::Action::Deliver(_) => {
                    choices.push(Choice::exact(exact(label)).weight(6));
                    choices.push(
                        Choice::generated(
                            "faulty-delivery",
                            g::object([
                                ("label", g::constant(label)),
                                (
                                    "fate",
                                    g::object([
                                        (
                                            "calls",
                                            g::array(g::element(["answer", "time_out"])).max_len(3),
                                        ),
                                        ("crash_after_commit", g::option(g::int(1, 2))),
                                        ("drop_response", g::boolean()),
                                    ]),
                                ),
                            ]),
                        )
                        .weight(2),
                    );
                }
                sim::Action::Drop(_) | sim::Action::Duplicate(_) | sim::Action::Delay { .. } => {
                    choices.push(Choice::exact(exact(label)));
                }
                sim::Action::Fire(_) => choices.push(Choice::exact(exact(label)).weight(3)),
                sim::Action::Advance(_) => choices.push(Choice::exact(exact(label))),
                sim::Action::Restart(Node::Replica(_))
                | sim::Action::Partition(Node::Replica(_)) => {
                    choices.push(Choice::exact(exact(label)));
                }
                sim::Action::Reconnect(_) => choices.push(Choice::exact(exact(label)).weight(3)),
                sim::Action::Input(Input::Act) => {
                    choices.push(
                        Choice::generated(
                            "act",
                            g::object([
                                ("label", g::constant(label)),
                                ("draw", g::int(0, i64::from(i32::MAX))),
                            ]),
                        )
                        .weight(12),
                    );
                    choices.push(
                        Choice::generated(
                            "goal",
                            g::object([
                                ("label", g::constant(label)),
                                ("draw", g::int(0, i64::from(i32::MAX))),
                                ("goal", g::constant(true)),
                            ]),
                        )
                        .weight(40),
                    );
                }
                _ => {}
            }
        }
        choices
    }

    fn act(&self, w: &mut World<'_, ()>, step: Step) -> Result<(), Failure> {
        w.send(HOST, step);
        Ok(())
    }

    fn check(&self, w: &World<'_, ()>) -> Result<(), Failure> {
        let app = w.app::<App>(HOST);
        let reached = app.world.model.coverage();
        for label in COVER {
            if reached.contains(label) {
                w.collect(*label);
            }
        }
        Ok(())
    }
}

/// Serves the `mattrax` test over the channel tear gave the process.
///
/// # Errors
///
/// Returns tear's channel errors.
pub fn serve() -> std::io::Result<()> {
    tear_host::serve_tests(vec![Box::new(MattraxTest)])
}
