use mttx_api::{DeviceAuthorization, PostOAuthDeviceAuthorizationError, GetSessionError, SessionInfo};
use mttx_machine::{Answer, Cx, Kind, Machine, Next, Wait, WaitEffect, WaitError, WaitEvent, WaitFailure, WaitState};
use mttx_domain::TenantId;
use time::{Duration, OffsetDateTime};

use crate::client::DeviceGrant;
use crate::credentials::{StoredCredential, StoredKey};
use crate::dpop::DpopKey;
use crate::error::CallError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInError {
    Invalid(&'static str),
    Api(String),
    Store(String),
}

impl std::fmt::Display for SignInError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => f.write_str(message),
            Self::Api(message) | Self::Store(message) => f.write_str(message),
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

#[derive(Clone, Kind)]
pub enum SignInState {
    Starting,
    AwaitingApproval {
        user_code: String,
        approve_url: String,
        interval: Duration,
        expires_at: OffsetDateTime,
        device_code: String,
        key: DpopKey,
        wait: WaitState,
    },
    Granted {
        token: String,
        jkt: String,
        key: DpopKey,
        session: Option<SessionInfo>,
    },
    Saved,
    Gone,
}

#[derive(Kind)]
pub enum SignInEvent {
    Begin { tenant: Option<TenantId> },
    Authorized(Result<DeviceAuthorization, CallError<PostOAuthDeviceAuthorizationError>>),
    Polled(Result<DeviceGrant, CallError<mttx_api::PostOAuthTokenError>>),
    Due,
    Session(Result<SessionInfo, CallError<GetSessionError>>),
    Saved(Result<(), String>),
}

#[derive(Clone)]
pub enum SignInEffect {
    RequestAuthorization { tenant: Option<TenantId> },
    OpenBrowser { user_code: String, approve_url: String },
    PollToken { device_code: String, key: DpopKey },
    Sleep(Duration),
    CheckSession { token: String, key: DpopKey },
    SaveCredential(StoredCredential),
    Abort(GoneReason),
}

impl std::fmt::Debug for SignInEffect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RequestAuthorization { tenant } => f.debug_tuple("RequestAuthorization").field(tenant).finish(),
            Self::OpenBrowser { user_code, approve_url } => f.debug_struct("OpenBrowser").field("user_code", user_code).field("approve_url", approve_url).finish(),
            Self::PollToken { device_code, .. } => f.debug_tuple("PollToken").field(device_code).finish(),
            Self::Sleep(duration) => f.debug_tuple("Sleep").field(duration).finish(),
            Self::CheckSession { token, .. } => f.debug_tuple("CheckSession").field(token).finish(),
            Self::SaveCredential(credential) => f.debug_tuple("SaveCredential").field(credential).finish(),
            Self::Abort(reason) => f.debug_tuple("Abort").field(reason).finish(),
        }
    }
}

pub struct SignIn;

#[allow(clippy::too_many_arguments)]
fn wait_poll(
    device_code: String,
    key: DpopKey,
    wait_event: WaitEvent<DeviceGrant>,
    cx: &Cx<'_>,
    state: WaitState,
    user_code: String,
    approve_url: String,
    interval: Duration,
    expires_at: OffsetDateTime,
    refusal: Option<GoneReason>,
) -> Result<Next<SignIn>, SignInError> {
    let next = Wait::<DeviceGrant>::step(Some(&state), wait_event, cx).map_err(|error| {
        SignInError::Invalid(match error {
            WaitError::TooEarly => "poll timer fired too early",
            _ => "polling was not waiting",
        })
    })?;
    let wait_state = next.state.ok_or(SignInError::Invalid("polling ended"))?;
    let effect = next.effects.into_iter().next().ok_or(SignInError::Invalid("polling produced no effect"))?;
    match effect {
        WaitEffect::Poll => Ok(Next::new(
            Some(SignInState::AwaitingApproval {
                user_code,
                approve_url,
                interval,
                expires_at,
                device_code: device_code.clone(),
                key: key.clone(),
                wait: wait_state,
            }),
            vec![SignInEffect::PollToken { device_code, key }],
        )),
        WaitEffect::Sleep(duration) => Ok(Next::new(
            Some(SignInState::AwaitingApproval {
                user_code,
                approve_url,
                interval,
                expires_at,
                device_code,
                key,
                wait: wait_state,
            }),
            vec![SignInEffect::Sleep(duration)],
        )),
        WaitEffect::Done(grant) => {
            let jkt = key.thumbprint().map_err(SignInError::Api)?;
            let token = grant.access_token;
            Ok(Next::new(
                Some(SignInState::Granted {
                    token: token.clone(),
                    jkt,
                    key: key.clone(),
                    session: None,
                }),
                vec![SignInEffect::CheckSession { token, key }],
            ))
        }
        WaitEffect::Failed(failure) => {
            let reason = match failure {
                WaitFailure::TimedOut => GoneReason::TimedOut,
                WaitFailure::Refused => refusal.unwrap_or(GoneReason::Denied),
            };
            Ok(Next::new(Some(SignInState::Gone), vec![SignInEffect::Abort(reason)]))
        }
    }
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
            (None, SignInEvent::Begin { tenant }) => Ok(Next::new(
                Some(SignInState::Starting),
                vec![SignInEffect::RequestAuthorization { tenant }],
            )),
            (None, _) => Err(SignInError::Invalid("sign-in has not started")),
            (Some(SignInState::Saved | SignInState::Gone), _) => {
                Err(SignInError::Invalid("sign-in has finished"))
            }
            (Some(SignInState::Starting), SignInEvent::Authorized(result)) => {
                let authorization = result.map_err(|error| SignInError::Api(error.to_string()))?;
                let key = DpopKey::generate_with(|dst| cx.entropy.fill_bytes(dst)).map_err(SignInError::Api)?;
                let interval = Duration::seconds(i64::try_from(authorization.interval.max(1)).unwrap_or(i64::MAX));
                let expires_at = cx.now + Duration::seconds(i64::try_from(authorization.expires_in).unwrap_or(i64::MAX));
                let wait = Wait::<DeviceGrant>::step(
                    None,
                    WaitEvent::Start {
                        interval,
                        deadline: expires_at,
                    },
                    cx,
                )
                .map_err(|error| SignInError::Invalid(match error {
                    WaitError::ZeroInterval => "poll interval must be positive",
                    _ => "polling was not started",
                }))?;
                let wait_state = wait.state.ok_or(SignInError::Invalid("polling did not start"))?;
                let effect = wait.effects.into_iter().next().ok_or(SignInError::Invalid("polling produced no effect"))?;
                let WaitEffect::Poll = effect else {
                    return Err(SignInError::Invalid("polling did not ask to poll"));
                };
                Ok(Next::new(
                    Some(SignInState::AwaitingApproval {
                        user_code: authorization.user_code.clone(),
                        approve_url: authorization.verification_uri_complete.clone(),
                        interval,
                        expires_at,
                        device_code: authorization.device_code.clone(),
                        key: key.clone(),
                        wait: wait_state,
                    }),
                    vec![
                        SignInEffect::OpenBrowser {
                            user_code: authorization.user_code,
                            approve_url: authorization.verification_uri_complete,
                        },
                        SignInEffect::PollToken {
                            device_code: authorization.device_code,
                            key,
                        },
                    ],
                ))
            }
            (
                Some(SignInState::AwaitingApproval {
                    user_code,
                    approve_url,
                    interval,
                    expires_at,
                    device_code,
                    key,
                    wait,
                }),
                SignInEvent::Polled(result),
            ) => {
                let mut refusal = None;
                let answer = match result {
                    Ok(grant) => Answer::Ready(grant),
                    Err(CallError::Api(failure)) => match failure.error {
                        mttx_api::PostOAuthTokenError::AuthorizationPending => Answer::Pending,
                        mttx_api::PostOAuthTokenError::AccessDenied
                        | mttx_api::PostOAuthTokenError::InvalidGrant => {
                            refusal = Some(GoneReason::Denied);
                            Answer::Refused
                        }
                        mttx_api::PostOAuthTokenError::ExpiredToken => {
                            refusal = Some(GoneReason::Expired);
                            Answer::Refused
                        }
                        mttx_api::PostOAuthTokenError::ServerError
                        | mttx_api::PostOAuthTokenError::Unrecognised => {
                            return Err(SignInError::Api(failure.into_error().to_string()));
                        }
                    },
                    Err(CallError::Other(error)) => return Err(SignInError::Api(error.to_string())),
                };
                wait_poll(
                    device_code.clone(),
                    key.clone(),
                    WaitEvent::Answer(answer),
                    cx,
                    *wait,
                    user_code.clone(),
                    approve_url.clone(),
                    *interval,
                    *expires_at,
                    refusal,
                )
            }
            (
                Some(SignInState::AwaitingApproval {
                    user_code,
                    approve_url,
                    interval,
                    expires_at,
                    device_code,
                    key,
                    wait,
                }),
                SignInEvent::Due,
            ) => wait_poll(
                device_code.clone(),
                key.clone(),
                WaitEvent::Due,
                cx,
                *wait,
                user_code.clone(),
                approve_url.clone(),
                *interval,
                *expires_at,
                None,
            ),
            (
                Some(SignInState::Granted {
                    token,
                    jkt,
                    key,
                    session: None,
                }),
                SignInEvent::Session(result),
            ) => {
                let session = result.map_err(|error| SignInError::Api(error.to_string()))?;
                let credential = StoredCredential {
                    email: session.email.as_ref().map(|email| email.to_string()),
                    provider: session.provider.clone(),
                    subject: session.subject.clone(),
                    token: token.clone(),
                    key: StoredKey::from_key(key),
                };
                Ok(Next::new(
                    Some(SignInState::Granted {
                        token: token.clone(),
                        jkt: jkt.clone(),
                        key: key.clone(),
                        session: Some(session),
                    }),
                    vec![SignInEffect::SaveCredential(credential)],
                ))
            }
            (
                Some(SignInState::Granted {
                    session: Some(_), ..
                }),
                SignInEvent::Saved(result),
            ) => {
                result.map_err(SignInError::Store)?;
                Ok(Next::new(Some(SignInState::Saved), vec![]))
            }
            _ => Err(SignInError::Invalid("unexpected sign-in event")),
        }
    }
}

mttx_machine::transitions! {
    SignIn {
        _ : Begin => Starting,
        Starting : Authorized => AwaitingApproval,
        AwaitingApproval : Polled => AwaitingApproval,
        AwaitingApproval : Polled => Granted,
        AwaitingApproval : Polled => Gone,
        AwaitingApproval : Due => AwaitingApproval,
        AwaitingApproval : Due => Gone,
        Granted : Session => Granted,
        Granted : Saved => Saved,
    }
}
