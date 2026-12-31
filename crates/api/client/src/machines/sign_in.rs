use std::convert::Infallible;
use std::marker::PhantomData;

use jiff::SignedDuration;
use mttx_config_schema::ProviderIdentity;
use mttx_domain::TenantId;
use mttx_machine::{
    Answer, Cx, Kind, Machine, Next, Row, Table, Wait, WaitEffect, WaitEvent, WaitFailure,
    WaitState,
};

use crate::host::credentials::{Stored, StoredAccount, StoredCredential, StoredKey};
use crate::host::dpop::DpopKey;

const SLOW_DOWN: SignedDuration = SignedDuration::from_secs(5);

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
pub struct Handoff {
    pub user_code: String,
    pub verification_uri_complete: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Authorization {
    pub device_code: String,
    pub handoff: Handoff,
    pub expires_in: u64,
    pub interval: u64,
}

/// One way to sign in. The server flow is polled with a DPoP key and saves the
/// session it is granted; the account flow saves its token once identified.
/// Its hooks return data, which the machine turns into states and effects.
pub trait Flow: Clone {
    /// Where the sign-in starts.
    type Start: Clone + std::fmt::Debug;
    /// The key the grant is polled with.
    type Key: Clone;
    /// What a granted poll carries.
    type Grant;
    /// What a granted sign-in waits for before saving; uninhabited if nothing.
    type Pending: Clone + std::fmt::Debug;
    /// What the shell saves.
    type Save;
    /// What a saved sign-in returns.
    type Saved;
    /// This flow's transition table.
    const TRANSITIONS: &'static [Row];

    /// Where a sign-in started at `start` goes first.
    fn begin(start: Self::Start) -> Begin<Self::Start, Self::Key>;
    /// What a poll granted with `grant` leads to.
    fn granted(grant: Self::Grant, key: Self::Key) -> Granted<Self::Save, Self::Pending>;
    /// What a granted sign-in saves once identified as `email`.
    fn identified(pending: Self::Pending, email: Option<String>) -> Self::Save;
}

/// Where a sign-in starts: with a key to create first, or with the key it has.
pub enum Begin<S, K> {
    CreateKey { start: S },
    Authorize { start: S, key: K },
}

/// What a granted poll leads to: the session to save, or the person to identify first.
pub enum Granted<S, P> {
    Save(S),
    Identify(P),
}

/// A sign-in to a server, through a tenant's sign-in options or the server
/// itself. The session is bound to a new DPoP key.
#[derive(Clone, Copy, Debug)]
pub struct ServerFlow;

/// A sign-in to the Mattrax account on Cloud Services.
#[derive(Clone, Copy, Debug)]
pub struct AccountFlow;

/// A granted server sign-in: the session's token, the identity of the provider
/// it came through, and the person it was issued for.
pub struct ServerGrant {
    pub token: String,
    pub identity: ProviderIdentity,
    pub email: Option<String>,
    pub subject: String,
}

/// An identified account token, ready to save.
pub struct AccountSave {
    pub token: String,
    pub email: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Poll {
    Pending,
    SlowDown,
    Expired,
    Denied,
    Failed(String),
}

#[derive(Clone, Kind)]
pub enum SignInState<F: Flow> {
    CreatingKey {
        start: F::Start,
    },
    Starting {
        key: F::Key,
    },
    AwaitingHandoff {
        device_code: String,
        key: F::Key,
        wait: WaitState,
    },
    Granted {
        pending: F::Pending,
    },
    Saving,
    Saved,
    Gone,
}

#[derive(Kind)]
pub enum SignInEvent<F: Flow> {
    Begin(F::Start),
    KeyCreated(Result<F::Key, String>),
    Authorized(Result<Authorization, String>),
    Polled(Result<F::Grant, Poll>),
    Due,
    Identified(Result<Option<String>, String>),
    Saved(Result<F::Saved, String>),
}

pub enum SignInEffect<F: Flow> {
    CreateKey,
    RequestAuthorization { start: F::Start },
    Announce(Handoff),
    PollToken { device_code: String, key: F::Key },
    Sleep(SignedDuration),
    Identify { pending: F::Pending },
    Save(F::Save),
    Finish(F::Saved),
    Abort(GoneReason),
}

impl<F: Flow> std::fmt::Debug for SignInEffect<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CreateKey => f.write_str("CreateKey"),
            Self::RequestAuthorization { start } => {
                f.debug_tuple("RequestAuthorization").field(start).finish()
            }
            Self::Announce(handoff) => f.debug_tuple("Announce").field(handoff).finish(),
            Self::PollToken { .. } => f.write_str("PollToken"),
            Self::Sleep(duration) => f.debug_tuple("Sleep").field(duration).finish(),
            Self::Identify { .. } => f.write_str("Identify"),
            Self::Save(_) => f.write_str("Save"),
            Self::Finish(_) => f.write_str("Finish"),
            Self::Abort(reason) => f.debug_tuple("Abort").field(reason).finish(),
        }
    }
}

pub struct SignIn<F>(PhantomData<fn() -> F>);

impl<F: Flow> Table for SignIn<F> {
    const TRANSITIONS: &'static [Row] = F::TRANSITIONS;
}

fn seconds(value: u64) -> SignedDuration {
    SignedDuration::from_secs(i64::try_from(value).unwrap_or(i64::MAX))
}

/// The state and effects a transition leads to.
type Step<F> = (Option<SignInState<F>>, Vec<SignInEffect<F>>);

fn gone<F: Flow>(reason: GoneReason) -> Step<F> {
    (Some(SignInState::Gone), vec![SignInEffect::Abort(reason)])
}

fn from_begin<F: Flow>(begin: Begin<F::Start, F::Key>) -> Step<F> {
    match begin {
        Begin::CreateKey { start } => (
            Some(SignInState::CreatingKey { start }),
            vec![SignInEffect::CreateKey],
        ),
        Begin::Authorize { start, key } => (
            Some(SignInState::Starting { key }),
            vec![SignInEffect::RequestAuthorization { start }],
        ),
    }
}

fn from_grant<F: Flow>(granted: Granted<F::Save, F::Pending>) -> Step<F> {
    match granted {
        Granted::Save(save) => (Some(SignInState::Saving), vec![SignInEffect::Save(save)]),
        Granted::Identify(pending) => (
            Some(SignInState::Granted {
                pending: pending.clone(),
            }),
            vec![SignInEffect::Identify { pending }],
        ),
    }
}

fn waiting<F: Flow>(device_code: &str, key: &F::Key, wait: WaitState) -> Option<SignInState<F>> {
    Some(SignInState::AwaitingHandoff {
        device_code: device_code.to_owned(),
        key: key.clone(),
        wait,
    })
}

fn advance<F: Flow>(
    device_code: &str,
    key: &F::Key,
    wait: WaitState,
    event: WaitEvent<F::Grant>,
    refusal: GoneReason,
    cx: &Cx<'_>,
) -> Result<Step<F>, SignInError> {
    let (wait, effect) = Wait::advance(wait, event, cx).map_err(SignInError::Invalid)?;
    Ok(match effect {
        WaitEffect::Poll => (
            waiting(device_code, key, wait),
            vec![SignInEffect::PollToken {
                device_code: device_code.to_owned(),
                key: key.clone(),
            }],
        ),
        WaitEffect::Sleep(duration) => (
            waiting(device_code, key, wait),
            vec![SignInEffect::Sleep(duration)],
        ),
        WaitEffect::Done(grant) => from_grant(F::granted(grant, key.clone())),
        WaitEffect::Failed(WaitFailure::TimedOut) => gone(GoneReason::TimedOut),
        WaitEffect::Failed(WaitFailure::Refused) => gone(refusal),
    })
}

fn slow_down<F: Flow>(
    device_code: &str,
    key: &F::Key,
    wait: WaitState,
    cx: &Cx<'_>,
) -> Result<Step<F>, SignInError> {
    let WaitState::Polling { interval, deadline } = wait else {
        return Err(SignInError::Invalid("polling was not waiting"));
    };
    let Some(interval) = interval.checked_add(SLOW_DOWN) else {
        return Ok(gone(GoneReason::TimedOut));
    };
    let Some(next_at) = cx.now.checked_add(interval).ok() else {
        return Ok(gone(GoneReason::TimedOut));
    };
    if next_at >= deadline {
        return Ok(gone(GoneReason::TimedOut));
    }
    Ok((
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

fn transition<F: Flow>(
    state: Option<&SignInState<F>>,
    event: SignInEvent<F>,
    cx: &Cx<'_>,
) -> Result<Step<F>, SignInError> {
    match (state, event) {
        (None, SignInEvent::Begin(start)) => Ok(from_begin(F::begin(start))),
        (None, _) => Err(SignInError::Invalid("sign-in has not started")),
        (Some(SignInState::Saved | SignInState::Gone), _) => {
            Err(SignInError::Invalid("sign-in has finished"))
        }
        (Some(SignInState::CreatingKey { start }), SignInEvent::KeyCreated(result)) => {
            let key = result.map_err(SignInError::Failed)?;
            Ok((
                Some(SignInState::Starting { key }),
                vec![SignInEffect::RequestAuthorization {
                    start: start.clone(),
                }],
            ))
        }
        (Some(SignInState::Starting { key }), SignInEvent::Authorized(result)) => {
            let authorization = result.map_err(SignInError::Failed)?;
            let expires_at = cx
                .now
                .checked_add(seconds(authorization.expires_in))
                .map_err(|_| {
                    SignInError::Invalid("the server sent an expiry that is out of range")
                })?;
            let wait =
                Wait::<F::Grant>::start(seconds(authorization.interval.max(1)), expires_at, cx)
                    .map_err(SignInError::Invalid)?;
            Ok((
                waiting(&authorization.device_code, key, wait),
                vec![
                    SignInEffect::Announce(authorization.handoff),
                    SignInEffect::PollToken {
                        device_code: authorization.device_code,
                        key: key.clone(),
                    },
                ],
            ))
        }
        (
            Some(SignInState::AwaitingHandoff {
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
            Some(SignInState::AwaitingHandoff {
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
        (Some(SignInState::Granted { pending }), SignInEvent::Identified(result)) => {
            let email = result.map_err(SignInError::Failed)?;
            Ok((
                Some(SignInState::Saving),
                vec![SignInEffect::Save(F::identified(pending.clone(), email))],
            ))
        }
        (Some(SignInState::Saving), SignInEvent::Saved(result)) => {
            let saved = result.map_err(SignInError::Failed)?;
            Ok((Some(SignInState::Saved), vec![SignInEffect::Finish(saved)]))
        }
        _ => Err(SignInError::Invalid("unexpected sign-in event")),
    }
}

impl<F: Flow> Machine for SignIn<F> {
    type State = SignInState<F>;
    type Event = SignInEvent<F>;
    type Effect = SignInEffect<F>;
    type Error = SignInError;

    fn step(
        state: Option<&SignInState<F>>,
        event: SignInEvent<F>,
        cx: &Cx<'_>,
    ) -> Result<Next<Self>, SignInError> {
        let (state, effects) = transition(state, event, cx)?;
        Ok(Next::new(state, effects))
    }
}

impl Flow for ServerFlow {
    type Start = Option<TenantId>;
    type Key = DpopKey;
    type Grant = ServerGrant;
    type Pending = Infallible;
    type Save = (ProviderIdentity, StoredCredential);
    type Saved = (StoredCredential, Stored);
    const TRANSITIONS: &'static [Row] = mttx_machine::rows! {
        _ : Begin => CreatingKey,
        CreatingKey : KeyCreated => Starting,
        Starting : Authorized => AwaitingHandoff,
        AwaitingHandoff : Polled => AwaitingHandoff,
        AwaitingHandoff : Polled => Saving,
        AwaitingHandoff : Polled => Gone,
        AwaitingHandoff : Due => AwaitingHandoff,
        AwaitingHandoff : Due => Gone,
        Saving : Saved => Saved,
    };

    fn begin(tenant: Option<TenantId>) -> Begin<Self::Start, Self::Key> {
        Begin::CreateKey { start: tenant }
    }

    fn granted(grant: ServerGrant, key: DpopKey) -> Granted<Self::Save, Self::Pending> {
        let credential = StoredCredential {
            email: grant.email,
            subject: grant.subject,
            token: grant.token,
            key: StoredKey::from_key(&key),
        };
        Granted::Save((grant.identity, credential))
    }

    fn identified(pending: Infallible, _: Option<String>) -> Self::Save {
        match pending {}
    }
}

impl Flow for AccountFlow {
    type Start = ();
    type Key = ();
    type Grant = String;
    type Pending = String;
    type Save = AccountSave;
    type Saved = StoredAccount;
    const TRANSITIONS: &'static [Row] = mttx_machine::rows! {
        _ : Begin => Starting,
        Starting : Authorized => AwaitingHandoff,
        AwaitingHandoff : Polled => AwaitingHandoff,
        AwaitingHandoff : Polled => Granted,
        AwaitingHandoff : Polled => Gone,
        AwaitingHandoff : Due => AwaitingHandoff,
        AwaitingHandoff : Due => Gone,
        Granted : Identified => Saving,
        Saving : Saved => Saved,
    };

    fn begin(_: ()) -> Begin<Self::Start, Self::Key> {
        Begin::Authorize { start: (), key: () }
    }

    fn granted(token: String, _: ()) -> Granted<Self::Save, Self::Pending> {
        Granted::Identify(token)
    }

    fn identified(token: String, email: Option<String>) -> Self::Save {
        AccountSave { token, email }
    }
}
