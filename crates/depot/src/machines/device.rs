//! The device lifecycle. States and events carry no data: the depot writes
//! facts, tokens and push channels in the same transaction as each move.

use std::convert::Infallible;

use mttx_domain::{DeviceActionKind, Timestamp};
use mttx_machine::{Cx, Kind, Machine, Next, transitions};

use super::{machine_cx, machine_run};
use crate::device::{Device, DeviceState, Platform, Resume};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Kind)]
pub enum State {
    Enrolling,
    Enrolled,
    Unenrolling { resume: Resume },
    UnenrollUnconfirmed,
    Unenrolled,
    Revoked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Kind)]
pub enum Event {
    EnrollAndroid,
    AuthenticateApple,
    TokenUpdate,
    StartUnenroll,
    UnenrollReverted,
    MarkEnrolled,
    UnenrollCompleted,
    Checkout,
    UnenrollUnconfirmed,
    Revoke,
}

/// Every event, for tests that drive the machine.
pub const EVENTS: [Event; 10] = [
    Event::EnrollAndroid,
    Event::AuthenticateApple,
    Event::TokenUpdate,
    Event::StartUnenroll,
    Event::UnenrollReverted,
    Event::MarkEnrolled,
    Event::UnenrollCompleted,
    Event::Checkout,
    Event::UnenrollUnconfirmed,
    Event::Revoke,
];

/// Why a move was refused. A refused move changes nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Only enrollment creates a device.
    NotFound,
    AlreadyExists,
    /// The state does not allow the event.
    InvalidState,
    /// The event does not apply to the device's platform.
    WrongPlatform,
}

pub struct Lifecycle;

transitions! {
    Lifecycle {
        _ : EnrollAndroid => Enrolled,
        _ : AuthenticateApple => Enrolling,
        Enrolling : AuthenticateApple => Enrolling,
        Enrolled : AuthenticateApple => Enrolling,
        Unenrolling : AuthenticateApple => Enrolling,
        Unenrolled : AuthenticateApple => Enrolling,
        Revoked : AuthenticateApple => Enrolling,
        Enrolling : TokenUpdate => Enrolled,
        Enrolled : TokenUpdate => Enrolled,
        Unenrolling : TokenUpdate => Unenrolling,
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
    }
}

fn next(state: State, event: Event) -> Option<State> {
    Some(match (state, event) {
        (
            State::Enrolling
            | State::Enrolled
            | State::Unenrolling { .. }
            | State::Unenrolled
            | State::Revoked,
            Event::AuthenticateApple,
        ) => State::Enrolling,
        (State::Enrolling | State::Enrolled, Event::TokenUpdate) => State::Enrolled,
        (
            State::Unenrolling {
                resume: Resume::Enrolling,
            },
            Event::TokenUpdate,
        ) => State::Unenrolling {
            resume: Resume::Enrolled,
        },
        (State::Unenrolling { resume }, Event::TokenUpdate) => State::Unenrolling { resume },
        (State::Enrolling, Event::StartUnenroll) => State::Unenrolling {
            resume: Resume::Enrolling,
        },
        (State::Enrolled, Event::StartUnenroll) => State::Unenrolling {
            resume: Resume::Enrolled,
        },
        (unenrolling @ State::Unenrolling { .. }, Event::StartUnenroll) => unenrolling,
        (
            State::Unenrolling {
                resume: Resume::Enrolling,
            },
            Event::UnenrollReverted,
        ) => State::Enrolling,
        (
            State::Unenrolling {
                resume: Resume::Enrolled,
            },
            Event::UnenrollReverted,
        ) => State::Enrolled,
        (State::Enrolling | State::Enrolled | State::Unenrolling { .. }, Event::MarkEnrolled) => {
            State::Enrolled
        }
        (
            State::Enrolling
            | State::Enrolled
            | State::Unenrolling { .. }
            | State::UnenrollUnconfirmed
            | State::Unenrolled,
            Event::UnenrollCompleted,
        ) => State::Unenrolled,
        (
            State::Enrolling | State::Enrolled | State::Unenrolling { .. } | State::Unenrolled,
            Event::Checkout,
        ) => State::Unenrolled,
        (State::Unenrolling { .. }, Event::UnenrollUnconfirmed) => State::UnenrollUnconfirmed,
        (
            State::Enrolling
            | State::Enrolled
            | State::Unenrolling { .. }
            | State::UnenrollUnconfirmed
            | State::Revoked,
            Event::Revoke,
        ) => State::Revoked,
        _ => return None,
    })
}

impl Machine for Lifecycle {
    type State = State;
    type Event = Event;
    type Effect = Infallible;
    type Error = Error;

    fn step(state: Option<&State>, event: Event, _cx: &Cx<'_>) -> Result<Next<Self>, Error> {
        let next = match state {
            None => match event {
                Event::EnrollAndroid => State::Enrolled,
                Event::AuthenticateApple => State::Enrolling,
                _ => return Err(Error::NotFound),
            },
            Some(_) if event == Event::EnrollAndroid => return Err(Error::AlreadyExists),
            Some(state) => next(*state, event).ok_or(Error::InvalidState)?,
        };
        Ok(Next::new(Some(next), Vec::new()))
    }
}

fn platform_refuses(platform: &Platform, event: Event) -> bool {
    match event {
        Event::EnrollAndroid | Event::UnenrollUnconfirmed => {
            !matches!(platform, Platform::Android(_))
        }
        Event::AuthenticateApple | Event::TokenUpdate | Event::Checkout => {
            !matches!(platform, Platform::Apple(_))
        }
        Event::StartUnenroll
        | Event::UnenrollReverted
        | Event::MarkEnrolled
        | Event::UnenrollCompleted
        | Event::Revoke => false,
    }
}

fn join(state: DeviceState, resume: Option<Resume>) -> Option<State> {
    Some(match state {
        DeviceState::Enrolling => State::Enrolling,
        DeviceState::Enrolled => State::Enrolled,
        DeviceState::Unenrolling => State::Unenrolling { resume: resume? },
        DeviceState::UnenrollUnconfirmed => State::UnenrollUnconfirmed,
        DeviceState::Unenrolled => State::Unenrolled,
        DeviceState::Revoked => State::Revoked,
    })
}

/// Splits a machine state into the stored state and the resume target it carries.
pub(crate) fn split(state: State) -> (DeviceState, Option<Resume>) {
    match state {
        State::Enrolling => (DeviceState::Enrolling, None),
        State::Enrolled => (DeviceState::Enrolled, None),
        State::Unenrolling { resume } => (DeviceState::Unenrolling, Some(resume)),
        State::UnenrollUnconfirmed => (DeviceState::UnenrollUnconfirmed, None),
        State::Unenrolled => (DeviceState::Unenrolled, None),
        State::Revoked => (DeviceState::Revoked, None),
    }
}

/// The state a new device starts in after `event` creates it.
pub fn start(event: Event, now: Timestamp) -> Result<(DeviceState, Option<Resume>), Error> {
    let transition = machine_run::<Lifecycle>(None, event, &machine_cx(now))?;
    transition
        .to()
        .copied()
        .map(split)
        .ok_or(Error::InvalidState)
}

/// Moves `device` through `event` when its platform and state allow it. A refused
/// move returns an error and leaves `device` unchanged.
pub fn step(device: &mut Device, event: Event, now: Timestamp) -> Result<(), Error> {
    if platform_refuses(&device.platform, event) {
        return Err(Error::WrongPlatform);
    }
    let state = join(device.state, device.unenroll_resume).ok_or(Error::InvalidState)?;
    let transition = machine_run::<Lifecycle>(Some(&state), event, &machine_cx(now))?;
    let to = transition.to().copied().ok_or(Error::InvalidState)?;
    (device.state, device.unenroll_resume) = split(to);
    Ok(())
}

/// The point a device action has reached, as far as the device lifecycle cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionPoint {
    Created,
    Received,
    Completed,
    Failed,
    Cancelled,
}

/// The lifecycle move an action at `point` causes for its device, if any.
/// Only unenroll and wipe actions move the lifecycle.
pub fn device_event_for(
    platform: &Platform,
    kind: DeviceActionKind,
    point: ActionPoint,
) -> Option<Event> {
    if !DeviceActionKind::LIFECYCLE.contains(&kind) {
        return None;
    }
    match point {
        ActionPoint::Created => (matches!(platform, Platform::Apple(_))
            && kind == DeviceActionKind::Unenroll)
            .then_some(Event::StartUnenroll),
        ActionPoint::Received => {
            matches!(platform, Platform::Android(_)).then_some(Event::StartUnenroll)
        }
        ActionPoint::Completed => Some(Event::UnenrollCompleted),
        ActionPoint::Failed | ActionPoint::Cancelled => Some(Event::UnenrollReverted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::{Android, Apple, AppleFacts};
    use android_dm_policy::{DeviceFacts, ManagementMode};
    use android_dm_protocol::DeviceId;
    use mttx_domain::TenantId;

    fn at() -> Timestamp {
        Timestamp::from_unix_timestamp(1_800_000_000).expect("valid timestamp")
    }

    fn device(android: bool, event: Event) -> Device {
        let platform = if android {
            Platform::Android(Android {
                mode: ManagementMode::WorkProfile,
                public_key_spki: "key".to_owned(),
                approval_id: mttx_domain::EnrollmentSessionId::from_label("approval"),
                request_sequence: 0,
                facts: DeviceFacts::default(),
                last_status_token: None,
                statuses: Vec::new(),
                last_error: None,
            })
        } else {
            Platform::Apple(Apple {
                udid: "udid".to_owned(),
                certificate_id: None,
                facts: AppleFacts::default(),
                topic: None,
                push_token: None,
                push_magic: None,
                unlock_token: None,
                bootstrap_token: None,
                last_woken_at: None,
            })
        };
        let (state, unenroll_resume) = start(event, at()).expect("creates");
        Device {
            tenant_id: TenantId::parse("tnt_01JZ0000000000000000000000").expect("valid tenant id"),
            id: DeviceId::from_label("device"),
            state,
            unenroll_resume,
            version: 0,
            manifest_token: None,
            enrolled_user: None,
            enrolled_at: at(),
            last_check_in_at: None,
            platform,
        }
    }

    #[tear_pbt::test]
    fn no_sequence_of_moves_puts_a_device_in_the_other_platforms_states(
        android: bool,
        moves: Vec<u8>,
    ) {
        let creation = if android {
            Event::EnrollAndroid
        } else {
            Event::AuthenticateApple
        };
        let mut device = device(android, creation);
        for index in moves {
            let event = EVENTS[usize::from(index) % EVENTS.len()];
            let before = device.clone();
            let platform = std::mem::discriminant(&device.platform);
            if step(&mut device, event, at()).is_err() {
                assert_eq!(device, before);
            }
            assert_eq!(std::mem::discriminant(&device.platform), platform);
            assert!(!(android && device.state == DeviceState::Enrolling));
            assert!(!(!android && device.state == DeviceState::UnenrollUnconfirmed));
        }
    }
}
