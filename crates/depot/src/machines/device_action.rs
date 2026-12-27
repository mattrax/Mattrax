use android_dm_protocol::CommandOutcome;
use mttx_domain::Timestamp;
use mttx_machine::{Cx, Kind, Machine, Next, transitions};

use crate::lifecycle::CommandState;

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
pub enum State {
    Queued,
    Delivered {
        at: Timestamp,
    },
    Acknowledged {
        delivered_at: Option<Timestamp>,
        at: Timestamp,
    },
    Completed {
        delivered_at: Option<Timestamp>,
        acknowledged_at: Option<Timestamp>,
        at: Timestamp,
    },
    Failed {
        code: String,
        at: Timestamp,
    },
    Cancelled {
        at: Timestamp,
    },
}

impl State {
    pub fn status(&self) -> CommandState {
        match self {
            Self::Queued => CommandState::Queued,
            Self::Delivered { .. } => CommandState::Delivered,
            Self::Acknowledged { .. } => CommandState::Acknowledged,
            Self::Completed { .. } => CommandState::Completed,
            Self::Failed { .. } => CommandState::Failed,
            Self::Cancelled { .. } => CommandState::Cancelled,
        }
    }

    pub fn encode_data(&self) -> String {
        match self {
            Self::Queued | Self::Delivered { .. } | Self::Cancelled { .. } => "{}".to_owned(),
            Self::Acknowledged { .. } => r#"{"outcome":"received"}"#.to_owned(),
            Self::Completed { .. } => r#"{"outcome":"completed"}"#.to_owned(),
            Self::Failed { code, .. } => serde_json::json!({
                "outcome": "failed",
                "error": code,
            })
            .to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
pub enum Event {
    Create,
    Delivered {
        at: Timestamp,
    },
    Acknowledged {
        outcome: CommandOutcome,
        detail: Option<String>,
        at: Timestamp,
    },
    Failed {
        code: String,
        at: Timestamp,
    },
    Cancel {
        at: Timestamp,
    },
    CheckedIn {
        at: Timestamp,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    AlreadyExists,
    NotFound,
    InvalidState,
    Stale,
}

pub struct DeviceAction;

transitions! {
    DeviceAction {
        _ : Create => Queued,
        Queued : Delivered => Delivered,
        Queued : Acknowledged => Acknowledged,
        Queued : Acknowledged => Completed,
        Queued : Acknowledged => Failed,
        Queued : Failed => Failed,
        Queued : Cancel => Cancelled,
        Queued : CheckedIn => Completed,
        Delivered : Acknowledged => Acknowledged,
        Delivered : Acknowledged => Completed,
        Delivered : Acknowledged => Failed,
        Delivered : Failed => Failed,
        Delivered : CheckedIn => Completed,
        Delivered : Cancel => Cancelled,
        Cancelled : Acknowledged => Completed,
        Acknowledged : Acknowledged => Completed,
        Acknowledged : Acknowledged => Failed,
        Acknowledged : Failed => Failed,
        Acknowledged : CheckedIn => Completed,
    }
}

impl Machine for DeviceAction {
    type State = State;
    type Event = Event;
    type Effect = Effect;
    type Error = Error;

    fn step(state: Option<&State>, event: Event, _cx: &Cx<'_>) -> Result<Next<Self>, Error> {
        let state = state.cloned();
        let next = match (state, event) {
            (None, Event::Create) => State::Queued,
            (Some(_), Event::Create) => return Err(Error::AlreadyExists),
            (None, _) => return Err(Error::NotFound),
            (Some(State::Queued), Event::Delivered { at }) => State::Delivered { at },
            (
                Some(State::Queued),
                Event::Acknowledged {
                    outcome,
                    detail,
                    at,
                },
            ) => match outcome {
                CommandOutcome::Received => State::Acknowledged {
                    delivered_at: None,
                    at,
                },
                CommandOutcome::Completed => State::Completed {
                    delivered_at: None,
                    acknowledged_at: Some(at),
                    at,
                },
                CommandOutcome::Failed | CommandOutcome::Unsupported => State::Failed {
                    code: detail.unwrap_or_else(|| {
                        if outcome == CommandOutcome::Unsupported {
                            "unsupported".to_owned()
                        } else {
                            "failed".to_owned()
                        }
                    }),
                    at,
                },
            },
            (
                Some(State::Delivered { at: delivered_at }),
                Event::Acknowledged {
                    outcome,
                    detail,
                    at,
                },
            ) => match outcome {
                CommandOutcome::Received => State::Acknowledged {
                    delivered_at: Some(delivered_at),
                    at,
                },
                CommandOutcome::Completed => State::Completed {
                    delivered_at: Some(delivered_at),
                    acknowledged_at: Some(at),
                    at,
                },
                CommandOutcome::Failed | CommandOutcome::Unsupported => State::Failed {
                    code: detail.unwrap_or_else(|| {
                        if outcome == CommandOutcome::Unsupported {
                            "unsupported".to_owned()
                        } else {
                            "failed".to_owned()
                        }
                    }),
                    at,
                },
            },
            (
                Some(State::Acknowledged {
                    delivered_at,
                    at: acknowledged_at,
                }),
                Event::Acknowledged {
                    outcome,
                    detail,
                    at,
                },
            ) => match outcome {
                CommandOutcome::Received => return Err(Error::Stale),
                CommandOutcome::Completed => State::Completed {
                    delivered_at,
                    acknowledged_at: Some(acknowledged_at),
                    at,
                },
                CommandOutcome::Failed | CommandOutcome::Unsupported => State::Failed {
                    code: detail.unwrap_or_else(|| {
                        if outcome == CommandOutcome::Unsupported {
                            "unsupported".to_owned()
                        } else {
                            "failed".to_owned()
                        }
                    }),
                    at,
                },
            },
            (
                Some(State::Queued | State::Delivered { .. } | State::Acknowledged { .. }),
                Event::Failed { code, at },
            ) => State::Failed { code, at },
            (Some(State::Queued | State::Delivered { .. }), Event::Cancel { at }) => {
                State::Cancelled { at }
            }
            (
                Some(State::Cancelled { .. }),
                Event::Acknowledged {
                    outcome: CommandOutcome::Completed,
                    at,
                    ..
                },
            ) => State::Completed {
                delivered_at: None,
                acknowledged_at: Some(at),
                at,
            },
            (Some(State::Cancelled { .. }), Event::Acknowledged { .. }) => {
                return Err(Error::Stale);
            }
            (Some(State::Queued), Event::CheckedIn { at }) => State::Completed {
                delivered_at: Some(at),
                acknowledged_at: Some(at),
                at,
            },
            (Some(State::Delivered { at: delivered_at }), Event::CheckedIn { at }) => {
                State::Completed {
                    delivered_at: Some(delivered_at),
                    acknowledged_at: Some(at),
                    at,
                }
            }
            (
                Some(State::Acknowledged {
                    delivered_at,
                    at: acknowledged_at,
                }),
                Event::CheckedIn { at },
            ) => State::Completed {
                delivered_at,
                acknowledged_at: Some(acknowledged_at),
                at,
            },
            (Some(_), _) => return Err(Error::InvalidState),
        };
        Ok(Next::new(Some(next), Vec::new()))
    }
}
