use std::collections::BTreeMap;

use mttx_machine::{Cx, Kind, Machine, Next, transitions};
use time::{Duration, OffsetDateTime};

use crate::messages::{
    CloudRequest, ErrorBody, Outcome, PING, RequestFrame, RequestKind, ResponseFrame,
    ServerInbound, ServerRequest, encode,
};

pub const REQUEST_TIMEOUT: Duration = Duration::seconds(10);
pub const HANDSHAKE_TIMEOUT: Duration = Duration::seconds(10);
pub const BACKOFF_MIN_SECONDS: i64 = 1;
pub const BACKOFF_MAX_SECONDS: i64 = 300;
pub const REPUBLISH_INTERVAL: Duration = Duration::minutes(15);
pub const PING_INTERVAL: Duration = Duration::seconds(30);
pub const SILENCE_LIMIT: Duration = Duration::seconds(75);
pub const PONG_TIMEOUT: Duration = Duration::seconds(45);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pending {
    pub kind: RequestKind,
    pub deadline: OffsetDateTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub pending: BTreeMap<String, Pending>,
    pub ping_at: OffsetDateTime,
    pub unanswered_since: Option<OffsetDateTime>,
}

impl Session {
    fn new(now: OffsetDateTime) -> Self {
        Self {
            pending: BTreeMap::new(),
            ping_at: now + PING_INTERVAL,
            unanswered_since: None,
        }
    }

    fn next_deadline(&self) -> OffsetDateTime {
        self.pending
            .values()
            .map(|pending| pending.deadline)
            .chain([self.ping_at])
            .chain(self.unanswered_since.map(|since| since + PONG_TIMEOUT))
            .min()
            .unwrap_or(self.ping_at)
    }

    fn frame(&self, frame: ServerInbound) -> Result<(Self, Vec<ConnectionEffect>), String> {
        let mut session = self.clone();
        session.unanswered_since = None;
        let effects = match frame {
            ServerInbound::Response(ResponseFrame { id, outcome }) => {
                match session.pending.remove(&id) {
                    Some(waiting) => vec![ConnectionEffect::Reply {
                        id,
                        kind: waiting.kind,
                        outcome,
                    }],
                    None => Vec::new(),
                }
            }
            ServerInbound::Request(RequestFrame { id, request }) => {
                vec![ConnectionEffect::Handle { id, request }]
            }
            ServerInbound::Pong => Vec::new(),
            ServerInbound::Challenge(_) => {
                return Err("Cloud Services sent a second challenge".to_owned());
            }
        };
        Ok((session, effects))
    }

    fn send(
        &self,
        id: String,
        request: ServerRequest,
        now: OffsetDateTime,
    ) -> Result<(Self, Vec<ConnectionEffect>), ConnectionError> {
        if self.pending.contains_key(&id) {
            return Err(ConnectionError::DuplicateId);
        }
        let mut session = self.clone();
        session.pending.insert(
            id.clone(),
            Pending {
                kind: request.kind(),
                deadline: now + REQUEST_TIMEOUT,
            },
        );
        Ok((
            session,
            vec![ConnectionEffect::Write(encode(&RequestFrame {
                id,
                request,
            }))],
        ))
    }

    fn tick(&self, now: OffsetDateTime) -> Result<(Self, Vec<ConnectionEffect>), String> {
        if self
            .unanswered_since
            .is_some_and(|since| now >= since + PONG_TIMEOUT)
        {
            return Err("Cloud Services didn't answer a ping".to_owned());
        }
        let (expired, pending): (BTreeMap<_, _>, BTreeMap<_, _>) = self
            .pending
            .iter()
            .map(|(id, pending)| (id.clone(), *pending))
            .partition(|(_, pending)| now >= pending.deadline);
        let mut effects = fail_pending(&expired, "timeout", "Cloud Services didn't answer in time");
        let mut unanswered_since = self.unanswered_since;
        let ping_at = if now >= self.ping_at {
            effects.push(ConnectionEffect::Write(PING.to_owned()));
            unanswered_since.get_or_insert(now);
            now + PING_INTERVAL
        } else {
            self.ping_at
        };
        Ok((
            Self {
                pending,
                ping_at,
                unanswered_since,
            },
            effects,
        ))
    }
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
    Greeting {
        attempt: u32,
        session: Session,
    },
    Open {
        session: Session,
        republish_at: OffsetDateTime,
    },
    BackingOff {
        attempt: u32,
        until: OffsetDateTime,
    },
}

impl ConnectionState {
    pub fn is_open(&self) -> bool {
        self.session().is_some()
    }

    pub fn is_greeted(&self) -> bool {
        matches!(self, Self::Open { .. })
    }

    pub fn session(&self) -> Option<&Session> {
        match self {
            Self::Greeting { session, .. } | Self::Open { session, .. } => Some(session),
            _ => None,
        }
    }

    pub fn next_deadline(&self) -> Option<OffsetDateTime> {
        match self {
            Self::Connecting { .. } => None,
            Self::Authenticating { deadline, .. } => Some(*deadline),
            Self::Greeting { session, .. } => Some(session.next_deadline()),
            Self::Open {
                session,
                republish_at,
            } => Some(session.next_deadline().min(*republish_at)),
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
    Greeted,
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
        Authenticating : Frame => Greeting,
        Authenticating : Frame => BackingOff,
        Authenticating : Lost => BackingOff,
        Authenticating : Tick => Authenticating,
        Authenticating : Tick => BackingOff,
        Greeting : Frame => Greeting,
        Greeting : Frame => BackingOff,
        Greeting : Send => Greeting,
        Greeting : Respond => Greeting,
        Greeting : Tick => Greeting,
        Greeting : Tick => BackingOff,
        Greeting : Greeted => Open,
        Greeting : Lost => BackingOff,
        Open : Frame => Open,
        Open : Frame => BackingOff,
        Open : Send => Open,
        Open : Respond => Open,
        Open : Tick => Open,
        Open : Tick => BackingOff,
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

fn session_lost(session: &Session, attempt: u32, reason: String, cx: &Cx<'_>) -> Next<Connection> {
    back_off(
        attempt,
        reason,
        cx,
        fail_pending(&session.pending, "disconnected", "the connection closed"),
    )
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
        let rebuild = |session: Session| match state {
            Some(State::Greeting { attempt, .. }) => State::Greeting {
                attempt: *attempt,
                session,
            },
            Some(State::Open { republish_at, .. }) => State::Open {
                session,
                republish_at: *republish_at,
            },
            _ => unreachable!("only a session is rebuilt"),
        };
        let lost_attempt = match state {
            Some(State::Greeting { attempt, .. }) => *attempt,
            _ => 0,
        };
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
                    Some(State::Greeting {
                        attempt: *attempt,
                        session: Session::new(cx.now),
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
            (Some(State::Greeting { session, .. }), Event::Greeted) => Next::new(
                Some(State::Open {
                    session: session.clone(),
                    republish_at: cx.now + REPUBLISH_INTERVAL,
                }),
                Vec::new(),
            ),
            (
                Some(State::Greeting { session, .. } | State::Open { session, .. }),
                Event::Frame(frame),
            ) => match session.frame(frame) {
                Ok((session, effects)) => Next::new(Some(rebuild(session)), effects),
                Err(reason) => session_lost(session, lost_attempt, reason, cx),
            },
            (
                Some(State::Greeting { session, .. } | State::Open { session, .. }),
                Event::Send { id, request },
            ) => {
                let (session, effects) = session.send(id, request, cx.now)?;
                Next::new(Some(rebuild(session)), effects)
            }
            (Some(State::Greeting { .. } | State::Open { .. }), Event::Respond { id, outcome }) => {
                Next::new(
                    state.cloned(),
                    vec![Effect::Write(encode(&ResponseFrame { id, outcome }))],
                )
            }
            (Some(State::Greeting { session, .. }), Event::Tick) => match session.tick(cx.now) {
                Ok((session, effects)) => Next::new(Some(rebuild(session)), effects),
                Err(reason) => session_lost(session, lost_attempt, reason, cx),
            },
            (
                Some(State::Open {
                    session,
                    republish_at,
                }),
                Event::Tick,
            ) => match session.tick(cx.now) {
                Ok((session, mut effects)) => {
                    let republish_at = if cx.now >= *republish_at {
                        effects.push(Effect::Publish);
                        cx.now + REPUBLISH_INTERVAL
                    } else {
                        *republish_at
                    };
                    Next::new(
                        Some(State::Open {
                            session,
                            republish_at,
                        }),
                        effects,
                    )
                }
                Err(reason) => session_lost(session, 0, reason, cx),
            },
            (
                Some(State::Greeting { session, .. } | State::Open { session, .. }),
                Event::Lost { reason },
            ) => session_lost(session, lost_attempt, reason, cx),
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
    use crate::messages::{Authorize, Challenge, Hello, Limits};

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

    fn challenge() -> ConnectionEvent {
        ConnectionEvent::Frame(ServerInbound::Challenge(Challenge {
            nonce: "AAAA".to_owned(),
        }))
    }

    fn event(byte: u8, index: usize) -> ConnectionEvent {
        let id = format!("{}", byte >> 4);
        match byte % 12 {
            0 => ConnectionEvent::Start,
            1 => ConnectionEvent::Connected,
            2 => ConnectionEvent::Lost {
                reason: "closed".to_owned(),
            },
            3 => ConnectionEvent::Due,
            4 => challenge(),
            5 => ConnectionEvent::Frame(ServerInbound::Response(ResponseFrame {
                id,
                outcome: Outcome::Ok(serde_json::json!({})),
            })),
            6 => ConnectionEvent::Frame(ServerInbound::Request(RequestFrame {
                id,
                request: if byte & 0x10 == 0 {
                    CloudRequest::Authorize(Authorize {
                        id_token: "token".to_owned(),
                        tenant_id: tenant(),
                        permission: "billing:manage".to_owned(),
                        action: "billing.checkout".to_owned(),
                    })
                } else {
                    CloudRequest::Limits(Limits {
                        version: u64::from(byte),
                        limit: Some(5),
                        exempt: vec![tenant()],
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
            9 => ConnectionEvent::Greeted,
            10 => ConnectionEvent::Frame(ServerInbound::Pong),
            _ => ConnectionEvent::Tick,
        }
    }

    fn is_ping(effect: &ConnectionEffect) -> bool {
        matches!(effect, ConnectionEffect::Write(text) if text == PING)
    }

    #[tear_pbt::test]
    fn every_accepted_transition_is_a_row_and_requests_wait_only_while_open(
        bytes: Vec<u8>,
        seconds: Vec<u8>,
    ) {
        let mut coverage = Coverage::new::<Connection>();
        let mut state: Option<ConnectionState> = None;
        let mut now = OffsetDateTime::UNIX_EPOCH;
        let mut unanswered: Option<OffsetDateTime> = None;
        let mut pinged = now;
        for (index, byte) in bytes.into_iter().enumerate() {
            now += Duration::seconds(i64::from(seconds.get(index).copied().unwrap_or(0)));
            let entropy = Bytes(byte);
            let cx = Cx {
                now,
                entropy: &entropy,
            };
            let was_open = state.as_ref().is_some_and(ConnectionState::is_open);
            let event = event(byte, index);
            let ticking = matches!(event, ConnectionEvent::Tick);
            let framed = matches!(event, ConnectionEvent::Frame(_));
            let republish_due = ticking
                && matches!(&state, Some(ConnectionState::Open { republish_at, .. }) if now >= *republish_at);
            let silent =
                was_open && ticking && unanswered.is_some_and(|since| now >= since + PONG_TIMEOUT);
            let ping_due = was_open && ticking && !silent && now >= pinged + PING_INTERVAL;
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
                    let pings = transition.effects().iter().filter(|e| is_ping(e)).count();
                    assert_eq!(pings, usize::from(ping_due));
                    if silent {
                        assert!(matches!(
                            transition.to(),
                            Some(ConnectionState::BackingOff { .. })
                        ));
                    }
                    if let Some(ConnectionState::BackingOff { until, .. }) = transition.to() {
                        let delay = *until - now;
                        assert!(delay <= Duration::seconds(BACKOFF_MAX_SECONDS));
                        assert!(delay >= Duration::milliseconds(BACKOFF_MIN_SECONDS * 500));
                    }
                    let opened = !was_open && transition.to().is_some_and(ConnectionState::is_open);
                    if opened || (was_open && framed) {
                        unanswered = None;
                    }
                    if pings > 0 {
                        unanswered.get_or_insert(now);
                    }
                    if opened || pings > 0 {
                        pinged = now;
                    }
                    if let Some(session) = transition.to().and_then(ConnectionState::session) {
                        assert_eq!(session.unanswered_since, unanswered);
                        assert!(
                            !ticking
                                || session
                                    .unanswered_since
                                    .is_none_or(|since| now < since + PONG_TIMEOUT)
                        );
                        assert!(SILENCE_LIMIT == PING_INTERVAL + PONG_TIMEOUT);
                    }
                    state = transition.into_parts().1.state;
                }
                Err(_) => assert!(
                    !(sending && was_open) || matches!(state, Some(ConnectionState::Open { .. }))
                ),
            }
        }
    }

    fn step(state: Option<ConnectionState>, event: ConnectionEvent) -> Option<ConnectionState> {
        let entropy = Bytes(0);
        let cx = Cx {
            now: OffsetDateTime::UNIX_EPOCH,
            entropy: &entropy,
        };
        run::<Connection>(state.as_ref(), event, &cx)
            .unwrap_or_else(|_| panic!("accepted"))
            .into_parts()
            .1
            .state
    }

    #[tear_pbt::test]
    fn backoff_grows_until_cloud_services_answers_hello(greetings: Vec<bool>) {
        let mut state = step(None, ConnectionEvent::Start);
        let mut expected = 0_u32;
        for greeted in greetings {
            for event in [ConnectionEvent::Connected, challenge()] {
                state = step(state, event);
            }
            if greeted {
                state = step(state, ConnectionEvent::Greeted);
                expected = 0;
            }
            state = step(
                state,
                ConnectionEvent::Lost {
                    reason: "closed".to_owned(),
                },
            );
            expected = expected.saturating_add(1);
            let Some(ConnectionState::BackingOff { attempt, .. }) = state else {
                panic!("a lost socket backs off");
            };
            assert_eq!(attempt, expected);
            state = step(state, ConnectionEvent::Due);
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
            challenge(),
        ] {
            state = step(state, event);
        }
        let hello = ServerRequest::Hello(Hello {
            origin: "https://mdm.example.com".to_owned(),
            version: "0.0.0".to_owned(),
        });
        for id in ["1", "2"] {
            state = step(
                state,
                ConnectionEvent::Send {
                    id: id.to_owned(),
                    request: hello.clone(),
                },
            );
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
