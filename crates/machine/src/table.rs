use std::fmt::Write as _;

use crate::{Cx, Kind, Machine, Transition, kind_of, run};

/// One allowed move: `from --event--> to`, using variant names and `_` for
/// none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Row {
    /// The state before, or `_`.
    pub from: &'static str,
    /// The event's variant name.
    pub event: &'static str,
    /// The state after, or `_`.
    pub to: &'static str,
}

impl Row {
    /// Builds a row.
    pub const fn new(from: &'static str, event: &'static str, to: &'static str) -> Self {
        Self { from, event, to }
    }
}

/// A machine's reviewed transition table. Implemented by [`transitions!`].
pub trait Table: Machine
where
    Self::State: Kind,
    Self::Event: Kind,
{
    /// The rows.
    const TRANSITIONS: &'static [Row];

    /// Whether any row moves from the `from` state to the `to` state.
    fn allowed(from: Option<&Self::State>, to: Option<&Self::State>) -> bool {
        let (from, to) = (kind_of(from), kind_of(to));
        Self::TRANSITIONS
            .iter()
            .any(|row| row.from == from && row.to == to)
    }

    /// A Mermaid `stateDiagram-v2` of the rows, for rustdoc.
    fn mermaid() -> String {
        let mut out = String::from("stateDiagram-v2\n");
        for row in Self::TRANSITIONS {
            let from = if row.from == "_" { "[*]" } else { row.from };
            let to = if row.to == "_" { "[*]" } else { row.to };
            let _ = writeln!(out, "    {from} --> {to} : {}", row.event);
        }
        out
    }
}

/// Which rows a set of runs has reached.
#[derive(Debug)]
pub struct Coverage {
    table: &'static [Row],
    seen: Vec<bool>,
}

impl Coverage {
    /// Starts with no row reached.
    pub fn new<M: Table>() -> Self
    where
        M::State: Kind,
        M::Event: Kind,
    {
        Self {
            table: M::TRANSITIONS,
            seen: vec![false; M::TRANSITIONS.len()],
        }
    }

    /// Records a transition. It's an error if no row allows it.
    ///
    /// # Errors
    ///
    /// Returns a description of the row the transition needed.
    pub fn record<M: Table>(&mut self, transition: &Transition<M>) -> Result<(), String>
    where
        M::State: Kind,
        M::Event: Kind,
    {
        let row = Row::new(
            kind_of(transition.from()),
            transition.event(),
            kind_of(transition.to()),
        );
        match self.table.iter().position(|candidate| *candidate == row) {
            Some(index) => {
                self.seen[index] = true;
                Ok(())
            }
            None => Err(format!("transition {row:?} is not a row of the table")),
        }
    }

    /// The rows no recorded transition reached.
    pub fn missing(&self) -> Vec<Row> {
        self.table
            .iter()
            .zip(&self.seen)
            .filter(|(_, seen)| !**seen)
            .map(|(row, _)| *row)
            .collect()
    }
}

/// Runs `events` from no state, checking every accepted transition against the
/// table and recording it in `coverage`. Refused events leave the state as it
/// was, and `after` sees the state after each event.
///
/// # Errors
///
/// Returns the first transition the table doesn't allow.
pub fn drive<M>(
    events: impl IntoIterator<Item = M::Event>,
    cx: &Cx<'_>,
    coverage: &mut Coverage,
    mut after: impl FnMut(Option<&M::State>),
) -> Result<Option<M::State>, String>
where
    M: Table,
    M::State: Kind + Clone,
    M::Event: Kind,
{
    let mut state = None;
    for event in events {
        if let Ok(transition) = run::<M>(state.as_ref(), event, cx) {
            coverage.record(&transition)?;
            state = transition.into_parts().1.state;
        }
        after(state.as_ref());
    }
    Ok(state)
}
