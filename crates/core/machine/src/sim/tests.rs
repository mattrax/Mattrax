use std::collections::BTreeSet;

use time::{Duration, OffsetDateTime};

use super::{
    Action, CallFate, Choice, Config, Delivery, Driver, Env, Exhaust, FailureKind, Model, Offer,
    Replay, World, exhaust, label, offers, run,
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

    fn apply_input(&mut self, env: &mut Env<'_, Self>, input: Input, _payload: Option<&str>) {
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
            ..Delivery::default()
        };
        Ok(Some(Choice {
            index,
            fate: Some(fate),
            ..Choice::default()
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
        Ok(Some(Choice {
            index,
            ..Choice::default()
        }))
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
    assert!(labels.contains(&"advance".to_owned()));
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
        fn apply_input(&mut self, _: &mut Env<'_, Self>, _: (), _: Option<&str>) {}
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

/// Sends two requests, then delivers both in one concurrent step.
struct Together;

impl Driver<Toy> for Together {
    fn choose(
        &mut self,
        _world: &World<Toy>,
        offers: &[Offer<&'static str, Input>],
    ) -> Result<Option<Choice>, String> {
        let find = |label: &str| offers.iter().position(|offer| offer.label == label);
        if let Some(index) = find("send 1").or_else(|| find("send 2")) {
            return Ok(Some(Choice {
                index,
                ..Choice::default()
            }));
        }
        let (Some(first), Some(second)) = (
            find("deliver client#1 request 1"),
            find("deliver client#3 request 2"),
        ) else {
            return Ok(None);
        };
        Ok(Some(Choice {
            index: first,
            with: vec![super::Part {
                index: second,
                ..super::Part::default()
            }],
            ..Choice::default()
        }))
    }
}

#[test]
fn a_concurrent_step_delivers_together_and_replays() {
    let mut world = World::new(Toy::default(), start(), config(9));
    run(&mut world, &mut Together).expect("the round runs");
    assert_eq!(world.model.received, BTreeSet::from([1, 2]));
    assert_eq!(world.steps(), 3);
    let trace = world.trace().clone();
    assert!(
        trace
            .steps
            .iter()
            .any(|step| matches!(step, super::Step::Offer { with, .. } if with.len() == 1)),
        "{trace:?}"
    );
    let mut replayed = World::new(Toy::default(), start(), config(9));
    let mut replay = Replay::new(&trace);
    run(&mut replayed, &mut replay).expect("the round replays");
    assert_eq!(snapshot(&replayed), snapshot(&world));
    assert_eq!(replayed.trace(), &trace);
}

#[test]
fn only_deliveries_and_inputs_share_a_step() {
    let mut world = World::new(Toy::default(), start(), config(10));
    struct WithRestart;
    impl Driver<Toy> for WithRestart {
        fn choose(
            &mut self,
            _world: &World<Toy>,
            offers: &[Offer<&'static str, Input>],
        ) -> Result<Option<Choice>, String> {
            let find = |label: &str| offers.iter().position(|offer| offer.label == label);
            Ok(Some(Choice {
                index: find("send 1").ok_or("send 1 is on offer")?,
                with: vec![super::Part {
                    index: find("restart server").ok_or("restart is on offer")?,
                    ..super::Part::default()
                }],
                ..Choice::default()
            }))
        }
    }
    let failure = run(&mut world, &mut WithRestart).expect_err("a restart can't share a step");
    assert_eq!(failure.kind, FailureKind::Driver);
    assert!(
        failure.reason.contains("restart server"),
        "{}",
        failure.reason
    );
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
                    crash_after_commit: Some(1),
                    ..Delivery::default()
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

mod interleaving {
    use std::cell::RefCell;
    use std::future::Future;
    use std::pin::Pin;
    use std::rc::Rc;
    use std::task::{Context, Poll, Waker};

    use super::super::{FirstReady, Picker, Recording, Scripted, Trace, interleave};

    /// Yields once, waking itself, so every step is a scheduling point.
    struct YieldNow(bool);

    impl Future for YieldNow {
        type Output = ();

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
            if self.0 {
                Poll::Ready(())
            } else {
                self.0 = true;
                cx.waker().wake_by_ref();
                Poll::Pending
            }
        }
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        let mut future = std::pin::pin!(future);
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
                return output;
            }
        }
    }

    fn race(picker: &mut dyn Picker) -> Vec<&'static str> {
        let log = Rc::new(RefCell::new(Vec::new()));
        let task = |name: &'static str| {
            let log = Rc::clone(&log);
            let future: Pin<Box<dyn Future<Output = ()>>> = Box::pin(async move {
                for _ in 0..3 {
                    log.borrow_mut().push(name);
                    YieldNow(false).await;
                }
            });
            (name.to_owned(), future)
        };
        block_on(interleave(vec![task("a"), task("b")], picker)).expect("the picks apply");
        log.borrow().clone()
    }

    /// Picks the last ready task.
    struct Last;

    impl Picker for Last {
        fn pick(&mut self, ready: &[&str]) -> Result<usize, String> {
            Ok(ready.len() - 1)
        }
    }

    #[test]
    fn a_picker_decides_the_interleaving_and_a_recording_replays_it() {
        assert_eq!(race(&mut FirstReady), ["a", "a", "a", "b", "b", "b"]);
        let mut recording = Recording::new(Last);
        let order = race(&mut recording);
        assert_ne!(order, race(&mut FirstReady));
        let picks = recording.take();
        assert!(picks.iter().all(|(label, _)| label == "a | b"));
        let mut replay = Scripted::new(picks);
        assert_eq!(race(&mut replay), order);
        assert!(replay.is_done());
    }

    #[test]
    fn a_replayed_pick_for_other_labels_fails_loudly() {
        let mut replay = Scripted::new(vec![("x | y".to_owned(), 1)]);
        let error = block_on(interleave::<()>(
            vec![
                ("a".to_owned(), Box::pin(YieldNow(false))),
                ("b".to_owned(), Box::pin(YieldNow(false))),
            ],
            &mut replay,
        ))
        .expect_err("the labels differ");
        assert!(error.contains("\"x | y\""), "{error}");
    }

    #[test]
    fn a_trace_round_trips_through_json() {
        let trace = Trace {
            seed: 7,
            steps: vec![
                super::super::Step::Offer {
                    label: "act".to_owned(),
                    fate: None,
                    payload: Some("{}".to_owned()),
                    with: vec![super::super::RoundPart {
                        label: "deliver client#1".to_owned(),
                        fate: Some(super::super::Delivery::default()),
                        payload: None,
                    }],
                },
                super::super::Step::Pick {
                    label: "a | b".to_owned(),
                    index: 1,
                },
            ],
        };
        let json = serde_json::to_string(&trace).expect("the trace serializes");
        let back: Trace = serde_json::from_str(&json).expect("the trace parses");
        assert_eq!(back, trace);
    }
}

/// Two requests race. The client sends `1` and `2`, and the server records
/// arrival order. The check fails only when `2` arrives before `1`, so a
/// search has to pick that interleaving.
#[derive(Debug, Default, PartialEq, Eq)]
struct Racy {
    sent: BTreeSet<u32>,
    received: Vec<u32>,
}

impl Model for Racy {
    type Node = &'static str;
    type Msg = u32;
    type Timer = ();
    type Input = u32;

    fn nodes(&self) -> Vec<&'static str> {
        vec![CLIENT, SERVER]
    }

    fn message_label(&self, msg: &u32) -> String {
        format!("request {msg}")
    }

    fn inputs(&self, _now: OffsetDateTime) -> Vec<u32> {
        [1, 2]
            .into_iter()
            .filter(|n| !self.sent.contains(n))
            .collect()
    }

    fn input_label(input: &u32) -> String {
        format!("send {input}")
    }

    fn deliver(
        &mut self,
        _env: &mut Env<'_, Self>,
        _from: &'static str,
        to: &'static str,
        msg: u32,
        _delivery: &Delivery,
    ) {
        if to == SERVER {
            self.received.push(msg);
        }
    }

    fn fire(&mut self, _env: &mut Env<'_, Self>, _timer: ()) {}

    fn apply_input(&mut self, env: &mut Env<'_, Self>, input: u32, _payload: Option<&str>) {
        self.sent.insert(input);
        env.send(CLIENT, SERVER, input);
    }

    fn restart(&mut self, _env: &mut Env<'_, Self>, _node: &&'static str) {}

    fn check(&self, _now: OffsetDateTime) -> Result<(), String> {
        if self.received == [2] && self.sent.contains(&1) {
            Err("2 arrived before 1".to_owned())
        } else {
            Ok(())
        }
    }

    fn converged(&self, _now: OffsetDateTime) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn the_toy_is_exhausted_at_a_small_step_limit() {
    let make = |limit| World::new(Toy::default(), start(), config_with_limit(0, limit));
    let deepened = exhaust(make, 3, &Exhaust::default()).expect("the toy converges");
    assert!(deepened.complete);
    assert!(deepened.runs > 1);

    let single = exhaust(
        make,
        3,
        &Exhaust {
            deepen: false,
            ..Exhaust::default()
        },
    )
    .expect("the toy converges");
    assert!(single.complete);
    assert!(single.runs < deepened.runs);
}

#[test]
fn a_bug_at_one_interleaving_is_found_with_its_shortest_trace() {
    let make = |limit| World::new(Racy::default(), start(), config_with_limit(0, limit));
    let failure =
        exhaust(make, 3, &Exhaust::default()).expect_err("the race is found within 3 steps");
    assert_eq!(failure.kind, FailureKind::Safety);
    assert_eq!(failure.reason, "2 arrived before 1");
    let offered = failure
        .trace
        .steps
        .iter()
        .filter(|step| matches!(step, super::Step::Offer { label, .. } if label != "heal"))
        .count();
    assert_eq!(offered, 3, "{:?}", failure.trace);

    let mut replayed = World::new(Racy::default(), start(), config_with_limit(0, 3));
    let replay = run(&mut replayed, &mut Replay::new(&failure.trace))
        .expect_err("the trace reproduces the failure");
    assert_eq!(replay.reason, failure.reason);
}
