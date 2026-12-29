//! Exhaustive bounded checking of a [`Table`] machine.
//!
//! A [`Spec`] names the events, clock instants and entropy fills to try.
//! [`explore`] searches breadth-first from the initial states, checks every
//! step against the machine's table and the spec's properties, and reports the
//! shortest path to the first violation.

use std::any::Any;
use std::collections::{BTreeMap, VecDeque};
use std::fmt::{self, Debug, Display};
use std::panic::{AssertUnwindSafe, catch_unwind};

use time::OffsetDateTime;

use crate::{Cx, Entropy, Kind, Machine, Next, Row, Table, kind_of};

/// The stored state of a spec's machine.
pub type StateOf<S> = <<S as Spec>::Machine as Machine>::State;
/// The event type of a spec's machine.
pub type EventOf<S> = <<S as Spec>::Machine as Machine>::Event;
/// The effect type of a spec's machine.
pub type EffectOf<S> = <<S as Spec>::Machine as Machine>::Effect;

/// The domains and properties of one machine to check.
pub trait Spec
where
    StateOf<Self>: Kind,
    EventOf<Self>: Kind,
{
    /// The machine under check.
    type Machine: Table;
    /// Identifies a state for deduplication. Two states with equal keys are
    /// explored once.
    type Key: Clone + Ord + Debug;

    /// The states the search starts from. `None` is the absent state.
    fn initial(&self) -> Vec<Option<StateOf<Self>>> {
        vec![None]
    }

    /// The deduplication key of a state.
    fn key(&self, state: Option<&StateOf<Self>>) -> Self::Key;

    /// The clock instants to try from a state.
    fn clocks(&self, _state: Option<&StateOf<Self>>) -> Vec<OffsetDateTime> {
        vec![OffsetDateTime::UNIX_EPOCH]
    }

    /// The entropy fill bytes to try.
    fn fills(&self) -> Vec<u8> {
        vec![0]
    }

    /// The events to try from a state at a clock instant. Must be
    /// deterministic: the checker calls it again to get fresh copies.
    fn events(&self, state: Option<&StateOf<Self>>, now: OffsetDateTime) -> Vec<EventOf<Self>>;

    /// A short name for an event, used in paths.
    fn label(&self, event: &EventOf<Self>) -> String;

    /// A property that must hold in every reached state.
    ///
    /// # Errors
    ///
    /// Returns the reason the state is wrong.
    fn invariant(&self, _state: Option<&StateOf<Self>>) -> Result<(), String> {
        Ok(())
    }

    /// A property that must hold for every step, including refused ones.
    ///
    /// # Errors
    ///
    /// Returns the reason the step is wrong.
    fn step(&self, _stepped: &Stepped<'_, Self::Machine>) -> Result<(), String> {
        Ok(())
    }

    /// The events the shell may send back for an effect. Each must be
    /// accepted from the state the effect was produced in, at one of its
    /// clocks and fills.
    fn answers(&self, _effect: &EffectOf<Self>) -> Vec<EventOf<Self>> {
        Vec::new()
    }

    /// Whether a state is a valid place to finish. Every reachable state must
    /// be able to reach one, when the search is exhaustive.
    fn terminal(&self, _state: Option<&StateOf<Self>>) -> bool {
        true
    }
}

/// One step as a property sees it.
pub struct Stepped<'a, M: Machine> {
    /// The state the step started from.
    pub from: Option<&'a M::State>,
    /// The event, as sent.
    pub event: &'a M::Event,
    /// The clock the step saw.
    pub now: OffsetDateTime,
    /// What the machine returned.
    pub outcome: Result<&'a Next<M>, &'a M::Error>,
}

/// Bounds on the search.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// Stop after this many distinct states.
    pub max_states: usize,
    /// Do not expand states deeper than this.
    pub max_depth: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_states: 200_000,
            max_depth: 64,
        }
    }
}

/// What a search that found no violation covered.
#[derive(Debug)]
pub struct Report {
    /// Distinct states reached.
    pub states: usize,
    /// Accepted steps taken.
    pub transitions: usize,
    /// Whether the search ran to the end without hitting a limit.
    pub exhausted: bool,
    /// Rows of the table no accepted step reached.
    pub missing: Vec<Row>,
}

/// What went wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ViolationKind {
    /// An accepted step is not a row of the table.
    NotARow(Row),
    /// A reached state broke the invariant.
    Invariant,
    /// A step broke the spec's step property.
    Step,
    /// The machine panicked.
    Panic,
    /// An effect has no answer the shell could send that the machine accepts.
    Unanswered,
    /// A reachable state cannot reach any terminal state.
    NoTerminal,
}

/// One event on a path, and where it led.
#[derive(Clone, Debug)]
pub struct PathStep<K> {
    /// The event's label.
    pub event: String,
    /// The clock the event was sent at.
    pub now: OffsetDateTime,
    /// The entropy fill in effect.
    pub fill: u8,
    /// The key of the state reached, or `None` if the step was refused or
    /// panicked.
    pub to: Option<K>,
}

/// A violation with the shortest path to it.
#[derive(Clone, Debug)]
pub struct Violation<K> {
    /// What went wrong.
    pub kind: ViolationKind,
    /// The explanation.
    pub reason: String,
    /// The events from an initial state to the violation.
    pub path: Vec<PathStep<K>>,
}

impl<K: Debug> Display for Violation<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{:?}: {}", self.kind, self.reason)?;
        for (number, step) in self.path.iter().enumerate() {
            writeln!(
                f,
                "  {}. {} @ {} fill {} -> {:?}",
                number + 1,
                step.event,
                step.now,
                step.fill,
                step.to,
            )?;
        }
        Ok(())
    }
}

struct Fill(u8);

impl Entropy for Fill {
    fn fill_bytes(&self, dst: &mut [u8]) {
        dst.fill(self.0);
    }
}

struct Node<K, S> {
    state: Option<S>,
    parent: Option<(usize, PathStep<K>)>,
    depth: usize,
}

struct Search<'a, S: Spec> {
    spec: &'a S,
    nodes: Vec<Node<S::Key, StateOf<S>>>,
    index: BTreeMap<S::Key, usize>,
    edges: Vec<Vec<usize>>,
}

impl<S: Spec> Search<'_, S> {
    fn path_to(&self, mut index: usize) -> Vec<PathStep<S::Key>> {
        let mut path = Vec::new();
        while let Some((parent, step)) = &self.nodes[index].parent {
            path.push(step.clone());
            index = *parent;
        }
        path.reverse();
        path
    }

    fn fail(
        &self,
        kind: ViolationKind,
        reason: String,
        through: usize,
        last: Option<PathStep<S::Key>>,
    ) -> Box<Violation<S::Key>> {
        let mut path = self.path_to(through);
        path.extend(last);
        Box::new(Violation { kind, reason, path })
    }

    fn add(
        &mut self,
        state: Option<StateOf<S>>,
        parent: Option<(usize, PathStep<S::Key>)>,
        depth: usize,
    ) -> Result<(usize, bool), Box<Violation<S::Key>>> {
        let key = self.spec.key(state.as_ref());
        if let Some(&index) = self.index.get(&key) {
            return Ok((index, false));
        }
        let index = self.nodes.len();
        self.index.insert(key, index);
        self.nodes.push(Node {
            state,
            parent,
            depth,
        });
        self.edges.push(Vec::new());
        match self.spec.invariant(self.nodes[index].state.as_ref()) {
            Ok(()) => Ok((index, true)),
            Err(reason) => Err(self.fail(ViolationKind::Invariant, reason, index, None)),
        }
    }
}

/// Searches every state the spec's domains reach from its initial states.
///
/// # Errors
///
/// Returns the first violation found, with the shortest path to it.
pub fn explore<S: Spec>(spec: &S, limits: Limits) -> Result<Report, Box<Violation<S::Key>>>
where
    StateOf<S>: Clone + Kind,
    EventOf<S>: Kind,
{
    let mut search = Search {
        spec,
        nodes: Vec::new(),
        index: BTreeMap::new(),
        edges: Vec::new(),
    };
    let mut queue = VecDeque::new();
    let mut seen_rows: Vec<Row> = Vec::new();
    let mut transitions = 0;
    let mut truncated = false;

    for initial in spec.initial() {
        let (index, new) = search.add(initial, None, 0)?;
        if new {
            queue.push_back(index);
        }
    }

    while let Some(index) = queue.pop_front() {
        if search.nodes[index].depth >= limits.max_depth {
            truncated = true;
            continue;
        }
        let from = search.nodes[index].state.clone();
        let depth = search.nodes[index].depth + 1;
        for now in spec.clocks(from.as_ref()) {
            for fill in spec.fills() {
                let count = spec.events(from.as_ref(), now).len();
                for position in 0..count {
                    let event = spec.events(from.as_ref(), now).swap_remove(position);
                    let probe = spec.events(from.as_ref(), now).swap_remove(position);
                    let label = spec.label(&probe);
                    let kind = probe.kind();
                    let cx = Cx {
                        now,
                        entropy: &Fill(fill),
                    };
                    let step_at = |to| PathStep {
                        event: label.clone(),
                        now,
                        fill,
                        to,
                    };

                    let result = catch_unwind(AssertUnwindSafe(|| {
                        <S::Machine as Machine>::step(from.as_ref(), event, &cx)
                    }));
                    let outcome = match result {
                        Ok(outcome) => outcome,
                        Err(payload) => {
                            return Err(search.fail(
                                ViolationKind::Panic,
                                panic_message(payload.as_ref()),
                                index,
                                Some(step_at(None)),
                            ));
                        }
                    };
                    let to = outcome
                        .as_ref()
                        .ok()
                        .map(|next| spec.key(next.state.as_ref()));

                    let stepped = Stepped {
                        from: from.as_ref(),
                        event: &probe,
                        now,
                        outcome: outcome.as_ref(),
                    };
                    if let Err(reason) = spec.step(&stepped) {
                        return Err(search.fail(
                            ViolationKind::Step,
                            reason,
                            index,
                            Some(step_at(to.clone())),
                        ));
                    }
                    let Ok(next) = outcome else {
                        continue;
                    };

                    transitions += 1;
                    let row = Row::new(kind_of(from.as_ref()), kind, kind_of(next.state.as_ref()));
                    if !<S::Machine as Table>::TRANSITIONS.contains(&row) {
                        return Err(search.fail(
                            ViolationKind::NotARow(row),
                            format!("transition {row:?} is not a row of the table"),
                            index,
                            Some(step_at(to.clone())),
                        ));
                    }
                    if !seen_rows.contains(&row) {
                        seen_rows.push(row);
                    }

                    for (number, effect) in next.effects.iter().enumerate() {
                        for position in 0..spec.answers(effect).len() {
                            let answer_label =
                                spec.label(&spec.answers(effect).swap_remove(position));
                            let accepted = spec.clocks(next.state.as_ref()).into_iter().any(|at| {
                                spec.fills().into_iter().any(|fill| {
                                    let entropy = Fill(fill);
                                    let cx = Cx {
                                        now: at,
                                        entropy: &entropy,
                                    };
                                    let answer = spec.answers(effect).swap_remove(position);
                                    catch_unwind(AssertUnwindSafe(|| {
                                        <S::Machine as Machine>::step(
                                            next.state.as_ref(),
                                            answer,
                                            &cx,
                                        )
                                    }))
                                    .is_ok_and(|outcome| outcome.is_ok())
                                })
                            });
                            if !accepted {
                                return Err(search.fail(
                                    ViolationKind::Unanswered,
                                    format!(
                                        "answer {answer_label} to effect #{} is refused",
                                        number + 1,
                                    ),
                                    index,
                                    Some(step_at(to.clone())),
                                ));
                            }
                        }
                    }

                    let parent = Some((
                        index,
                        PathStep {
                            event: label.clone(),
                            now,
                            fill,
                            to: to.clone(),
                        },
                    ));
                    let (target, new) = search.add(next.state, parent, depth)?;
                    search.edges[index].push(target);
                    if new {
                        queue.push_back(target);
                    }
                }
            }
        }
        if search.nodes.len() > limits.max_states {
            truncated = true;
            break;
        }
    }

    let exhausted = !truncated;
    if exhausted {
        let count = search.nodes.len();
        let mut reverse = vec![Vec::new(); count];
        for (from, targets) in search.edges.iter().enumerate() {
            for &to in targets {
                reverse[to].push(from);
            }
        }
        let mut good = vec![false; count];
        let mut stack = Vec::new();
        for (index, node) in search.nodes.iter().enumerate() {
            if spec.terminal(node.state.as_ref()) {
                good[index] = true;
                stack.push(index);
            }
        }
        while let Some(index) = stack.pop() {
            for &predecessor in &reverse[index] {
                if !good[predecessor] {
                    good[predecessor] = true;
                    stack.push(predecessor);
                }
            }
        }
        if let Some(index) = good.iter().position(|good| !good) {
            let key = spec.key(search.nodes[index].state.as_ref());
            return Err(search.fail(
                ViolationKind::NoTerminal,
                format!("no terminal state is reachable from {key:?}"),
                index,
                None,
            ));
        }
    }

    let missing = <S::Machine as Table>::TRANSITIONS
        .iter()
        .filter(|row| !seen_rows.contains(row))
        .copied()
        .collect();
    Ok(Report {
        states: search.nodes.len(),
        transitions,
        exhausted,
        missing,
    })
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "the machine panicked".to_owned())
}
