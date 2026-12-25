use std::collections::BTreeMap;

use mttx_machine::{Cx, Kind, Machine, Next, transitions};
use time::{Duration, OffsetDateTime};

use crate::messages::{
    CloudRequest, ErrorBody, Outcome, RequestFrame, RequestKind, ResponseFrame, ServerInbound,
    ServerRequest, encode,
};

pub const REQUEST_TIMEOUT: Duration = Duration::seconds(10);
pub const HANDSHAKE_TIMEOUT: Duration = Duration::seconds(10);
pub const BACKOFF_MIN_SECONDS: i64 = 1;
pub const BACKOFF_MAX_SECONDS: i64 = 300;
pub const REPUBLISH_INTERVAL: Duration = Duration::minutes(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pending {
    pub kind: RequestKind,
    pub deadline: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
pub enum ConnectionState {
    Connecting {
        attempt: u32,
    },
    Authenticating {
        attempt: u32,
        deadline: OffsetDateTime,
    },
    Open {
        pending: BTreeMap<String, Pending>,
        republish_at: OffsetDateTime,
    },
    BackingOff {
        attempt: u32,
        until: OffsetDateTime,
    },
}

impl ConnectionState {
    pub fn is_open(&self) -> bool {
        matches!(self, Self::Open { .. })
    }

    pub fn next_deadline(&self) -> Option<OffsetDateTime> {
        match self {
            Self::Connecting { .. } => None,
            Self::Authenticating { deadline, .. } => Some(*deadline),
            Self::Open {
                pending,
                republish_at,
            } => pending
                .values()
                .map(|pending| pending.deadline)
                .chain([*republish_at])
                .min(),
            Self::BackingOff { until, .. } => Some(*until),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
pub enum ConnectionEvent {
    Start,
    Connected,
    Lost { reason: String },
    Due,
    Frame(ServerInbound),
    Send { id: String, request: ServerRequest },
    Respond { id: String, outcome: Outcome },
    Tick,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionEffect {
    Connect,
    Authenticate {
        nonce: String,
    },
    SendHello,
    Publish,
    Write(String),
    Close {
        reason: String,
    },
    Sleep {
        until: OffsetDateTime,
    },
    Handle {
        id: String,
        request: CloudRequest,
    },
    Reply {
        id: String,
        kind: RequestKind,
        outcome: Outcome,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionError {
    NotOpen,
    DuplicateId,
    Unexpected,
}

pub struct Connection;

transitions! {
    Connection {
        _ : Start => Connecting,
        Connecting : Connected => Authenticating,
        Connecting : Lost => BackingOff,
        Authenticating : Frame => Open,
        Authenticating : Frame => BackingOff,
        Authenticating : Lost => BackingOff,
        Authenticating : Tick => Authenticating,
        Authenticating : Tick => BackingOff,
        Open : Frame => Open,
        Open : Frame => BackingOff,
        Open : Send => Open,
        Open : Respond => Open,
        Open : Tick => Open,
        Open : Lost => BackingOff,
        BackingOff : Tick => BackingOff,
        BackingOff : Due => Connecting,
        BackingOff : Tick => Connecting,
    }
}

pub fn backoff(attempt: u32, cx: &Cx<'_>) -> Duration {
    let base = BACKOFF_MIN_SECONDS
        .checked_shl(attempt.min(16))
        .unwrap_or(BACKOFF_MAX_SECONDS)
        .min(BACKOFF_MAX_SECONDS);
    let mut bytes = [0u8; 2];
    cx.entropy.fill_bytes(&mut bytes);
    let fraction = i64::from(u16::from_le_bytes(bytes));
    let millis = base * 1000;
    Duration::milliseconds(millis / 2 + millis / 2 * fraction / i64::from(u16::MAX))
}

fn back_off(
    attempt: u32,
    reason: String,
    cx: &Cx<'_>,
    mut effects: Vec<ConnectionEffect>,
) -> Next<Connection> {
    let until = cx.now + backoff(attempt, cx);
    effects.push(ConnectionEffect::Close { reason });
    effects.push(ConnectionEffect::Sleep { until });
    Next::new(
        Some(ConnectionState::BackingOff {
            attempt: attempt.saturating_add(1),
            until,
        }),
        effects,
    )
}

fn fail_pending(
    pending: &BTreeMap<String, Pending>,
    code: &str,
    message: &str,
) -> Vec<ConnectionEffect> {
    pending
        .iter()
        .map(|(id, pending)| ConnectionEffect::Reply {
            id: id.clone(),
            kind: pending.kind,
            outcome: Outcome::Error(ErrorBody {
                code: code.to_owned(),
                message: message.to_owned(),
            }),
        })
        .collect()
}

impl Machine for Connection {
    type State = ConnectionState;
    type Event = ConnectionEvent;
    type Effect = ConnectionEffect;
    type Error = ConnectionError;

    fn step(
        state: Option<&ConnectionState>,
        event: ConnectionEvent,
        cx: &Cx<'_>,
    ) -> Result<Next<Self>, ConnectionError> {
        use ConnectionEffect as Effect;
        use ConnectionEvent as Event;
        use ConnectionState as State;
        let next = match (state, event) {
            (None, Event::Start) => Next::new(
                Some(State::Connecting { attempt: 0 }),
                vec![Effect::Connect],
            ),
            (Some(State::Connecting { attempt }), Event::Connected) => Next::new(
                Some(State::Authenticating {
                    attempt: *attempt,
                    deadline: cx.now + HANDSHAKE_TIMEOUT,
                }),
                Vec::new(),
            ),
            (Some(State::Connecting { attempt }), Event::Lost { reason })
            | (Some(State::Authenticating { attempt, .. }), Event::Lost { reason }) => {
                back_off(*attempt, reason, cx, Vec::new())
            }
            (Some(State::Authenticating { attempt, deadline }), Event::Tick) => {
                if cx.now >= *deadline {
                    back_off(*attempt, "no challenge arrived".to_owned(), cx, Vec::new())
                } else {
                    Next::new(state.cloned(), Vec::new())
                }
            }
            (Some(State::Authenticating { attempt, .. }), Event::Frame(frame)) => match frame {
                ServerInbound::Challenge(challenge) => Next::new(
                    Some(State::Open {
                        pending: BTreeMap::new(),
                        republish_at: cx.now + REPUBLISH_INTERVAL,
                    }),
                    vec![
                        Effect::Authenticate {
                            nonce: challenge.nonce,
                        },
                        Effect::SendHello,
                    ],
                ),
                _ => back_off(
                    *attempt,
                    "Cloud Services sent a frame before the challenge".to_owned(),
                    cx,
                    Vec::new(),
                ),
            },
            (
                Some(State::Open {
                    pending,
                    republish_at,
                }),
                Event::Frame(frame),
            ) => match frame {
                ServerInbound::Response(ResponseFrame { id, outcome }) => {
                    let mut pending = pending.clone();
                    let effects = match pending.remove(&id) {
                        Some(waiting) => vec![Effect::Reply {
                            id,
                            kind: waiting.kind,
                            outcome,
                        }],
                        None => Vec::new(),
                    };
                    Next::new(
                        Some(State::Open {
                            pending,
                            republish_at: *republish_at,
                        }),
                        effects,
                    )
                }
                ServerInbound::Request(RequestFrame { id, request }) => {
                    Next::new(state.cloned(), vec![Effect::Handle { id, request }])
                }
                ServerInbound::Challenge(_) => back_off(
                    0,
                    "Cloud Services sent a second challenge".to_owned(),
                    cx,
                    fail_pending(pending, "disconnected", "the connection closed"),
                ),
            },
            (
                Some(State::Open {
                    pending,
                    republish_at,
                }),
                Event::Send { id, request },
            ) => {
                if pending.contains_key(&id) {
                    return Err(ConnectionError::DuplicateId);
                }
                let mut pending = pending.clone();
                pending.insert(
                    id.clone(),
                    Pending {
                        kind: request.kind(),
                        deadline: cx.now + REQUEST_TIMEOUT,
                    },
                );
                Next::new(
                    Some(State::Open {
                        pending,
                        republish_at: *republish_at,
                    }),
                    vec![Effect::Write(encode(&RequestFrame { id, request }))],
                )
            }
            (Some(State::Open { .. }), Event::Respond { id, outcome }) => Next::new(
                state.cloned(),
                vec![Effect::Write(encode(&ResponseFrame { id, outcome }))],
            ),
            (
                Some(State::Open {
                    pending,
                    republish_at,
                }),
                Event::Tick,
            ) => {
                let (expired, kept): (BTreeMap<_, _>, BTreeMap<_, _>) = pending
                    .iter()
                    .map(|(id, pending)| (id.clone(), *pending))
                    .partition(|(_, pending)| cx.now >= pending.deadline);
                let mut effects =
                    fail_pending(&expired, "timeout", "Cloud Services didn't answer in time");
                let republish_at = if cx.now >= *republish_at {
                    effects.push(Effect::Publish);
                    cx.now + REPUBLISH_INTERVAL
                } else {
                    *republish_at
                };
                Next::new(
                    Some(State::Open {
                        pending: kept,
                        republish_at,
                    }),
                    effects,
                )
            }
            (Some(State::Open { pending, .. }), Event::Lost { reason }) => back_off(
                0,
                reason,
                cx,
                fail_pending(pending, "disconnected", "the connection closed"),
            ),
            (Some(State::BackingOff { until, .. }), Event::Tick) if cx.now < *until => {
                Next::new(state.cloned(), Vec::new())
            }
            (Some(State::BackingOff { attempt, .. }), Event::Due | Event::Tick) => Next::new(
                Some(State::Connecting { attempt: *attempt }),
                vec![Effect::Connect],
            ),
            (Some(_), Event::Send { .. } | Event::Respond { .. }) => {
                return Err(ConnectionError::NotOpen);
            }
            _ => return Err(ConnectionError::Unexpected),
        };
        Ok(next)
    }
}
#[cfg(test)]
mod tests {
    use mttx_machine::{Coverage, Entropy, run};

    use super::*;
    use crate::messages::{Challenge, Hello, SetLimit, Usage};

    struct Bytes(u8);

    impl Entropy for Bytes {
        fn fill_bytes(&self, dst: &mut [u8]) {
            dst.fill(self.0);
        }
    }

    fn tenant() -> mttx_domain::TenantId {
        mttx_domain::TenantId::parse("tnt_01JH6Z3Q8YV7M2K4D9R5T0W1XC")
            .unwrap_or_else(|_| unreachable!("valid ID"))
    }

    fn event(byte: u8, index: usize) -> ConnectionEvent {
        let id = format!("{}", byte >> 4);
        match byte % 10 {
            0 => ConnectionEvent::Start,
            1 => ConnectionEvent::Connected,
            2 => ConnectionEvent::Lost {
                reason: "closed".to_owned(),
            },
            3 => ConnectionEvent::Due,
            4 => ConnectionEvent::Frame(ServerInbound::Challenge(Challenge {
                nonce: "AAAA".to_owned(),
            })),
            5 => ConnectionEvent::Frame(ServerInbound::Response(ResponseFrame {
                id,
                outcome: Outcome::Ok(serde_json::json!({})),
            })),
            6 => ConnectionEvent::Frame(ServerInbound::Request(RequestFrame {
                id,
                request: if byte & 0x10 == 0 {
                    CloudRequest::Usage(Usage {})
                } else {
                    CloudRequest::SetLimit(SetLimit {
                        tenant_id: tenant(),
                        limit: Some(5),
                    })
                },
            })),
            7 => ConnectionEvent::Send {
                id: format!("{index}"),
                request: ServerRequest::Hello(Hello {
                    origin: "https://mdm.example.com".to_owned(),
                    version: "0.0.0".to_owned(),
                }),
            },
            8 => ConnectionEvent::Respond {
                id,
                outcome: Outcome::error("bad", "bad"),
            },
            _ => ConnectionEvent::Tick,
        }
    }

    #[tear_pbt::test]
    fn every_accepted_transition_is_a_row_and_requests_wait_only_while_open(
        bytes: Vec<u8>,
        seconds: Vec<u8>,
    ) {
        let mut coverage = Coverage::new::<Connection>();
        let mut state: Option<ConnectionState> = None;
        let mut now = OffsetDateTime::UNIX_EPOCH;
        for (index, byte) in bytes.into_iter().enumerate() {
            now += Duration::seconds(i64::from(seconds.get(index).copied().unwrap_or(0)));
            let entropy = Bytes(byte);
            let cx = Cx {
                now,
                entropy: &entropy,
            };
            let was_open = state.as_ref().is_some_and(ConnectionState::is_open);
            let event = event(byte, index);
            let republish_due = matches!(event, ConnectionEvent::Tick)
                && matches!(&state, Some(ConnectionState::Open { republish_at, .. }) if now >= *republish_at);
            let sending = matches!(
                event,
                ConnectionEvent::Send { .. } | ConnectionEvent::Respond { .. }
            );
            match run::<Connection>(state.as_ref(), event, &cx) {
                Ok(transition) => {
                    coverage
                        .record::<Connection>(&transition)
                        .unwrap_or_else(|error| panic!("{error}"));
                    if sending {
                        assert!(was_open);
                    }
                    let writes = transition
                        .effects()
                        .iter()
                        .filter(|effect| matches!(effect, ConnectionEffect::Write(_)))
                        .count();
                    assert!(writes == 0 || was_open);
                    let publishes = transition
                        .effects()
                        .iter()
                        .filter(|effect| matches!(effect, ConnectionEffect::Publish))
                        .count();
                    assert_eq!(publishes, usize::from(republish_due));
                    if let Some(ConnectionState::BackingOff { until, .. }) = transition.to() {
                        let delay = *until - now;
                        assert!(delay <= Duration::seconds(BACKOFF_MAX_SECONDS));
                        assert!(delay >= Duration::milliseconds(BACKOFF_MIN_SECONDS * 500));
                    }
                    state = transition.into_parts().1.state;
                }
                Err(_) => assert!(
                    !(sending && was_open) || matches!(state, Some(ConnectionState::Open { .. }))
                ),
            }
        }
    }

    #[test]
    fn a_reply_resolves_its_request_once_and_a_lost_socket_fails_the_rest() {
        let entropy = Bytes(0);
        let cx = Cx {
            now: OffsetDateTime::UNIX_EPOCH,
            entropy: &entropy,
        };
        let mut state = None;
        for event in [
            ConnectionEvent::Start,
            ConnectionEvent::Connected,
            ConnectionEvent::Frame(ServerInbound::Challenge(Challenge {
                nonce: "n".to_owned(),
            })),
        ] {
            state = run::<Connection>(state.as_ref(), event, &cx)
                .unwrap_or_else(|_| panic!("accepted"))
                .into_parts()
                .1
                .state;
        }
        let hello = ServerRequest::Hello(Hello {
            origin: "https://mdm.example.com".to_owned(),
            version: "0.0.0".to_owned(),
        });
        for id in ["1", "2"] {
            state = run::<Connection>(
                state.as_ref(),
                ConnectionEvent::Send {
                    id: id.to_owned(),
                    request: hello.clone(),
                },
                &cx,
            )
            .unwrap_or_else(|_| panic!("accepted"))
            .into_parts()
            .1
            .state;
        }
        let reply = |id: &str| {
            ConnectionEvent::Frame(ServerInbound::Response(ResponseFrame {
                id: id.to_owned(),
                outcome: Outcome::Ok(serde_json::json!({})),
            }))
        };
        let first = run::<Connection>(state.as_ref(), reply("1"), &cx)
            .unwrap_or_else(|_| panic!("accepted"));
        assert_eq!(first.effects().len(), 1);
        let again =
            run::<Connection>(first.to(), reply("1"), &cx).unwrap_or_else(|_| panic!("accepted"));
        assert!(again.effects().is_empty());
        let lost = run::<Connection>(
            again.to(),
            ConnectionEvent::Lost {
                reason: "closed".to_owned(),
            },
            &cx,
        )
        .unwrap_or_else(|_| panic!("accepted"));
        let failed: Vec<&String> = lost
            .effects()
            .iter()
            .filter_map(|effect| match effect {
                ConnectionEffect::Reply { id, .. } => Some(id),
                _ => None,
            })
            .collect();
        assert_eq!(failed, vec!["2"]);
    }
}
