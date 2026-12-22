use std::collections::BTreeSet;

use time::{Duration, OffsetDateTime};

use super::{
    Action, CallFate, Choice, Config, Delivery, Driver, Env, FailureKind, Model, Offer, Replay,
    World, label, offers, run,
};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Msg {
    Request(u32),
    Ack(u32),
}

#[derive(Clone, Debug)]
enum Timer {
    Retry(u32),
}

#[derive(Clone, Debug)]
enum Input {
    Send(u32),
}

const CLIENT: &str = "client";
const SERVER: &str = "server";
const MESSAGES: u32 = 3;

/// A client sends requests and retries until acknowledged. The server acks what
/// it receives. Safe: every ack is for a received request. Converges: nothing
/// stays unacknowledged once healing has run.
#[derive(Debug, Default, PartialEq, Eq)]
struct Toy {
    sent: u32,
    pending: BTreeSet<u32>,
    received: BTreeSet<u32>,
    acked: BTreeSet<u32>,
    restarts: u32,
    crashes_seen: u32,
}

impl Toy {
    fn send(&mut self, env: &mut Env<'_, Self>, n: u32) {
        self.pending.insert(n);
        env.send(CLIENT, SERVER, Msg::Request(n));
        let seq = env.sequence(&CLIENT);
        env.after(
            Duration::seconds(10),
            label("retry", &CLIENT, seq, &n.to_string()),
            Timer::Retry(n),
        );
    }
}

impl Model for Toy {
    type Node = &'static str;
    type Msg = Msg;
    type Timer = Timer;
    type Input = Input;

    fn nodes(&self) -> Vec<&'static str> {
        vec![CLIENT, SERVER]
    }

    fn message_label(&self, msg: &Msg) -> String {
        match msg {
            Msg::Request(n) => format!("request {n}"),
            Msg::Ack(n) => format!("ack {n}"),
        }
    }

    fn inputs(&self, _now: OffsetDateTime) -> Vec<Input> {
        if self.sent < MESSAGES {
            vec![Input::Send(self.sent + 1)]
        } else {
            Vec::new()
        }
    }

    fn input_label(input: &Input) -> String {
        match input {
            Input::Send(n) => format!("send {n}"),
        }
    }

    fn deliver(
        &mut self,
        env: &mut Env<'_, Self>,
        from: &'static str,
        to: &'static str,
        msg: Msg,
        delivery: &Delivery,
    ) {
        if delivery.crashes_after(1) {
            self.crashes_seen += 1;
        }
        match (to, msg) {
            (SERVER, Msg::Request(n)) => {
                self.received.insert(n);
                env.send(SERVER, from, Msg::Ack(n));
            }
            (CLIENT, Msg::Ack(n)) => {
                self.pending.remove(&n);
                self.acked.insert(n);
            }
            _ => {}
        }
    }

    fn fire(&mut self, env: &mut Env<'_, Self>, timer: Timer) {
        let Timer::Retry(n) = timer;
        if self.pending.contains(&n) {
            env.send(CLIENT, SERVER, Msg::Request(n));
            let seq = env.sequence(&CLIENT);
            env.after(
                Duration::seconds(10),
                label("retry", &CLIENT, seq, &n.to_string()),
                Timer::Retry(n),
            );
        }
    }

    fn apply_input(&mut self, env: &mut Env<'_, Self>, input: Input) {
        let Input::Send(n) = input;
        self.sent = n;
        self.send(env, n);
    }

    fn restart(&mut self, _env: &mut Env<'_, Self>, _node: &&'static str) {
        self.restarts += 1;
    }

    fn check(&self, _now: OffsetDateTime) -> Result<(), String> {
        if self.acked.is_subset(&self.received) {
            Ok(())
        } else {
            Err(format!(
                "acked {:?} but received {:?}",
                self.acked, self.received
            ))
        }
    }

    fn converged(&self, _now: OffsetDateTime) -> Result<(), String> {
        if self.pending.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "requests {:?} are still unacknowledged",
                self.pending
            ))
        }
    }
}

fn start() -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH
}

fn config(seed: u64) -> Config {
    config_with_limit(seed, 40)
}

fn config_with_limit(seed: u64, step_limit: u64) -> Config {
    Config {
        seed,
        step_limit,
        horizon: Duration::hours(97),
    }
}

/// A seeded driver that picks uniformly among the offers and answers
/// deliveries with random call fates. Its choices are the trace.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

impl Driver<Toy> for Random {
    fn choose(
        &mut self,
        _world: &World<Toy>,
        offers: &[Offer<&'static str, Input>],
    ) -> Result<Option<Choice>, String> {
        let index = (self.next() as usize) % offers.len();
        let fate = Delivery {
            calls: vec![if self.next().is_multiple_of(2) {
                CallFate::Answer
            } else {
                CallFate::TimeOut
            }],
            crash_after_commit: self.next().is_multiple_of(5).then_some(1),
        };
        Ok(Some(Choice {
            index,
            fate: Some(fate),
        }))
    }
}

fn snapshot(world: &World<Toy>) -> String {
    format!("{:?} in-flight={}", world.model, world.net().len())
}

#[test]
fn offers_are_empty_before_anything_happens() {
    let world = World::new(Toy::default(), start(), config(1));
    let offered: Vec<String> = offers(&world)
        .into_iter()
        .map(|offer| offer.label)
        .collect();
    assert_eq!(
        offered,
        vec![
            "send 1",
            "partition client",
            "restart client",
            "partition server",
            "restart server"
        ]
    );
}

#[test]
fn a_taken_input_offers_delivery_and_faults_for_its_message() {
    let mut world = World::new(Toy::default(), start(), config(1));
    run(&mut world, &mut Scripted::new(vec!["send 1"])).expect("the script runs");
    let labels: Vec<String> = offers(&world)
        .into_iter()
        .map(|offer| offer.label)
        .collect();
    assert!(labels.contains(&"deliver client#1 request 1".to_owned()));
    assert!(labels.contains(&"drop client#1 request 1".to_owned()));
    assert!(labels.contains(&"duplicate client#1 request 1".to_owned()));
}

/// Takes the named offers in order, by label, then stops.
struct Scripted(Vec<&'static str>, usize);

impl Scripted {
    fn new(labels: Vec<&'static str>) -> Self {
        Self(labels, 0)
    }
}

impl<M: Model> Driver<M> for Scripted {
    fn choose(
        &mut self,
        _world: &World<M>,
        offers: &[Offer<M::Node, M::Input>],
    ) -> Result<Option<Choice>, String> {
        let Some(wanted) = self.0.get(self.1) else {
            return Ok(None);
        };
        self.1 += 1;
        let index = offers
            .iter()
            .position(|offer| offer.label == *wanted)
            .ok_or_else(|| format!("{wanted:?} is not on offer"))?;
        Ok(Some(Choice { index, fate: None }))
    }
}

#[test]
fn a_dropped_request_is_recovered_by_its_retry_after_healing() {
    let mut world = World::new(Toy::default(), start(), config_with_limit(1, 2));
    let stopped = run(
        &mut world,
        &mut Scripted::new(vec!["send 1", "drop client#1 request 1"]),
    )
    .expect("no failure before healing");
    assert!(!stopped.healed);
    assert_eq!(world.model.pending, BTreeSet::from([1]));

    let outcome = run(&mut world, &mut Scripted::new(vec!["heal"])).expect("healing converges");
    assert!(outcome.healed);
    assert!(world.model.pending.is_empty());
    assert_eq!(world.model.acked, BTreeSet::from([1]));
}

#[test]
fn a_partitioned_server_receives_nothing_until_healed() {
    let mut world = World::new(Toy::default(), start(), config_with_limit(1, 2));
    run(
        &mut world,
        &mut Scripted::new(vec!["send 1", "partition server"]),
    )
    .expect("no failure before healing");
    assert!(world.model.received.is_empty());
    assert!(
        offers(&world)
            .iter()
            .all(|offer| !matches!(offer.action, Action::Deliver(_)))
    );

    run(&mut world, &mut Scripted::new(vec!["heal"])).expect("healing reconnects and converges");
    assert_eq!(world.model.acked, BTreeSet::from([1]));
}

#[test]
fn a_delayed_message_waits_for_the_clock() {
    let mut world = World::new(Toy::default(), start(), config(1));
    let mut driver = Scripted::new(vec!["send 1", "delay client#1 request 1"]);
    run(&mut world, &mut driver).expect("the script runs");
    let labels: Vec<String> = offers(&world)
        .into_iter()
        .map(|offer| offer.label)
        .collect();
    assert!(!labels.contains(&"deliver client#1 request 1".to_owned()));
    assert!(labels.iter().any(|label| label.starts_with("advance ")));
}

#[test]
fn a_safety_violation_fails_with_its_trace() {
    struct Broken;
    impl Model for Broken {
        type Node = &'static str;
        type Msg = ();
        type Timer = ();
        type Input = ();
        fn nodes(&self) -> Vec<&'static str> {
            Vec::new()
        }
        fn message_label(&self, _: &()) -> String {
            String::new()
        }
        fn inputs(&self, _: OffsetDateTime) -> Vec<()> {
            vec![()]
        }
        fn input_label(_: &()) -> String {
            "poke".to_owned()
        }
        fn deliver(
            &mut self,
            _: &mut Env<'_, Self>,
            _: &'static str,
            _: &'static str,
            _: (),
            _: &Delivery,
        ) {
        }
        fn fire(&mut self, _: &mut Env<'_, Self>, _: ()) {}
        fn apply_input(&mut self, _: &mut Env<'_, Self>, _: ()) {}
        fn restart(&mut self, _: &mut Env<'_, Self>, _: &&'static str) {}
        fn check(&self, _: OffsetDateTime) -> Result<(), String> {
            Err("always broken".to_owned())
        }
        fn converged(&self, _: OffsetDateTime) -> Result<(), String> {
            Ok(())
        }
    }
    let mut world = World::new(Broken, start(), config(9));
    let failure = run(&mut world, &mut Scripted::new(vec!["poke"])).expect_err("the check fails");
    assert_eq!(failure.kind, FailureKind::Safety);
    assert_eq!(failure.reason, "always broken");
    assert_eq!(failure.trace.steps.len(), 1);
}

#[test]
fn a_replayed_trace_reproduces_the_run() {
    for seed in 0..20 {
        let mut world = World::new(Toy::default(), start(), config(seed));
        let outcome = run(
            &mut world,
            &mut Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
        )
        .unwrap_or_else(|failure| panic!("seed {seed}: {failure}"));
        assert!(outcome.healed, "seed {seed} did not heal");
        let trace = world.trace().clone();
        let expected = snapshot(&world);

        let mut replayed = World::new(Toy::default(), start(), config(seed));
        run(&mut replayed, &mut Replay::new(&trace))
            .unwrap_or_else(|failure| panic!("seed {seed} replay: {failure}"));
        assert_eq!(snapshot(&replayed), expected, "seed {seed}");
        assert_eq!(replayed.trace(), &trace, "seed {seed}");
    }
}

#[test]
fn a_replay_names_a_label_that_is_not_on_offer() {
    let mut world = World::new(Toy::default(), start(), config(3));
    run(&mut world, &mut Scripted::new(vec!["send 1"])).expect("the script runs");
    let mut trace = world.trace().clone();
    let Some(super::Step::Offer { label, .. }) = trace.steps.first_mut() else {
        panic!("the first step is an offer");
    };
    *label = "send 2".to_owned();

    let mut replayed = World::new(Toy::default(), start(), config(3));
    let failure = run(&mut replayed, &mut Replay::new(&trace)).expect_err("the label is missing");
    assert_eq!(failure.kind, FailureKind::Driver);
    assert!(failure.reason.contains("\"send 2\""), "{}", failure.reason);
}

#[test]
fn a_crash_flag_reaches_the_receiver() {
    let mut world = World::new(Toy::default(), start(), config(4));
    let driver = Scripted::new(vec!["send 1", "deliver client#1 request 1"]);
    struct Crash(Scripted);
    impl Driver<Toy> for Crash {
        fn choose(
            &mut self,
            world: &World<Toy>,
            offers: &[Offer<&'static str, Input>],
        ) -> Result<Option<Choice>, String> {
            let mut choice = self.0.choose(world, offers)?;
            if let Some(choice) = choice.as_mut() {
                choice.fate = Some(Delivery {
                    calls: Vec::new(),
                    crash_after_commit: Some(1),
                });
            }
            Ok(choice)
        }
    }
    run(&mut world, &mut Crash(driver)).expect("the script runs");
    assert_eq!(world.model.crashes_seen, 1);
}

#[test]
fn offers_have_the_same_labels_in_identical_worlds() {
    let a = World::new(Toy::default(), start(), config(5));
    let b = World::new(Toy::default(), start(), config(6));
    let labels = |world: &World<Toy>| -> Vec<String> {
        offers(world).into_iter().map(|offer| offer.label).collect()
    };
    assert_eq!(labels(&a), labels(&b));
}

#[tear_pbt::test]
fn random_runs_heal_to_convergence_and_replay_exactly(seed: u64) {
    let mut world = World::new(Toy::default(), start(), config(seed));
    let outcome =
        run(&mut world, &mut Random(seed | 1)).unwrap_or_else(|failure| panic!("{failure}"));
    assert!(outcome.healed);
    let trace = world.trace().clone();
    let expected = snapshot(&world);

    let mut replayed = World::new(Toy::default(), start(), config(seed));
    run(&mut replayed, &mut Replay::new(&trace)).unwrap_or_else(|failure| panic!("{failure}"));
    assert_eq!(snapshot(&replayed), expected);
}
