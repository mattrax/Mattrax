use mttx_domain::{Actor, TenantId};
use mttx_machine::{
    Answer, Cx, Kind, Machine, Next, Wait, WaitEffect, WaitEvent, WaitFailure, WaitState,
};
use time::Duration;

use crate::credentials::{StoredCredential, StoredKey};
use crate::dpop::DpopKey;

const SLOW_DOWN: Duration = Duration::seconds(5);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInError {
    Invalid(&'static str),
    Failed(String),
}

impl std::fmt::Display for SignInError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => f.write_str(message),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for SignInError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoneReason {
    Denied,
    Expired,
    TimedOut,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Server { tenant: Option<TenantId> },
    Account,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Approval {
    pub user_code: String,
    pub verification_uri_complete: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Authorization {
    pub device_code: String,
    pub approval: Approval,
    pub expires_in: u64,
    pub interval: u64,
}

/// A granted device sign-in. A server session carries the identity the server
/// issued it for; an account carries its token alone and is identified after.
pub enum Grant {
    Session { token: String, actor: Actor },
    Account { token: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Poll {
    Pending,
    SlowDown,
    Expired,
    Denied,
    Failed(String),
}

#[derive(Clone, Kind)]
pub enum SignInState {
    CreatingKey {
        tenant: Option<TenantId>,
    },
    Starting {
        key: Option<DpopKey>,
    },
    AwaitingApproval {
        device_code: String,
        key: Option<DpopKey>,
        wait: WaitState,
    },
    Granted {
        token: String,
    },
    Saving,
    Saved,
    Gone,
}

#[derive(Kind)]
pub enum SignInEvent {
    Begin(Target),
    KeyCreated(Result<DpopKey, String>),
    Authorized(Result<Authorization, String>),
    Polled(Result<Grant, Poll>),
    Due,
    Identified(Result<Option<String>, String>),
    Saved(Result<(), String>),
}

#[derive(Clone)]
pub enum Save {
    Session(StoredCredential),
    Account {
        token: String,
        email: Option<String>,
    },
}

#[derive(Clone)]
pub enum SignInEffect {
    CreateKey,
    RequestAuthorization {
        tenant: Option<TenantId>,
    },
    Announce(Approval),
    PollToken {
        device_code: String,
        key: Option<DpopKey>,
    },
    Sleep(Duration),
    Identify {
        token: String,
    },
    Save(Save),
    Abort(GoneReason),
}

impl std::fmt::Debug for SignInEffect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CreateKey => f.write_str("CreateKey"),
            Self::RequestAuthorization { tenant } => {
                f.debug_tuple("RequestAuthorization").field(tenant).finish()
            }
            Self::Announce(approval) => f.debug_tuple("Announce").field(approval).finish(),
            Self::PollToken { .. } => f.write_str("PollToken"),
            Self::Sleep(duration) => f.debug_tuple("Sleep").field(duration).finish(),
            Self::Identify { .. } => f.write_str("Identify"),
            Self::Save(Save::Session(credential)) => {
                f.debug_tuple("Save").field(credential).finish()
            }
            Self::Save(Save::Account { email, .. }) => f.debug_tuple("Save").field(email).finish(),
            Self::Abort(reason) => f.debug_tuple("Abort").field(reason).finish(),
        }
    }
}

pub struct SignIn;

fn seconds(value: u64) -> Duration {
    Duration::seconds(i64::try_from(value).unwrap_or(i64::MAX))
}

fn gone(reason: GoneReason) -> Next<SignIn> {
    Next::new(Some(SignInState::Gone), vec![SignInEffect::Abort(reason)])
}

fn waiting(device_code: &str, key: &Option<DpopKey>, wait: WaitState) -> Option<SignInState> {
    Some(SignInState::AwaitingApproval {
        device_code: device_code.to_owned(),
        key: key.clone(),
        wait,
    })
}

fn advance(
    device_code: &str,
    key: &Option<DpopKey>,
    wait: WaitState,
    event: WaitEvent<Grant>,
    refusal: GoneReason,
    cx: &Cx<'_>,
) -> Result<Next<SignIn>, SignInError> {
    let (wait, effect) = Wait::advance(wait, event, cx).map_err(SignInError::Invalid)?;
    Ok(match effect {
        WaitEffect::Poll => Next::new(
            waiting(device_code, key, wait),
            vec![SignInEffect::PollToken {
                device_code: device_code.to_owned(),
                key: key.clone(),
            }],
        ),
        WaitEffect::Sleep(duration) => Next::new(
            waiting(device_code, key, wait),
            vec![SignInEffect::Sleep(duration)],
        ),
        WaitEffect::Done(grant) => granted(grant, key)?,
        WaitEffect::Failed(WaitFailure::TimedOut) => gone(GoneReason::TimedOut),
        WaitEffect::Failed(WaitFailure::Refused) => gone(refusal),
    })
}

fn granted(grant: Grant, key: &Option<DpopKey>) -> Result<Next<SignIn>, SignInError> {
    Ok(match grant {
        Grant::Session { token, actor } => {
            let key = key
                .as_ref()
                .ok_or(SignInError::Invalid("the session has no key"))?;
            Next::new(
                Some(SignInState::Saving),
                vec![SignInEffect::Save(Save::Session(StoredCredential {
                    email: actor.email.as_ref().map(ToString::to_string),
                    provider: actor.provider,
                    subject: actor.subject,
                    token,
                    key: StoredKey::from_key(key),
                }))],
            )
        }
        Grant::Account { token } => Next::new(
            Some(SignInState::Granted {
                token: token.clone(),
            }),
            vec![SignInEffect::Identify { token }],
        ),
    })
}

fn slow_down(
    device_code: &str,
    key: &Option<DpopKey>,
    wait: WaitState,
    cx: &Cx<'_>,
) -> Result<Next<SignIn>, SignInError> {
    let WaitState::Polling { interval, deadline } = wait else {
        return Err(SignInError::Invalid("polling was not waiting"));
    };
    let Some(interval) = interval.checked_add(SLOW_DOWN) else {
        return Ok(gone(GoneReason::TimedOut));
    };
    let Some(next_at) = cx.now.checked_add(interval) else {
        return Ok(gone(GoneReason::TimedOut));
    };
    if next_at >= deadline {
        return Ok(gone(GoneReason::TimedOut));
    }
    Ok(Next::new(
        waiting(
            device_code,
            key,
            WaitState::Sleeping {
                interval,
                deadline,
                next_at,
            },
        ),
        vec![SignInEffect::Sleep(interval)],
    ))
}

impl Machine for SignIn {
    type State = SignInState;
    type Event = SignInEvent;
    type Effect = SignInEffect;
    type Error = SignInError;

    fn step(
        state: Option<&SignInState>,
        event: SignInEvent,
        cx: &Cx<'_>,
    ) -> Result<Next<Self>, Self::Error> {
        match (state, event) {
            (None, SignInEvent::Begin(Target::Server { tenant })) => Ok(Next::new(
                Some(SignInState::CreatingKey { tenant }),
                vec![SignInEffect::CreateKey],
            )),
            (None, SignInEvent::Begin(Target::Account)) => Ok(Next::new(
                Some(SignInState::Starting { key: None }),
                vec![SignInEffect::RequestAuthorization { tenant: None }],
            )),
            (None, _) => Err(SignInError::Invalid("sign-in has not started")),
            (Some(SignInState::Saved | SignInState::Gone), _) => {
                Err(SignInError::Invalid("sign-in has finished"))
            }
            (Some(SignInState::CreatingKey { tenant }), SignInEvent::KeyCreated(result)) => {
                let key = result.map_err(SignInError::Failed)?;
                Ok(Next::new(
                    Some(SignInState::Starting { key: Some(key) }),
                    vec![SignInEffect::RequestAuthorization {
                        tenant: tenant.clone(),
                    }],
                ))
            }
            (Some(SignInState::Starting { key }), SignInEvent::Authorized(result)) => {
                let authorization = result.map_err(SignInError::Failed)?;
                let expires_at = cx
                    .now
                    .checked_add(seconds(authorization.expires_in))
                    .ok_or(SignInError::Invalid(
                        "the server sent an expiry that is out of range",
                    ))?;
                let wait =
                    Wait::<Grant>::start(seconds(authorization.interval.max(1)), expires_at, cx)
                        .map_err(SignInError::Invalid)?;
                Ok(Next::new(
                    waiting(&authorization.device_code, key, wait),
                    vec![
                        SignInEffect::Announce(authorization.approval),
                        SignInEffect::PollToken {
                            device_code: authorization.device_code,
                            key: key.clone(),
                        },
                    ],
                ))
            }
            (
                Some(SignInState::AwaitingApproval {
                    device_code,
                    key,
                    wait,
                }),
                SignInEvent::Polled(result),
            ) => {
                let (answer, refusal) = match result {
                    Ok(grant) => (Answer::Ready(grant), GoneReason::Denied),
                    Err(Poll::Pending) => (Answer::Pending, GoneReason::Denied),
                    Err(Poll::SlowDown) => return slow_down(device_code, key, *wait, cx),
                    Err(Poll::Denied) => (Answer::Refused, GoneReason::Denied),
                    Err(Poll::Expired) => (Answer::Refused, GoneReason::Expired),
                    Err(Poll::Failed(message)) => return Err(SignInError::Failed(message)),
                };
                advance(
                    device_code,
                    key,
                    *wait,
                    WaitEvent::Answer(answer),
                    refusal,
                    cx,
                )
            }
            (
                Some(SignInState::AwaitingApproval {
                    device_code,
                    key,
                    wait,
                }),
                SignInEvent::Due,
            ) => advance(
                device_code,
                key,
                *wait,
                WaitEvent::Due,
                GoneReason::Denied,
                cx,
            ),
            (Some(SignInState::Granted { token }), SignInEvent::Identified(result)) => {
                let email = result.map_err(SignInError::Failed)?;
                Ok(Next::new(
                    Some(SignInState::Saving),
                    vec![SignInEffect::Save(Save::Account {
                        token: token.clone(),
                        email,
                    })],
                ))
            }
            (Some(SignInState::Saving), SignInEvent::Saved(result)) => {
                result.map_err(SignInError::Failed)?;
                Ok(Next::new(Some(SignInState::Saved), vec![]))
            }
            _ => Err(SignInError::Invalid("unexpected sign-in event")),
        }
    }
}

mttx_machine::transitions! {
    SignIn {
        _ : Begin => CreatingKey,
        _ : Begin => Starting,
        CreatingKey : KeyCreated => Starting,
        Starting : Authorized => AwaitingApproval,
        AwaitingApproval : Polled => AwaitingApproval,
        AwaitingApproval : Polled => Granted,
        AwaitingApproval : Polled => Saving,
        AwaitingApproval : Polled => Gone,
        AwaitingApproval : Due => AwaitingApproval,
        AwaitingApproval : Due => Gone,
        Granted : Identified => Saving,
        Saving : Saved => Saved,
    }
}
