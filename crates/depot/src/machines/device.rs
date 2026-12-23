use mttx_domain::Timestamp;
use mttx_machine::{Cx, Kind, Machine, Next, transitions};

use crate::actions::DevicePlatform;
use crate::sql::{AndroidPlatformState, ApplePlatformState};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlatformChannel {
    Android(AndroidPlatformState),
    Apple(ApplePlatformState),
}

impl PlatformChannel {
    pub fn platform(&self) -> DevicePlatform {
        match self {
            Self::Android(_) => DevicePlatform::Android,
            Self::Apple(_) => DevicePlatform::Apple,
        }
    }

    pub fn as_android(&self) -> Option<&AndroidPlatformState> {
        match self {
            Self::Android(state) => Some(state),
            Self::Apple(_) => None,
        }
    }

    pub fn as_android_mut(&mut self) -> Option<&mut AndroidPlatformState> {
        match self {
            Self::Android(state) => Some(state),
            Self::Apple(_) => None,
        }
    }

    pub fn as_apple(&self) -> Option<&ApplePlatformState> {
        match self {
            Self::Apple(state) => Some(state),
            Self::Android(_) => None,
        }
    }

    pub fn as_apple_mut(&mut self) -> Option<&mut ApplePlatformState> {
        match self {
            Self::Apple(state) => Some(state),
            Self::Android(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resume {
    Enrolling,
    Enrolled,
}

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
pub enum State {
    Enrolling(ApplePlatformState),
    Enrolled(PlatformChannel),
    Unenrolling {
        data: PlatformChannel,
        resume: Resume,
    },
    UnenrollUnconfirmed(AndroidPlatformState),
    Unenrolled(PlatformChannel),
    Revoked(PlatformChannel),
}

impl State {
    pub fn channel(&self) -> Option<PlatformChannel> {
        match self {
            Self::Enrolling(apple) => Some(PlatformChannel::Apple(apple.clone())),
            Self::Enrolled(channel)
            | Self::Unenrolling { data: channel, .. }
            | Self::Unenrolled(channel)
            | Self::Revoked(channel) => Some(channel.clone()),
            Self::UnenrollUnconfirmed(android) => Some(PlatformChannel::Android(android.clone())),
        }
    }

    pub fn android(&self) -> Option<&AndroidPlatformState> {
        match self {
            Self::Enrolled(channel)
            | Self::Unenrolling { data: channel, .. }
            | Self::Unenrolled(channel)
            | Self::Revoked(channel) => channel.as_android(),
            Self::UnenrollUnconfirmed(android) => Some(android),
            Self::Enrolling(_) => None,
        }
    }

    pub fn apple(&self) -> Option<&ApplePlatformState> {
        match self {
            Self::Enrolling(apple) => Some(apple),
            Self::Enrolled(channel)
            | Self::Unenrolling { data: channel, .. }
            | Self::Unenrolled(channel)
            | Self::Revoked(channel) => channel.as_apple(),
            Self::UnenrollUnconfirmed(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Kind)]
pub enum Event {
    EnrollAndroid {
        data: AndroidPlatformState,
    },
    AuthenticateApple {
        apple: ApplePlatformState,
    },
    TokenUpdate {
        at: Timestamp,
        topic: String,
        token: Vec<u8>,
        push_magic: String,
        unlock_token: Option<Vec<u8>>,
    },
    ClearPush,
    SetBootstrapToken {
        token: Option<Vec<u8>>,
    },
    Woken {
        at: Timestamp,
    },
    StartUnenroll,
    UnenrollReverted,
    MarkEnrolled,
    UnenrollCompleted,
    Checkout {
        at: Timestamp,
    },
    UnenrollUnconfirmed,
    Revoke,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    SendPush,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    AlreadyExists,
    NotFound,
    InvalidState,
    WrongPlatform,
    Retired,
}

pub struct Device;

transitions! {
    Device {
        _ : EnrollAndroid => Enrolled,
        _ : AuthenticateApple => Enrolling,
        Enrolling : AuthenticateApple => Enrolling,
        Enrolled : AuthenticateApple => Enrolling,
        Unenrolling : AuthenticateApple => Enrolling,
        Unenrolled : AuthenticateApple => Enrolling,
        Enrolling : TokenUpdate => Enrolled,
        Enrolled : TokenUpdate => Enrolled,
        Unenrolling : TokenUpdate => Unenrolling,
        Enrolling : ClearPush => Enrolling,
        Enrolled : ClearPush => Enrolled,
        Unenrolling : ClearPush => Unenrolling,
        Enrolling : SetBootstrapToken => Enrolling,
        Enrolled : SetBootstrapToken => Enrolled,
        Unenrolling : SetBootstrapToken => Unenrolling,
        Enrolling : Woken => Enrolling,
        Enrolled : Woken => Enrolled,
        Unenrolling : Woken => Unenrolling,
        Enrolling : StartUnenroll => Unenrolling,
        Enrolled : StartUnenroll => Unenrolling,
        Unenrolling : StartUnenroll => Unenrolling,
        Unenrolling : UnenrollReverted => Enrolled,
        Unenrolling : UnenrollReverted => Enrolling,
        Enrolling : MarkEnrolled => Enrolled,
        Enrolled : MarkEnrolled => Enrolled,
        Unenrolling : MarkEnrolled => Enrolled,
        Enrolling : UnenrollCompleted => Unenrolled,
        Enrolled : UnenrollCompleted => Unenrolled,
        Unenrolling : UnenrollCompleted => Unenrolled,
        UnenrollUnconfirmed : UnenrollCompleted => Unenrolled,
        Unenrolled : UnenrollCompleted => Unenrolled,
        Enrolling : Checkout => Unenrolled,
        Enrolled : Checkout => Unenrolled,
        Unenrolling : Checkout => Unenrolled,
        Unenrolled : Checkout => Unenrolled,
        Unenrolling : UnenrollUnconfirmed => UnenrollUnconfirmed,
        Enrolling : Revoke => Revoked,
        Enrolled : Revoke => Revoked,
        Unenrolling : Revoke => Revoked,
        UnenrollUnconfirmed : Revoke => Revoked,
        Revoked : Revoke => Revoked,
        Revoked : AuthenticateApple => Enrolling,
    }
}

impl Machine for Device {
    type State = State;
    type Event = Event;
    type Effect = Effect;
    type Error = Error;

    fn step(state: Option<&State>, event: Event, cx: &Cx<'_>) -> Result<Next<Self>, Error> {
        let _ = cx;
        let state = state.cloned();
        let next = match (state, event) {
            (None, Event::EnrollAndroid { data }) => {
                State::Enrolled(PlatformChannel::Android(data))
            }
            (None, Event::AuthenticateApple { apple }) => State::Enrolling(apple),
            (
                Some(
                    State::Enrolling(_)
                    | State::Enrolled(_)
                    | State::Unenrolling { .. }
                    | State::Unenrolled(_)
                    | State::Revoked(_),
                ),
                Event::AuthenticateApple { apple },
            ) => State::Enrolling(apple),
            (Some(State::UnenrollUnconfirmed(_)), Event::AuthenticateApple { .. }) => {
                return Err(Error::Retired);
            }
            (
                Some(State::Enrolling(apple)),
                Event::TokenUpdate {
                    at,
                    topic,
                    token,
                    push_magic,
                    unlock_token,
                },
            ) => {
                let mut updated = apple.clone();
                updated.topic = Some(topic);
                updated.push_token = Some(token);
                updated.push_magic = Some(push_magic);
                if let Some(token) = unlock_token {
                    updated.unlock_token = Some(token);
                }
                let _ = at;
                State::Enrolled(PlatformChannel::Apple(updated))
            }
            (
                Some(State::Enrolled(PlatformChannel::Apple(apple))),
                Event::TokenUpdate {
                    topic,
                    token,
                    push_magic,
                    unlock_token,
                    ..
                },
            ) => {
                let mut updated = apple.clone();
                updated.topic = Some(topic);
                updated.push_token = Some(token);
                updated.push_magic = Some(push_magic);
                if let Some(token) = unlock_token {
                    updated.unlock_token = Some(token);
                }
                State::Enrolled(PlatformChannel::Apple(updated))
            }
            (
                Some(State::Unenrolling {
                    data: PlatformChannel::Apple(apple),
                    resume,
                }),
                Event::TokenUpdate {
                    topic,
                    token,
                    push_magic,
                    unlock_token,
                    ..
                },
            ) => {
                let mut updated = apple.clone();
                updated.topic = Some(topic);
                updated.push_token = Some(token);
                updated.push_magic = Some(push_magic);
                if let Some(token) = unlock_token {
                    updated.unlock_token = Some(token);
                }
                State::Unenrolling {
                    data: PlatformChannel::Apple(updated),
                    resume,
                }
            }
            (
                Some(
                    State::Enrolled(PlatformChannel::Android(_))
                    | State::Unenrolling {
                        data: PlatformChannel::Android(_),
                        ..
                    },
                ),
                Event::TokenUpdate { .. },
            ) => {
                return Err(Error::WrongPlatform);
            }
            (Some(State::Enrolling(apple)), Event::ClearPush) => {
                let mut updated = apple.clone();
                updated.topic = None;
                updated.push_token = None;
                updated.push_magic = None;
                State::Enrolling(updated)
            }
            (Some(State::Enrolled(channel)), Event::ClearPush) => {
                State::Enrolled(clear_push(channel)?)
            }
            (Some(State::Unenrolling { data, resume }), Event::ClearPush) => State::Unenrolling {
                data: clear_push(data)?,
                resume,
            },
            (Some(State::Enrolling(apple)), Event::SetBootstrapToken { token }) => {
                let mut updated = apple.clone();
                updated.bootstrap_token = token;
                State::Enrolling(updated)
            }
            (Some(State::Enrolled(channel)), Event::SetBootstrapToken { token }) => {
                let mut data = channel;
                data.as_apple_mut()
                    .ok_or(Error::WrongPlatform)?
                    .bootstrap_token = token;
                State::Enrolled(data)
            }
            (Some(State::Unenrolling { data, resume }), Event::SetBootstrapToken { token }) => {
                let mut data = data;
                data.as_apple_mut()
                    .ok_or(Error::WrongPlatform)?
                    .bootstrap_token = token;
                State::Unenrolling { data, resume }
            }
            (Some(State::Enrolling(apple)), Event::Woken { at }) => {
                let mut updated = apple.clone();
                updated.last_woken_at = Some(at);
                State::Enrolling(updated)
            }
            (Some(State::Enrolled(channel)), Event::Woken { at }) => {
                let mut data = channel;
                data.as_apple_mut()
                    .ok_or(Error::WrongPlatform)?
                    .last_woken_at = Some(at);
                State::Enrolled(data)
            }
            (Some(State::Unenrolling { data, resume }), Event::Woken { at }) => {
                let mut data = data;
                data.as_apple_mut()
                    .ok_or(Error::WrongPlatform)?
                    .last_woken_at = Some(at);
                State::Unenrolling { data, resume }
            }
            (Some(State::Enrolling(apple)), Event::StartUnenroll) => State::Unenrolling {
                data: PlatformChannel::Apple(apple.clone()),
                resume: Resume::Enrolling,
            },
            (Some(State::Enrolled(channel)), Event::StartUnenroll) => {
                let resume = match channel {
                    PlatformChannel::Apple(_) => Resume::Enrolled,
                    PlatformChannel::Android(_) => Resume::Enrolled,
                };
                let effects = vec![Effect::SendPush];
                let next = State::Unenrolling {
                    data: channel,
                    resume,
                };
                return Ok(Next::new(Some(next), effects));
            }
            (Some(State::Unenrolling { data, resume }), Event::StartUnenroll) => {
                State::Unenrolling {
                    data: data.clone(),
                    resume,
                }
            }
            (Some(State::Unenrolling { data, resume }), Event::UnenrollReverted) => match resume {
                Resume::Enrolling => match data {
                    PlatformChannel::Apple(apple) => State::Enrolling(apple),
                    PlatformChannel::Android(_) => return Err(Error::WrongPlatform),
                },
                Resume::Enrolled => State::Enrolled(data),
            },
            (Some(State::Enrolling(apple)), Event::MarkEnrolled) => {
                State::Enrolled(PlatformChannel::Apple(apple.clone()))
            }
            (Some(State::Enrolled(channel)), Event::MarkEnrolled) => {
                State::Enrolled(channel.clone())
            }
            (Some(State::Unenrolling { data, .. }), Event::MarkEnrolled) => {
                State::Enrolled(data.clone())
            }
            (Some(State::Enrolling(apple)), Event::UnenrollCompleted) => {
                State::Unenrolled(PlatformChannel::Apple(apple.clone()))
            }
            (Some(State::Enrolled(channel)), Event::UnenrollCompleted) => {
                State::Unenrolled(channel.clone())
            }
            (Some(State::Unenrolling { data, .. }), Event::UnenrollCompleted) => {
                State::Unenrolled(data)
            }
            (Some(State::UnenrollUnconfirmed(android)), Event::UnenrollCompleted) => {
                State::Unenrolled(PlatformChannel::Android(android))
            }
            (Some(State::Enrolling(apple)), Event::Checkout { at }) => {
                State::Unenrolled(PlatformChannel::Apple(checkout_channel(&apple, at)))
            }
            (Some(State::Enrolled(PlatformChannel::Apple(apple))), Event::Checkout { at }) => {
                State::Unenrolled(PlatformChannel::Apple(checkout_channel(&apple, at)))
            }
            (
                Some(State::Unenrolling {
                    data: PlatformChannel::Apple(apple),
                    ..
                }),
                Event::Checkout { at },
            ) => State::Unenrolled(PlatformChannel::Apple(checkout_channel(&apple, at))),
            (Some(State::Unenrolled(PlatformChannel::Apple(apple))), Event::Checkout { at }) => {
                State::Unenrolled(PlatformChannel::Apple(checkout_channel(&apple, at)))
            }
            (
                Some(
                    State::Enrolled(PlatformChannel::Android(_))
                    | State::Unenrolling {
                        data: PlatformChannel::Android(_),
                        ..
                    }
                    | State::UnenrollUnconfirmed(_),
                ),
                Event::Checkout { .. },
            ) => {
                return Err(Error::WrongPlatform);
            }
            (Some(State::Unenrolled(channel)), Event::UnenrollCompleted) => {
                State::Unenrolled(channel)
            }
            (Some(State::Unenrolling { data, .. }), Event::UnenrollUnconfirmed) => match data {
                PlatformChannel::Android(android) => State::UnenrollUnconfirmed(android),
                PlatformChannel::Apple(_) => return Err(Error::WrongPlatform),
            },
            (Some(State::Enrolling(apple)), Event::Revoke) => {
                State::Revoked(PlatformChannel::Apple(apple.clone()))
            }
            (Some(State::Enrolled(channel)), Event::Revoke) => State::Revoked(channel.clone()),
            (Some(State::Unenrolling { data, .. }), Event::Revoke) => State::Revoked(data.clone()),
            (Some(State::UnenrollUnconfirmed(android)), Event::Revoke) => {
                State::Revoked(PlatformChannel::Android(android.clone()))
            }
            (Some(State::Revoked(channel)), Event::Revoke) => State::Revoked(channel.clone()),
            (Some(_), Event::EnrollAndroid { .. }) => return Err(Error::AlreadyExists),
            (None, _) => return Err(Error::NotFound),
            (Some(_), _) => return Err(Error::InvalidState),
        };
        Ok(Next::new(Some(next), Vec::new()))
    }
}

fn checkout_channel(apple: &ApplePlatformState, at: Timestamp) -> ApplePlatformState {
    let mut cleared = apple.clone();
    cleared.topic = None;
    cleared.push_token = None;
    cleared.push_magic = None;
    cleared.unlock_token = None;
    cleared.unenrolled_at = Some(at);
    cleared
}

fn clear_push(channel: PlatformChannel) -> Result<PlatformChannel, Error> {
    match channel {
        PlatformChannel::Android(_) => Err(Error::WrongPlatform),
        PlatformChannel::Apple(mut apple) => {
            apple.topic = None;
            apple.push_token = None;
            apple.push_magic = None;
            Ok(PlatformChannel::Apple(apple))
        }
    }
}
