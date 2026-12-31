use jiff::{SignedDuration, Timestamp};

use std::marker::PhantomData;

use crate::check::{Limits, Spec, Stepped, ViolationKind, explore};
use crate::table::{Coverage, Row, drive};
use crate::{Answer, Wait, WaitEffect, WaitError, WaitEvent, WaitFailure};
use crate::{
    Cx, Embed, Entropy, Kind, Machine, Next, StoredState, Table, WaitState, embed, run, transitions,
};

struct Fixed;

impl Entropy for Fixed {
    fn fill_bytes(&self, dst: &mut [u8]) {
        dst.fill(7);
    }
}

fn cx_at(seconds: i64) -> Cx<'static> {
    static FIXED: Fixed = Fixed;
    Cx {
        now: Timestamp::UNIX_EPOCH + SignedDuration::from_secs(seconds),
        entropy: &FIXED,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
enum Shape {
    Unit,
    Tuple(u8),
    Named { value: u8 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, StoredState)]
enum Queue {
    NotNow,
    #[stored(rename = "done-ok")]
    Done,
    Queued,
}

#[test]
fn kind_names_every_variant_shape() {
    assert_eq!(Shape::Unit.kind(), "Unit");
    assert_eq!(Shape::Tuple(1).kind(), "Tuple");
    assert_eq!(Shape::Named { value: 2 }.kind(), "Named");
    assert_eq!(crate::kind_of::<Shape>(None), "_");
}

#[test]
fn stored_state_uses_snake_case_and_renames() {
    assert_eq!(Queue::STORED, &["not_now", "done-ok", "queued"]);
    assert_eq!(Queue::NotNow.as_str(), "not_now");
    assert_eq!(Queue::Done.as_str(), "done-ok");
    assert_eq!(Queue::check_list(), "'not_now', 'done-ok', 'queued'");
}

#[test]
fn stored_state_parse_rejects_unknown_values() {
    assert_eq!(Queue::parse("done-ok"), Some(Queue::Done));
    assert_eq!(Queue::parse("done"), None);
    assert_eq!(Queue::parse(""), None);
    assert_eq!(Queue::parse("NotNow"), None);
}

#[tear_pbt::test]
fn stored_state_round_trips_every_variant(index: u8) {
    let all = [Queue::NotNow, Queue::Done, Queue::Queued];
    let variant = all[usize::from(index) % all.len()];
    assert_eq!(Queue::parse(variant.as_str()), Some(variant));
}

#[tear_pbt::test]
fn stored_state_parse_only_accepts_listed_values(value: String) {
    match Queue::parse(&value) {
        Some(variant) => assert!(Queue::STORED.contains(&variant.as_str())),
        None => assert!(!Queue::STORED.contains(&value.as_str())),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
enum Handoff {
    Pending { attempts: u8 },
    SignedIn(String),
    Confirmed,
}

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
enum HandoffEvent {
    Start(u8),
    SignIn(String),
    Confirm,
    Deny,
}

struct HandoffMachine;

impl Machine for HandoffMachine {
    type State = Handoff;
    type Event = HandoffEvent;
    type Effect = &'static str;
    type Error = &'static str;

    fn step(
        state: Option<&Handoff>,
        event: HandoffEvent,
        _cx: &Cx<'_>,
    ) -> Result<Next<Self>, &'static str> {
        match (state, event) {
            (None, HandoffEvent::Start(attempts)) => Ok(Next::new(
                Some(Handoff::Pending { attempts }),
                vec!["show-code"],
            )),
            (Some(Handoff::Pending { .. }), HandoffEvent::SignIn(user)) => {
                Ok(Next::new(Some(Handoff::SignedIn(user)), vec![]))
            }
            (Some(Handoff::SignedIn(_)), HandoffEvent::Confirm) => {
                Ok(Next::new(Some(Handoff::Confirmed), vec!["granted"]))
            }
            (Some(Handoff::Pending { .. } | Handoff::SignedIn(_)), HandoffEvent::Deny) => {
                Ok(Next::new(None, vec!["deleted"]))
            }
            _ => Err("refused"),
        }
    }
}

transitions! {
    HandoffMachine {
        _ : Start => Pending,
        Pending : SignIn => SignedIn,
        SignedIn : Confirm => Confirmed,
        Pending : Deny => _,
        SignedIn : Deny => _,
    }
}

fn handoff_event(byte: u8) -> HandoffEvent {
    match byte % 4 {
        0 => HandoffEvent::Start(byte / 4),
        1 => HandoffEvent::SignIn(format!("user-{}", byte / 4)),
        2 => HandoffEvent::Confirm,
        _ => HandoffEvent::Deny,
    }
}

#[test]
fn run_records_the_starting_state_and_the_event() {
    let transition = run::<HandoffMachine>(None, HandoffEvent::Start(3), &cx_at(0))
        .expect("creation is allowed");
    assert_eq!(transition.from(), None);
    assert_eq!(transition.event(), "Start");
    assert_eq!(transition.to(), Some(&Handoff::Pending { attempts: 3 }));
    assert_eq!(transition.effects(), &["show-code"]);
}

#[test]
fn refused_events_produce_no_transition_and_keep_the_state() {
    let pending = Handoff::Pending { attempts: 1 };
    let refused = run::<HandoffMachine>(Some(&pending), HandoffEvent::Confirm, &cx_at(0));
    assert_eq!(refused.err(), Some("refused"));
}

#[test]
fn transition_into_parts_returns_the_starting_state() {
    let pending = Handoff::Pending { attempts: 1 };
    let transition = run::<HandoffMachine>(
        Some(&pending),
        HandoffEvent::SignIn("ada".to_owned()),
        &cx_at(0),
    )
    .expect("sign-in is allowed");
    let (from, next) = transition.into_parts();
    assert_eq!(from, Some(pending));
    assert_eq!(next.state, Some(Handoff::SignedIn("ada".to_owned())));
}

#[test]
fn table_allows_exactly_the_declared_moves() {
    let pending = Handoff::Pending { attempts: 0 };
    let signed = Handoff::SignedIn(String::new());
    assert!(HandoffMachine::allowed(None, Some(&pending)));
    assert!(HandoffMachine::allowed(Some(&pending), Some(&signed)));
    assert!(HandoffMachine::allowed(Some(&signed), None));
    assert!(!HandoffMachine::allowed(
        Some(&pending),
        Some(&Handoff::Confirmed)
    ));
    assert!(!HandoffMachine::allowed(None, Some(&Handoff::Confirmed)));
}

#[test]
fn mermaid_draws_every_row_with_none_as_the_start_and_end() {
    assert_eq!(
        HandoffMachine::mermaid(),
        "stateDiagram-v2\n    [*] --> Pending : Start\n    Pending --> SignedIn : SignIn\n    SignedIn --> Confirmed : Confirm\n    Pending --> [*] : Deny\n    SignedIn --> [*] : Deny\n",
    );
}

#[test]
fn exhaustive_script_reaches_every_row() {
    let mut coverage = Coverage::new::<HandoffMachine>();
    let scripts: [&[u8]; 3] = [&[0, 5, 2], &[0, 3], &[0, 1, 3]];
    for script in scripts {
        let events = script.iter().copied().map(handoff_event);
        drive::<HandoffMachine>(events, &cx_at(0), &mut coverage, |_| {})
            .expect("every accepted transition is a row");
    }
    assert_eq!(coverage.missing(), Vec::new());
}

#[tear_pbt::test]
fn every_accepted_transition_is_a_table_row(bytes: Vec<u8>) {
    let mut coverage = Coverage::new::<HandoffMachine>();
    let events = bytes.into_iter().map(handoff_event);
    drive::<HandoffMachine>(events, &cx_at(0), &mut coverage, |_| {})
        .expect("every accepted transition is a row");
}

#[test]
fn failed_refusals_leave_the_state_unchanged() {
    let mut coverage = Coverage::new::<HandoffMachine>();
    let mut seen = Vec::new();
    let events = [
        handoff_event(0),
        HandoffEvent::Confirm,
        HandoffEvent::Start(9),
    ];
    let state = drive::<HandoffMachine>(events, &cx_at(0), &mut coverage, |state| {
        seen.push(state.cloned());
    })
    .expect("refusals are not violations");
    assert_eq!(state, Some(Handoff::Pending { attempts: 0 }));
    assert_eq!(seen.len(), 3);
    assert!(
        seen.iter()
            .all(|state| state == &Some(Handoff::Pending { attempts: 0 }))
    );
}

struct Parent;

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
enum ParentState {
    Waiting(WaitState),
}

crate::transitions! {
    Parent {
        _ : Child => Waiting,
        Waiting : Child => Waiting,
        Waiting : Child => _,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
enum ParentEvent {
    Child(WaitEvent<u8>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ParentEffect {
    Child(WaitEffect<u8>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ParentError {
    Child(WaitError),
}

impl Machine for Parent {
    type State = ParentState;
    type Event = ParentEvent;
    type Effect = ParentEffect;
    type Error = ParentError;

    fn step(
        state: Option<&ParentState>,
        event: ParentEvent,
        cx: &Cx<'_>,
    ) -> Result<Next<Self>, ParentError> {
        let ParentEvent::Child(event) = event;
        let child = state.map(|ParentState::Waiting(child)| child);
        let embedded = embed::<Parent, Wait<u8>>(child, event, cx)?;
        Ok(Next::new(
            embedded.state.map(ParentState::Waiting),
            embedded.effects,
        ))
    }
}

impl Embed<Wait<u8>> for Parent {
    fn lift_effect(effect: WaitEffect<u8>) -> ParentEffect {
        ParentEffect::Child(effect)
    }

    fn lift_error(error: WaitError) -> ParentError {
        ParentError::Child(error)
    }
}

#[test]
fn embedded_child_effects_and_errors_are_lifted() {
    let started = run::<Parent>(
        None,
        ParentEvent::Child(WaitEvent::Start {
            interval: SignedDuration::from_secs(5),
            deadline: Timestamp::UNIX_EPOCH + SignedDuration::from_secs(60),
        }),
        &cx_at(0),
    )
    .expect("start is allowed");
    assert_eq!(started.effects(), &[ParentEffect::Child(WaitEffect::Poll)]);

    let state = started.to().cloned();
    let refused = run::<Parent>(
        state.as_ref(),
        ParentEvent::Child(WaitEvent::Due),
        &cx_at(0),
    );
    assert_eq!(
        refused.err(),
        Some(ParentError::Child(WaitError::NotWaiting))
    );
}

#[test]
fn wait_polls_sleeps_and_completes() {
    let mut coverage = Coverage::new::<Wait<u8>>();
    let deadline = Timestamp::UNIX_EPOCH + SignedDuration::from_secs(100);
    let events = vec![
        WaitEvent::Start {
            interval: SignedDuration::from_secs(10),
            deadline,
        },
        WaitEvent::Answer(Answer::Pending),
        WaitEvent::Due,
        WaitEvent::Answer(Answer::Ready(42)),
    ];
    let mut effects = Vec::new();
    let mut state = None;
    for (index, event) in events.into_iter().enumerate() {
        let cx = cx_at(i64::try_from(index).expect("small index") * 10);
        let transition = run::<Wait<u8>>(state.as_ref(), event, &cx).expect("script is legal");
        coverage
            .record(&transition)
            .expect("accepted transitions are rows");
        effects.extend(transition.effects().iter().cloned());
        state = transition.into_parts().1.state;
    }
    assert_eq!(
        effects,
        vec![
            WaitEffect::Poll,
            WaitEffect::Sleep(SignedDuration::from_secs(10)),
            WaitEffect::Poll,
            WaitEffect::Done(42),
        ]
    );
    assert_eq!(state, Some(WaitState::Done));
    assert_eq!(
        coverage.missing(),
        vec![
            Row::new("Polling", "Answer", "Failed"),
            Row::new("Sleeping", "Due", "Failed"),
        ]
    );
}

#[test]
fn wait_times_out_at_the_deadline() {
    let deadline = Timestamp::UNIX_EPOCH + SignedDuration::from_secs(15);
    let start = run::<Wait<u8>>(
        None,
        WaitEvent::Start {
            interval: SignedDuration::from_secs(10),
            deadline,
        },
        &cx_at(0),
    )
    .expect("start");
    let state = start.to().cloned();
    let sleeping = run::<Wait<u8>>(
        state.as_ref(),
        WaitEvent::Answer(Answer::Pending),
        &cx_at(0),
    )
    .expect("pending");
    let state = sleeping.to().cloned();
    let due = run::<Wait<u8>>(state.as_ref(), WaitEvent::Due, &cx_at(10)).expect("due");
    assert_eq!(due.effects(), &[WaitEffect::Poll]);
    let state = due.to().cloned();
    let late = run::<Wait<u8>>(
        state.as_ref(),
        WaitEvent::Answer(Answer::Pending),
        &cx_at(20),
    )
    .expect("pending after deadline");
    assert_eq!(late.effects(), &[WaitEffect::Failed(WaitFailure::TimedOut)]);
    assert_eq!(late.to(), Some(&WaitState::Failed));
}

#[test]
fn wait_refuses_zero_intervals_and_early_wakeups() {
    let zero = run::<Wait<u8>>(
        None,
        WaitEvent::Start {
            interval: SignedDuration::ZERO,
            deadline: Timestamp::UNIX_EPOCH,
        },
        &cx_at(0),
    );
    assert_eq!(zero.err(), Some(WaitError::ZeroInterval));

    let sleeping = WaitState::Sleeping {
        interval: SignedDuration::from_secs(10),
        deadline: Timestamp::UNIX_EPOCH + SignedDuration::from_secs(100),
        next_at: Timestamp::UNIX_EPOCH + SignedDuration::from_secs(10),
    };
    let early = run::<Wait<u8>>(Some(&sleeping), WaitEvent::Due, &cx_at(5));
    assert_eq!(early.err(), Some(WaitError::TooEarly));
}

#[tear_pbt::test]
fn wait_is_absorbing_and_keeps_its_deadline(ops: Vec<u8>) {
    let deadline = Timestamp::UNIX_EPOCH + SignedDuration::from_secs(50);
    let mut coverage = Coverage::new::<Wait<u8>>();
    let mut state: Option<WaitState> = None;
    let mut seconds = 0;
    let mut finished = false;
    let mut events = vec![WaitEvent::Start {
        interval: SignedDuration::from_secs(5),
        deadline,
    }];
    events.extend(ops.iter().map(|op| match op % 4 {
        0 => WaitEvent::Due,
        1 => WaitEvent::Answer(Answer::Pending),
        2 => WaitEvent::Answer(Answer::Ready(*op)),
        _ => WaitEvent::Answer(Answer::Refused),
    }));
    for event in events {
        seconds += 3;
        let cx = cx_at(seconds);
        if let Ok(transition) = run::<Wait<u8>>(state.as_ref(), event, &cx) {
            {
                assert!(!finished, "a finished wait accepted an event");
                coverage
                    .record(&transition)
                    .expect("accepted transitions are rows");
                let (_, next) = transition.into_parts();
                for effect in &next.effects {
                    if let WaitEffect::Done(_) | WaitEffect::Failed(_) = effect {
                        finished = true;
                    }
                }
                state = next.state;
                if let Some(
                    WaitState::Polling { deadline: d, .. }
                    | WaitState::Sleeping { deadline: d, .. },
                ) = state
                {
                    assert_eq!(d, deadline);
                }
            }
        }
    }
}

#[test]
fn sleep_matches_the_polling_interval() {
    let interval = SignedDuration::from_secs(7);
    let deadline = Timestamp::UNIX_EPOCH + SignedDuration::from_secs(1000);
    let start =
        run::<Wait<u8>>(None, WaitEvent::Start { interval, deadline }, &cx_at(0)).expect("start");
    let state = start.to().cloned();
    let pending = run::<Wait<u8>>(
        state.as_ref(),
        WaitEvent::Answer(Answer::Pending),
        &cx_at(0),
    )
    .expect("pending");
    assert_eq!(pending.effects(), &[WaitEffect::Sleep(interval)]);
}

#[test]
fn every_built_transition_reaches_the_installed_observer_with_its_legality() {
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = std::rc::Rc::clone(&seen);
    let installed = crate::observe::install(move |observed| sink.borrow_mut().push(observed));
    let started = run::<Parent>(
        None,
        ParentEvent::Child(WaitEvent::Start {
            interval: SignedDuration::from_secs(5),
            deadline: Timestamp::UNIX_EPOCH + SignedDuration::from_secs(60),
        }),
        &cx_at(0),
    )
    .expect("start is allowed");
    drop(installed);
    let _ = run::<Parent>(started.to(), ParentEvent::Child(WaitEvent::Due), &cx_at(0));
    let seen = seen.borrow();
    assert_eq!(seen.len(), 1);
    assert!(seen[0].legal);
    assert_eq!(seen[0].row, Row::new("_", "Child", "Waiting"));
}

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
enum Hop {
    A,
    B,
    C,
}

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
enum Hopping {
    Go,
}

fn hop<M>(state: Option<&Hop>, event: Hopping) -> Result<Next<M>, &'static str>
where
    M: Machine<State = Hop, Event = Hopping, Effect = &'static str, Error = &'static str>,
{
    let next = match (state, event) {
        (None, Hopping::Go) => Hop::A,
        (Some(Hop::A), Hopping::Go) => Hop::B,
        (Some(Hop::B), Hopping::Go) => Hop::C,
        _ => return Err("refused"),
    };
    Ok(Next::new(Some(next), Vec::new()))
}

struct Chain;

impl Machine for Chain {
    type State = Hop;
    type Event = Hopping;
    type Effect = &'static str;
    type Error = &'static str;

    fn step(state: Option<&Hop>, event: Hopping, _cx: &Cx<'_>) -> Result<Next<Self>, &'static str> {
        hop(state, event)
    }
}

transitions! {
    Chain {
        _ : Go => A,
        A : Go => B,
        B : Go => C,
    }
}

struct Gapped;

impl Machine for Gapped {
    type State = Hop;
    type Event = Hopping;
    type Effect = &'static str;
    type Error = &'static str;

    fn step(state: Option<&Hop>, event: Hopping, _cx: &Cx<'_>) -> Result<Next<Self>, &'static str> {
        hop(state, event)
    }
}

transitions! {
    Gapped {
        _ : Go => A,
        A : Go => B,
    }
}

struct Hops<M> {
    machine: PhantomData<M>,
    goal: Option<Hop>,
    forbid: Option<Hop>,
}

fn hops<M>(goal: Option<Hop>, forbid: Option<Hop>) -> Hops<M> {
    Hops {
        machine: PhantomData,
        goal,
        forbid,
    }
}

impl<M> Spec for Hops<M>
where
    M: Table<State = Hop, Event = Hopping, Effect = &'static str, Error = &'static str>,
{
    type Machine = M;
    type Key = String;

    fn key(&self, state: Option<&Hop>) -> String {
        format!("{state:?}")
    }

    fn events(&self, _state: Option<&Hop>, _now: Timestamp) -> Vec<Hopping> {
        vec![Hopping::Go]
    }

    fn label(&self, event: &Hopping) -> String {
        format!("{event:?}")
    }

    fn invariant(&self, state: Option<&Hop>) -> Result<(), String> {
        match (state, &self.forbid) {
            (Some(state), Some(forbid)) if state == forbid => {
                Err(format!("{state:?} is forbidden"))
            }
            _ => Ok(()),
        }
    }

    fn terminal(&self, state: Option<&Hop>) -> bool {
        match &self.goal {
            None => true,
            Some(goal) => state == Some(goal),
        }
    }
}

struct Handoffs {
    show_code: bool,
}

impl Spec for Handoffs {
    type Machine = HandoffMachine;
    type Key = String;

    fn key(&self, state: Option<&Handoff>) -> String {
        format!("{state:?}")
    }

    fn events(&self, _state: Option<&Handoff>, _now: Timestamp) -> Vec<HandoffEvent> {
        vec![
            HandoffEvent::Start(0),
            HandoffEvent::SignIn("a".to_owned()),
            HandoffEvent::Confirm,
            HandoffEvent::Deny,
        ]
    }

    fn label(&self, event: &HandoffEvent) -> String {
        format!("{event:?}")
    }

    fn terminal(&self, state: Option<&Handoff>) -> bool {
        matches!(state, None | Some(Handoff::Confirmed))
    }

    fn answers(&self, effect: &&'static str) -> Vec<HandoffEvent> {
        if self.show_code && *effect == "show-code" {
            vec![HandoffEvent::Confirm]
        } else {
            Vec::new()
        }
    }
}

#[test]
fn handoff_machine_is_explored_without_violation_and_covers_its_table() {
    let report = explore(&Handoffs { show_code: false }, Limits::default()).expect("no violation");
    assert!(report.exhausted);
    assert_eq!(report.missing, Vec::new());
}

#[test]
fn a_step_outside_the_table_is_reported_at_its_shortest_path() {
    let violation = explore(&hops::<Gapped>(None, None), Limits::default())
        .expect_err("B --Go--> C is not a row of the table");
    assert_eq!(
        violation.kind,
        ViolationKind::NotARow(Row::new("B", "Go", "C"))
    );
    assert_eq!(violation.path.len(), 3);
}

#[test]
fn an_invariant_failure_is_reported_at_its_depth() {
    let violation =
        explore(&hops::<Chain>(None, Some(Hop::C)), Limits::default()).expect_err("C is forbidden");
    assert_eq!(violation.kind, ViolationKind::Invariant);
    assert_eq!(violation.path.len(), 3);
}

#[test]
fn a_reachable_state_that_cannot_reach_a_terminal_is_reported() {
    let violation = explore(&hops::<Chain>(Some(Hop::A), None), Limits::default())
        .expect_err("C is a dead end");
    assert_eq!(violation.kind, ViolationKind::NoTerminal);
}

#[test]
fn an_effect_whose_answer_the_machine_refuses_is_reported() {
    let violation = explore(&Handoffs { show_code: true }, Limits::default())
        .expect_err("Confirm is refused while pending");
    assert_eq!(violation.kind, ViolationKind::Unanswered);
}
struct WaitSpec;

fn before(at: Timestamp) -> Option<Timestamp> {
    at.checked_sub(SignedDuration::from_secs(1)).ok()
}

impl Spec for WaitSpec {
    type Machine = Wait<u8>;
    type Key = String;

    fn key(&self, state: Option<&WaitState>) -> String {
        format!("{state:?}")
    }

    fn clocks(&self, state: Option<&WaitState>) -> Vec<Timestamp> {
        let epoch = Some(Timestamp::UNIX_EPOCH);
        match state {
            Some(WaitState::Polling { deadline, .. }) => {
                [epoch, before(*deadline), Some(*deadline)]
                    .into_iter()
                    .flatten()
                    .collect()
            }
            Some(WaitState::Sleeping {
                next_at, deadline, ..
            }) => [before(*next_at), Some(*next_at), Some(*deadline)]
                .into_iter()
                .flatten()
                .collect(),
            _ => vec![Timestamp::UNIX_EPOCH],
        }
    }

    fn events(&self, _state: Option<&WaitState>, _now: Timestamp) -> Vec<WaitEvent<u8>> {
        let deadlines = [
            Timestamp::UNIX_EPOCH,
            Timestamp::UNIX_EPOCH + SignedDuration::from_secs(15),
        ];
        let intervals = [
            SignedDuration::from_secs(1),
            SignedDuration::from_secs(10),
            SignedDuration::from_secs(i64::MAX),
        ];
        let mut events: Vec<WaitEvent<u8>> = intervals
            .into_iter()
            .flat_map(|interval| {
                deadlines
                    .into_iter()
                    .map(move |deadline| WaitEvent::Start { interval, deadline })
            })
            .collect();
        events.push(WaitEvent::Due);
        events.push(WaitEvent::Answer(Answer::Pending));
        events.push(WaitEvent::Answer(Answer::Ready(1)));
        events.push(WaitEvent::Answer(Answer::Refused));
        events
    }

    fn label(&self, event: &WaitEvent<u8>) -> String {
        format!("{event:?}")
    }

    fn invariant(&self, state: Option<&WaitState>) -> Result<(), String> {
        match state {
            Some(WaitState::Polling { interval, .. } | WaitState::Sleeping { interval, .. })
                if !interval.is_positive() =>
            {
                Err(format!("interval {interval} is not positive"))
            }
            _ => Ok(()),
        }
    }

    fn step(&self, stepped: &Stepped<'_, Wait<u8>>) -> Result<(), String> {
        let (Some(from), Ok(next)) = (stepped.from, stepped.outcome) else {
            return Ok(());
        };
        let (Some(next), Some(kept)) = (next.state.as_ref(), wait_timing(from)) else {
            return Ok(());
        };
        match wait_timing(next) {
            Some(timing) if timing != kept => Err(format!(
                "a poll changed its interval and deadline from {kept:?} to {timing:?}"
            )),
            _ => Ok(()),
        }
    }

    fn answers(&self, effect: &WaitEffect<u8>) -> Vec<WaitEvent<u8>> {
        match effect {
            WaitEffect::Poll => vec![
                WaitEvent::Answer(Answer::Pending),
                WaitEvent::Answer(Answer::Ready(1)),
                WaitEvent::Answer(Answer::Refused),
            ],
            WaitEffect::Sleep(_) => vec![WaitEvent::Due],
            WaitEffect::Done(_) | WaitEffect::Failed(_) => Vec::new(),
        }
    }

    fn terminal(&self, state: Option<&WaitState>) -> bool {
        matches!(state, Some(WaitState::Done | WaitState::Failed))
    }
}

fn wait_timing(state: &WaitState) -> Option<(SignedDuration, Timestamp)> {
    match state {
        WaitState::Polling { interval, deadline }
        | WaitState::Sleeping {
            interval, deadline, ..
        } => Some((*interval, *deadline)),
        WaitState::Done | WaitState::Failed => None,
    }
}

#[test]
fn wait_is_explored_without_violation_and_covers_its_table() {
    let report =
        explore(&WaitSpec, Limits::default()).unwrap_or_else(|violation| panic!("{violation}"));
    assert!(report.exhausted);
    assert_eq!(report.missing, Vec::new());
}

#[test]
fn pending_with_an_unrepresentable_next_poll_times_out() {
    let deadline = Timestamp::UNIX_EPOCH + SignedDuration::from_secs(15);
    let polling = WaitState::Polling {
        interval: SignedDuration::from_secs(i64::MAX),
        deadline,
    };
    let pending = run::<Wait<u8>>(
        Some(&polling),
        WaitEvent::Answer(Answer::Pending),
        &cx_at(0),
    )
    .expect("pending is accepted");
    assert_eq!(
        pending.effects(),
        &[WaitEffect::Failed(WaitFailure::TimedOut)]
    );
    assert_eq!(pending.to(), Some(&WaitState::Failed));
}
