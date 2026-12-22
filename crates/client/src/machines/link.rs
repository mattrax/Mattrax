use mttx_api::{
    GetTenantError, StartTenantLinkResponse, StartTenantServicesLinkError, TenantLinkStatus,
    TenantView,
};

fn link_error<E: std::fmt::Display>(error: CallError<E>, expired: fn(&E) -> bool) -> LinkError {
    match &error {
        CallError::Api(failure) if expired(&failure.error) => LinkError::SessionExpired,
        _ => LinkError::Api(error.to_string()),
    }
}
use mttx_domain::Timestamp;
use mttx_machine::{
    Answer, Cx, Kind, Machine, Next, Wait, WaitEffect, WaitError, WaitEvent, WaitFailure, WaitState,
};
use time::{Duration, OffsetDateTime};

use crate::error::CallError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkError {
    Invalid(&'static str),
    Api(String),
    SessionExpired,
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => f.write_str(message),
            Self::Api(message) => f.write_str(message),
            Self::SessionExpired => f.write_str("this sign-in has expired; sign in again"),
        }
    }
}

impl std::error::Error for LinkError {}

#[derive(Clone, Kind)]
pub enum LinkState {
    Starting,
    AwaitingApproval {
        approve_url: String,
        expires_at: OffsetDateTime,
        wait: WaitState,
    },
    Linked,
    TimedOut,
}

#[derive(Kind)]
pub enum LinkEvent {
    Begin,
    TenantChecked(Result<TenantView, CallError<GetTenantError>>),
    Started(Result<StartTenantLinkResponse, CallError<StartTenantServicesLinkError>>),
    Polled(Result<TenantView, CallError<GetTenantError>>),
    Due,
}

#[derive(Clone, Debug)]
pub enum LinkEffect {
    CheckTenant,
    StartLink,
    OpenBrowser { approve_url: String },
    PollTenant,
    Sleep(Duration),
    Report(LinkReport),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkReport {
    AlreadyLinked,
    Waiting,
    Linked,
}

pub struct Link;

fn offset(timestamp: Timestamp) -> OffsetDateTime {
    timestamp.to_offset_date_time()
}

fn is_active(view: &TenantView) -> bool {
    view.link
        .as_ref()
        .is_some_and(|link| link.status == TenantLinkStatus::Active)
}

fn poll(
    approve_url: String,
    expires_at: OffsetDateTime,
    state: WaitState,
    event: WaitEvent<()>,
    cx: &Cx<'_>,
) -> Result<Next<Link>, LinkError> {
    let next = Wait::<()>::step(Some(&state), event, cx).map_err(|error| {
        LinkError::Invalid(match error {
            WaitError::TooEarly => "poll timer fired too early",
            _ => "polling was not waiting",
        })
    })?;
    let wait_state = next.state.ok_or(LinkError::Invalid("polling ended"))?;
    let effect = next
        .effects
        .into_iter()
        .next()
        .ok_or(LinkError::Invalid("polling produced no effect"))?;
    match effect {
        WaitEffect::Poll => Ok(Next::new(
            Some(LinkState::AwaitingApproval {
                approve_url,
                expires_at,
                wait: wait_state,
            }),
            vec![LinkEffect::PollTenant],
        )),
        WaitEffect::Sleep(duration) => Ok(Next::new(
            Some(LinkState::AwaitingApproval {
                approve_url,
                expires_at,
                wait: wait_state,
            }),
            vec![LinkEffect::Sleep(duration)],
        )),
        WaitEffect::Done(()) => Ok(Next::new(
            Some(LinkState::Linked),
            vec![LinkEffect::Report(LinkReport::Linked)],
        )),
        WaitEffect::Failed(failure) => match failure {
            WaitFailure::TimedOut => Ok(Next::new(Some(LinkState::TimedOut), vec![])),
            WaitFailure::Refused => Err(LinkError::Api("the link was refused".to_owned())),
        },
    }
}

impl Machine for Link {
    type State = LinkState;
    type Event = LinkEvent;
    type Effect = LinkEffect;
    type Error = LinkError;

    fn step(
        state: Option<&LinkState>,
        event: LinkEvent,
        cx: &Cx<'_>,
    ) -> Result<Next<Self>, Self::Error> {
        match (state, event) {
            (None, LinkEvent::Begin) => Ok(Next::new(
                Some(LinkState::Starting),
                vec![LinkEffect::CheckTenant],
            )),
            (None, _) => Err(LinkError::Invalid("link has not started")),
            (Some(LinkState::Linked | LinkState::TimedOut), _) => {
                Err(LinkError::Invalid("link has finished"))
            }
            (Some(LinkState::Starting), LinkEvent::TenantChecked(result)) => {
                let view = result.map_err(|error| link_error(error, GetTenantError::is_session_expired))?;
                if is_active(&view) {
                    Ok(Next::new(
                        Some(LinkState::Linked),
                        vec![LinkEffect::Report(LinkReport::AlreadyLinked)],
                    ))
                } else {
                    Ok(Next::new(Some(LinkState::Starting), vec![LinkEffect::StartLink]))
                }
            }
            (Some(LinkState::Starting), LinkEvent::Started(result)) => match result {
                Ok(started) => {
                    let expires_at = offset(started.expires_at);
                    let interval = Duration::seconds(2);
                    let wait = Wait::<()>::step(
                        None,
                        WaitEvent::Start {
                            interval,
                            deadline: expires_at,
                        },
                        cx,
                    )
                    .map_err(|error| {
                        LinkError::Invalid(match error {
                            WaitError::ZeroInterval => "poll interval must be positive",
                            _ => "polling was not started",
                        })
                    })?;
                    let wait_state = wait
                        .state
                        .ok_or(LinkError::Invalid("polling did not start"))?;
                    let effect = wait
                        .effects
                        .into_iter()
                        .next()
                        .ok_or(LinkError::Invalid("polling produced no effect"))?;
                    if !matches!(effect, WaitEffect::Poll) {
                        return Err(LinkError::Invalid("polling did not ask to poll"));
                    }
                    Ok(Next::new(
                        Some(LinkState::AwaitingApproval {
                            approve_url: started.approve_url.clone(),
                            expires_at,
                            wait: wait_state,
                        }),
                        vec![
                            LinkEffect::OpenBrowser {
                                approve_url: started.approve_url,
                            },
                            LinkEffect::Report(LinkReport::Waiting),
                            LinkEffect::PollTenant,
                        ],
                    ))
                }
                Err(CallError::Api(failure))
                    if matches!(
                        failure.error,
                        StartTenantServicesLinkError::ServicesLinkActive { .. }
                    ) =>
                {
                    Ok(Next::new(
                        Some(LinkState::Linked),
                        vec![LinkEffect::Report(LinkReport::AlreadyLinked)],
                    ))
                }
                Err(error) => Err(link_error(error, StartTenantServicesLinkError::is_session_expired)),
            },
            (
                Some(LinkState::AwaitingApproval {
                    approve_url,
                    expires_at,
                    wait,
                }),
                LinkEvent::Polled(result),
            ) => {
                let answer = match result {
                    Ok(view) if is_active(&view) => Answer::Ready(()),
                    Ok(_) => Answer::Pending,
                    Err(CallError::Api(failure))
                        if matches!(
                            failure.error,
                            GetTenantError::TenantNotFound { .. }
                                | GetTenantError::NoAccess { .. }
                                | GetTenantError::InsufficientPermission { .. }
                        ) =>
                    {
                        Answer::Pending
                    }
                    Err(error) => return Err(link_error(error, GetTenantError::is_session_expired)),
                };
                poll(
                    approve_url.clone(),
                    *expires_at,
                    *wait,
                    WaitEvent::Answer(answer),
                    cx,
                )
            }
            (
                Some(LinkState::AwaitingApproval {
                    approve_url,
                    expires_at,
                    wait,
                }),
                LinkEvent::Due,
            ) => poll(approve_url.clone(), *expires_at, *wait, WaitEvent::Due, cx),
            _ => Err(LinkError::Invalid("unexpected link event")),
        }
    }
}

mttx_machine::transitions! {
    Link {
        _ : Begin => Starting,
        Starting : TenantChecked => Starting,
        Starting : TenantChecked => Linked,
        Starting : Started => AwaitingApproval,
        Starting : Started => Linked,
        AwaitingApproval : Polled => AwaitingApproval,
        AwaitingApproval : Polled => Linked,
        AwaitingApproval : Due => AwaitingApproval,
        AwaitingApproval : Due => TimedOut,
    }
}
