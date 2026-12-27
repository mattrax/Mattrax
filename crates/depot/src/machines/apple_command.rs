use mttx_domain::Timestamp;
use mttx_machine::{Cx, Kind, Machine, Next, transitions};

use crate::machines::timestamp;

#[derive(Clone, Copy, Debug, PartialEq, Eq, mttx_machine::StoredState)]
pub enum AppleCommandStatus {
    Queued,
    Delivered,
    Done,
}

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
pub enum State {
    Queued { not_now: bool },
    Delivered { at: Timestamp },
    Done { outcome: Outcome, at: Timestamp },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Acknowledged {
        status: String,
        result: Option<String>,
    },
    Failed {
        status: String,
        result: Option<String>,
    },
    Cancelled,
}

impl State {
    pub fn status(&self) -> AppleCommandStatus {
        match self {
            Self::Queued { .. } => AppleCommandStatus::Queued,
            Self::Delivered { .. } => AppleCommandStatus::Delivered,
            Self::Done { .. } => AppleCommandStatus::Done,
        }
    }

    pub fn encode_data(&self) -> String {
        match self {
            Self::Queued { not_now: false } | Self::Delivered { .. } => "{}".to_owned(),
            Self::Queued { not_now: true } => r#"{"outcome":"not_now"}"#.to_owned(),
            Self::Done { outcome, .. } => match outcome {
                Outcome::Acknowledged { status, result } => serde_json::json!({
                    "outcome": "acknowledged",
                    "status": status,
                    "result": result,
                })
                .to_string(),
                Outcome::Failed { status, result } => serde_json::json!({
                    "outcome": "failed",
                    "status": status,
                    "result": result,
                })
                .to_string(),
                Outcome::Cancelled => r#"{"outcome":"cancelled"}"#.to_owned(),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
pub enum Event {
    Create,
    Deliver {
        at: Timestamp,
    },
    Complete {
        status: String,
        result: Option<String>,
        acknowledged: bool,
        not_now: bool,
        at: Timestamp,
    },
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    AlreadyExists,
    NotFound,
    InvalidState,
}

pub struct AppleCommand;

transitions! {
    AppleCommand {
        _ : Create => Queued,
        Queued : Deliver => Delivered,
        Delivered : Deliver => Delivered,
        Delivered : Complete => Done,
        Delivered : Complete => Queued,
        Delivered : Cancel => Done,
        Queued : Cancel => _,
        Done : Complete => Done,
    }
}

impl Machine for AppleCommand {
    type State = State;
    type Event = Event;
    type Effect = Effect;
    type Error = Error;

    fn step(state: Option<&State>, event: Event, cx: &Cx<'_>) -> Result<Next<Self>, Error> {
        let now = timestamp(cx.now);
        let next = match (state, event) {
            (None, Event::Create) => State::Queued { not_now: false },
            (Some(_), Event::Create) => return Err(Error::AlreadyExists),
            (None, _) => return Err(Error::NotFound),
            (Some(State::Queued { .. }), Event::Deliver { at }) => State::Delivered { at },
            (Some(State::Delivered { .. }), Event::Deliver { at }) => State::Delivered { at },
            (Some(State::Delivered { .. }), Event::Cancel) => State::Done {
                outcome: Outcome::Cancelled,
                at: now,
            },
            (
                Some(State::Done {
                    outcome: Outcome::Cancelled,
                    ..
                }),
                Event::Complete {
                    status,
                    result,
                    acknowledged: true,
                    not_now: false,
                    at,
                },
            ) => State::Done {
                outcome: Outcome::Acknowledged { status, result },
                at,
            },
            (Some(State::Queued { .. }), Event::Cancel) => {
                return Ok(Next::new(None, Vec::new()));
            }
            (Some(State::Delivered { .. }), Event::Complete { not_now: true, .. }) => {
                State::Queued { not_now: true }
            }
            (
                Some(State::Delivered { .. }),
                Event::Complete {
                    status,
                    result,
                    acknowledged,
                    not_now: false,
                    at,
                },
            ) => {
                let outcome = if acknowledged {
                    Outcome::Acknowledged { status, result }
                } else {
                    Outcome::Failed { status, result }
                };
                State::Done { outcome, at }
            }
            (Some(_), _) => return Err(Error::InvalidState),
        };
        Ok(Next::new(Some(next), Vec::new()))
    }
}
