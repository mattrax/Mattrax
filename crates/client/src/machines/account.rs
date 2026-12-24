use mttx_machine::{
    Answer, Cx, Kind, Machine, Next, Wait, WaitEffect, WaitEvent, WaitFailure, WaitState,
};
use time::Duration;

use super::sign_in::GoneReason;
use crate::services::AccountDeviceCode;

/// How much longer to wait between polls after `slow_down` (RFC 8628).
const SLOW_DOWN: Duration = Duration::seconds(5);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountSignInError {
    Invalid(&'static str),
    Services(String),
    Store(String),
}

impl std::fmt::Display for AccountSignInError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => f.write_str(message),
            Self::Services(message) | Self::Store(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for AccountSignInError {}

/// What one poll of the account device sign-in found, short of a token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountPoll {
    Pending,
    SlowDown,
    Expired,
    Denied,
    Failed(String),
}

#[derive(Clone, Debug, Kind)]
pub enum AccountSignInState {
    Starting,
    AwaitingApproval {
        device_code: String,
        wait: WaitState,
    },
    Granted {
        token: String,
    },
    Saving,
    Saved,
    Gone,
}

#[derive(Debug, Kind)]
pub enum AccountSignInEvent {
    Begin,
    Authorized(Result<AccountDeviceCode, String>),
    Polled(Result<String, AccountPoll>),
    Due,
    Account(Result<Option<String>, String>),
    Saved(Result<(), String>),
}

#[derive(Clone, PartialEq, Eq)]
pub enum AccountSignInEffect {
    RequestCode,
    Announce {
        user_code: String,
        approve_url: String,
    },
    PollToken {
        device_code: String,
    },
    Sleep(Duration),
    FetchAccount {
        token: String,
    },
    Save {
        token: String,
        email: Option<String>,
    },
    Abort(GoneReason),
}

impl std::fmt::Debug for AccountSignInEffect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RequestCode => f.write_str("RequestCode"),
            Self::Announce {
                user_code,
                approve_url,
            } => f
                .debug_struct("Announce")
                .field("user_code", user_code)
                .field("approve_url", approve_url)
                .finish(),
            Self::PollToken { .. } => f.debug_struct("PollToken").finish_non_exhaustive(),
            Self::Sleep(duration) => f.debug_tuple("Sleep").field(duration).finish(),
            Self::FetchAccount { .. } => f.debug_struct("FetchAccount").finish_non_exhaustive(),
            Self::Save { email, .. } => f
                .debug_struct("Save")
                .field("email", email)
                .finish_non_exhaustive(),
            Self::Abort(reason) => f.debug_tuple("Abort").field(reason).finish(),
        }
    }
}

/// Signing in to a Mattrax account on Cloud Services with the device flow.
pub struct AccountSignIn;

fn waiting(device_code: &str, wait: WaitState) -> Option<AccountSignInState> {
    Some(AccountSignInState::AwaitingApproval {
        device_code: device_code.to_owned(),
        wait,
    })
}

fn advance(
    device_code: &str,
    wait: WaitState,
    event: WaitEvent<String>,
    refusal: GoneReason,
    cx: &Cx<'_>,
) -> Result<Next<AccountSignIn>, AccountSignInError> {
    let (wait, effect) = Wait::advance(wait, event, cx).map_err(AccountSignInError::Invalid)?;
    Ok(match effect {
        WaitEffect::Poll => Next::new(
            waiting(device_code, wait),
            vec![AccountSignInEffect::PollToken {
                device_code: device_code.to_owned(),
            }],
        ),
        WaitEffect::Sleep(duration) => Next::new(
            waiting(device_code, wait),
            vec![AccountSignInEffect::Sleep(duration)],
        ),
        WaitEffect::Done(token) => Next::new(
            Some(AccountSignInState::Granted {
                token: token.clone(),
            }),
            vec![AccountSignInEffect::FetchAccount { token }],
        ),
        WaitEffect::Failed(failure) => Next::new(
            Some(AccountSignInState::Gone),
            vec![AccountSignInEffect::Abort(match failure {
                WaitFailure::TimedOut => GoneReason::TimedOut,
                WaitFailure::Refused => refusal,
            })],
        ),
    })
}

fn slow_down(
    device_code: &str,
    wait: WaitState,
    cx: &Cx<'_>,
) -> Result<Next<AccountSignIn>, AccountSignInError> {
    let WaitState::Polling { interval, deadline } = wait else {
        return Err(AccountSignInError::Invalid("polling was not waiting"));
    };
    let interval = interval + SLOW_DOWN;
    let next_at = cx.now + interval;
    if next_at >= deadline {
        return Ok(Next::new(
            Some(AccountSignInState::Gone),
            vec![AccountSignInEffect::Abort(GoneReason::TimedOut)],
        ));
    }
    Ok(Next::new(
        waiting(
            device_code,
            WaitState::Sleeping {
                interval,
                deadline,
                next_at,
            },
        ),
        vec![AccountSignInEffect::Sleep(interval)],
    ))
}

impl Machine for AccountSignIn {
    type State = AccountSignInState;
    type Event = AccountSignInEvent;
    type Effect = AccountSignInEffect;
    type Error = AccountSignInError;

    fn step(
        state: Option<&AccountSignInState>,
        event: AccountSignInEvent,
        cx: &Cx<'_>,
    ) -> Result<Next<Self>, Self::Error> {
        match (state, event) {
            (None, AccountSignInEvent::Begin) => Ok(Next::new(
                Some(AccountSignInState::Starting),
                vec![AccountSignInEffect::RequestCode],
            )),
            (None, _) => Err(AccountSignInError::Invalid("sign-in has not started")),
            (Some(AccountSignInState::Saved | AccountSignInState::Gone), _) => {
                Err(AccountSignInError::Invalid("sign-in has finished"))
            }
            (Some(AccountSignInState::Starting), AccountSignInEvent::Authorized(result)) => {
                let code = result.map_err(AccountSignInError::Services)?;
                let interval =
                    Duration::seconds(i64::try_from(code.interval.max(1)).unwrap_or(i64::MAX));
                let deadline =
                    cx.now + Duration::seconds(i64::try_from(code.expires_in).unwrap_or(i64::MAX));
                let wait = Wait::<String>::start(interval, deadline, cx)
                    .map_err(AccountSignInError::Invalid)?;
                let approve_url = code
                    .verification_uri_complete
                    .clone()
                    .unwrap_or_else(|| code.verification_uri.clone());
                Ok(Next::new(
                    waiting(&code.device_code, wait),
                    vec![
                        AccountSignInEffect::Announce {
                            user_code: code.user_code,
                            approve_url,
                        },
                        AccountSignInEffect::PollToken {
                            device_code: code.device_code,
                        },
                    ],
                ))
            }
            (
                Some(AccountSignInState::AwaitingApproval { device_code, wait }),
                AccountSignInEvent::Polled(result),
            ) => {
                let (answer, refusal) = match result {
                    Ok(token) => (Answer::Ready(token), GoneReason::Denied),
                    Err(AccountPoll::Pending) => (Answer::Pending, GoneReason::Denied),
                    Err(AccountPoll::SlowDown) => return slow_down(device_code, *wait, cx),
                    Err(AccountPoll::Denied) => (Answer::Refused, GoneReason::Denied),
                    Err(AccountPoll::Expired) => (Answer::Refused, GoneReason::Expired),
                    Err(AccountPoll::Failed(message)) => {
                        return Err(AccountSignInError::Services(message));
                    }
                };
                advance(device_code, *wait, WaitEvent::Answer(answer), refusal, cx)
            }
            (
                Some(AccountSignInState::AwaitingApproval { device_code, wait }),
                AccountSignInEvent::Due,
            ) => advance(device_code, *wait, WaitEvent::Due, GoneReason::Denied, cx),
            (Some(AccountSignInState::Granted { token }), AccountSignInEvent::Account(result)) => {
                let email = result.map_err(AccountSignInError::Services)?;
                Ok(Next::new(
                    Some(AccountSignInState::Saving),
                    vec![AccountSignInEffect::Save {
                        token: token.clone(),
                        email,
                    }],
                ))
            }
            (Some(AccountSignInState::Saving), AccountSignInEvent::Saved(result)) => {
                result.map_err(AccountSignInError::Store)?;
                Ok(Next::new(Some(AccountSignInState::Saved), vec![]))
            }
            _ => Err(AccountSignInError::Invalid("unexpected sign-in event")),
        }
    }
}

mttx_machine::transitions! {
    AccountSignIn {
        _ : Begin => Starting,
        Starting : Authorized => AwaitingApproval,
        AwaitingApproval : Polled => AwaitingApproval,
        AwaitingApproval : Polled => Granted,
        AwaitingApproval : Polled => Gone,
        AwaitingApproval : Due => AwaitingApproval,
        AwaitingApproval : Due => Gone,
        Granted : Account => Saving,
        Saving : Saved => Saved,
    }
}
