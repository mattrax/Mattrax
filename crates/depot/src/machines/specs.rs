use android_dm_protocol::CommandOutcome;
use mttx_domain::Timestamp;
use mttx_machine::check::{Limits, Spec, Stepped, explore};
use time::{Duration, OffsetDateTime};

use super::apple_command::{AppleCommand, Event as AppleEvent, Outcome, State as AppleState};
use super::device::{Device, Event as DeviceEvent, PlatformChannel, State as DeviceState};
use super::device_action::{DeviceAction, Event as ActionEvent, State as ActionState};
use super::tenant::{Event, Tenant, TenantState};
use super::{machine_now, timestamp};
use crate::actions::DevicePlatform;
use crate::sql::{AndroidPlatformState, ApplePlatformState};

const RESTORE_WINDOW_DAYS: i64 = 30;

fn epoch() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1_800_000_000).expect("valid timestamp")
}

fn shift(time: OffsetDateTime, seconds: i64) -> OffsetDateTime {
    time.checked_add(Duration::seconds(seconds))
        .expect("clock stays in range")
}

fn restore_by(deleted_at: &Timestamp) -> OffsetDateTime {
    machine_now(*deleted_at)
        .checked_add(Duration::days(RESTORE_WINDOW_DAYS))
        .expect("restore deadline stays in range")
}

struct TenantSpec;

impl Spec for TenantSpec {
    type Machine = Tenant;
    type Key = String;

    fn initial(&self) -> Vec<Option<TenantState>> {
        vec![None, Some(TenantState::Active)]
    }

    fn key(&self, state: Option<&TenantState>) -> String {
        format!("{state:?}")
    }

    fn clocks(&self, state: Option<&TenantState>) -> Vec<OffsetDateTime> {
        match state {
            Some(TenantState::Deleted { at }) => {
                let deadline = restore_by(at);
                vec![
                    machine_now(*at),
                    shift(deadline, -1),
                    deadline,
                    shift(deadline, 1),
                ]
            }
            _ => vec![epoch()],
        }
    }

    fn events(&self, _state: Option<&TenantState>, _now: OffsetDateTime) -> Vec<Event> {
        vec![Event::Delete, Event::Restore, Event::Purge]
    }

    fn label(&self, event: &Event) -> String {
        format!("{event:?}")
    }

    fn step(&self, stepped: &Stepped<'_, Tenant>) -> Result<(), String> {
        let Ok(next) = stepped.outcome else {
            return Ok(());
        };
        match (stepped.event, stepped.from) {
            (Event::Delete, _) if !matches!(next.state, Some(TenantState::Deleted { .. })) => {
                Err("a delete did not leave the tenant deleted".to_owned())
            }
            (Event::Restore, Some(TenantState::Deleted { at }))
                if stepped.now >= restore_by(at) =>
            {
                Err(format!(
                    "restore accepted at {} but the restore window closed at {}",
                    stepped.now,
                    restore_by(at),
                ))
            }
            (Event::Purge, Some(TenantState::Deleted { at })) if stepped.now < restore_by(at) => {
                Err(format!(
                    "purge accepted at {} before the restore window closed at {}",
                    stepped.now,
                    restore_by(at),
                ))
            }
            _ => Ok(()),
        }
    }
}

#[test]
fn tenant_machine_meets_its_spec() {
    let report =
        explore(&TenantSpec, Limits::default()).unwrap_or_else(|violation| panic!("{violation}"));
    assert!(report.exhausted);
    assert!(report.missing.is_empty(), "{:?}", report.missing);
}

fn stamp(seconds: i64) -> Timestamp {
    Timestamp::from_unix_timestamp(1_800_000_000 + seconds).expect("valid timestamp")
}

fn platform_of(state: &DeviceState) -> Option<DevicePlatform> {
    state.channel().map(|channel| channel.platform())
}

struct DeviceSpec;

impl Spec for DeviceSpec {
    type Machine = Device;
    type Key = String;

    fn key(&self, state: Option<&DeviceState>) -> String {
        format!("{state:?}")
    }

    fn events(&self, _state: Option<&DeviceState>, _now: OffsetDateTime) -> Vec<DeviceEvent> {
        let apple = ApplePlatformState {
            created_at: Some(stamp(0)),
            ..ApplePlatformState::default()
        };
        vec![
            DeviceEvent::EnrollAndroid {
                data: AndroidPlatformState::default(),
            },
            DeviceEvent::AuthenticateApple { apple },
            DeviceEvent::TokenUpdate {
                at: stamp(0),
                topic: "t".to_owned(),
                token: vec![1],
                push_magic: "m".to_owned(),
                unlock_token: None,
            },
            DeviceEvent::TokenUpdate {
                at: stamp(0),
                topic: "t".to_owned(),
                token: vec![1],
                push_magic: "m".to_owned(),
                unlock_token: Some(vec![2]),
            },
            DeviceEvent::ClearPush,
            DeviceEvent::SetBootstrapToken { token: None },
            DeviceEvent::SetBootstrapToken {
                token: Some(vec![3]),
            },
            DeviceEvent::Woken { at: stamp(0) },
            DeviceEvent::StartUnenroll,
            DeviceEvent::UnenrollReverted,
            DeviceEvent::MarkEnrolled,
            DeviceEvent::UnenrollCompleted,
            DeviceEvent::Checkout { at: stamp(0) },
            DeviceEvent::Checkout { at: stamp(1) },
            DeviceEvent::UnenrollUnconfirmed,
            DeviceEvent::Revoke,
        ]
    }

    fn label(&self, event: &DeviceEvent) -> String {
        format!("{event:?}")
    }

    fn invariant(&self, state: Option<&DeviceState>) -> Result<(), String> {
        match state {
            Some(DeviceState::Enrolling(apple)) if apple.push_token.is_some() => {
                Err("an enrolling Apple device holds a push token".to_owned())
            }
            _ => Ok(()),
        }
    }

    fn step(&self, stepped: &Stepped<'_, Device>) -> Result<(), String> {
        let (Ok(next), Some(from)) = (stepped.outcome, stepped.from) else {
            return Ok(());
        };
        let Some(to) = next.state.as_ref() else {
            return Ok(());
        };
        if platform_of(from) != platform_of(to) {
            return Err(format!(
                "the platform changed from {:?} to {:?}",
                platform_of(from),
                platform_of(to),
            ));
        }
        if let (
            DeviceEvent::Checkout { .. },
            DeviceState::Unenrolled(PlatformChannel::Apple(before)),
        ) = (stepped.event, from)
        {
            let after = to.apple().and_then(|apple| apple.unenrolled_at);
            if before.unenrolled_at.is_some() && after != before.unenrolled_at {
                return Err(format!(
                    "a checkout moved unenrolled_at from {:?} to {after:?}",
                    before.unenrolled_at,
                ));
            }
        }
        Ok(())
    }

    fn terminal(&self, state: Option<&DeviceState>) -> bool {
        matches!(
            state,
            Some(DeviceState::Unenrolled(_) | DeviceState::Revoked(_))
        )
    }
}

#[test]
fn device_machine_meets_its_spec() {
    let report =
        explore(&DeviceSpec, Limits::default()).unwrap_or_else(|violation| panic!("{violation}"));
    assert!(report.exhausted);
    assert!(report.missing.is_empty(), "{:?}", report.missing);
}

fn latest(state: &ActionState) -> Option<Timestamp> {
    match state {
        ActionState::Queued => None,
        ActionState::Delivered { at }
        | ActionState::Acknowledged { at, .. }
        | ActionState::Completed { at, .. }
        | ActionState::Failed { at, .. }
        | ActionState::Cancelled { at } => Some(*at),
    }
}

struct DeviceActionSpec;

impl Spec for DeviceActionSpec {
    type Machine = DeviceAction;
    type Key = String;

    fn key(&self, state: Option<&ActionState>) -> String {
        format!("{state:?}")
    }

    fn clocks(&self, state: Option<&ActionState>) -> Vec<OffsetDateTime> {
        let base = state.and_then(latest).map_or_else(epoch, machine_now);
        vec![base, shift(base, 1)]
    }

    fn events(&self, _state: Option<&ActionState>, now: OffsetDateTime) -> Vec<ActionEvent> {
        let at = timestamp(now);
        vec![
            ActionEvent::Create,
            ActionEvent::Delivered { at },
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Received,
                detail: None,
                at,
            },
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Completed,
                detail: None,
                at,
            },
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Failed,
                detail: None,
                at,
            },
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Failed,
                detail: Some("x".to_owned()),
                at,
            },
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Unsupported,
                detail: None,
                at,
            },
            ActionEvent::Failed {
                code: "e".to_owned(),
                at,
            },
            ActionEvent::Cancel { at },
            ActionEvent::CheckedIn { at },
        ]
    }

    fn label(&self, event: &ActionEvent) -> String {
        format!("{event:?}")
    }

    fn invariant(&self, state: Option<&ActionState>) -> Result<(), String> {
        match state {
            Some(ActionState::Completed {
                delivered_at,
                acknowledged_at,
                at,
            }) => {
                let delivered_ok = match (delivered_at, acknowledged_at) {
                    (Some(delivered), Some(acknowledged)) => delivered <= acknowledged,
                    _ => true,
                };
                let acknowledged_ok =
                    acknowledged_at.is_none_or(|acknowledged| acknowledged <= *at);
                if delivered_ok && acknowledged_ok {
                    Ok(())
                } else {
                    Err(format!(
                        "a completion is out of order: delivered {delivered_at:?}, acknowledged {acknowledged_at:?}, completed {at}"
                    ))
                }
            }
            Some(ActionState::Failed { code, .. }) if code.is_empty() => {
                Err("a failure has no code".to_owned())
            }
            _ => Ok(()),
        }
    }

    fn step(&self, stepped: &Stepped<'_, DeviceAction>) -> Result<(), String> {
        let settled = matches!(
            stepped.from,
            Some(
                ActionState::Completed { .. }
                    | ActionState::Failed { .. }
                    | ActionState::Cancelled { .. }
            )
        );
        match (stepped.from, stepped.event, stepped.outcome) {
            (
                Some(ActionState::Cancelled { .. }),
                ActionEvent::Acknowledged {
                    outcome: CommandOutcome::Completed,
                    ..
                },
                Err(_),
            ) => Err("a late completion after a cancel was refused".to_owned()),
            (
                Some(ActionState::Cancelled { .. }),
                ActionEvent::Acknowledged {
                    outcome: CommandOutcome::Completed,
                    ..
                },
                Ok(_),
            ) => Ok(()),
            (
                Some(ActionState::Queued | ActionState::Delivered { .. }),
                ActionEvent::Cancel { .. },
                Err(_),
            ) => Err(format!(
                "{:?} refused from {:?}",
                stepped.event, stepped.from
            )),
            (Some(ActionState::Acknowledged { .. }), ActionEvent::Cancel { .. }, Ok(_)) => {
                Err("a cancel was accepted after the device acknowledged".to_owned())
            }
            (_, _, Ok(_)) if settled => Err("a settled action accepted an event".to_owned()),
            _ => Ok(()),
        }
    }

    fn terminal(&self, state: Option<&ActionState>) -> bool {
        matches!(
            state,
            Some(
                ActionState::Completed { .. }
                    | ActionState::Failed { .. }
                    | ActionState::Cancelled { .. }
            )
        )
    }
}

#[test]
fn device_action_machine_meets_its_spec() {
    let report = explore(&DeviceActionSpec, Limits::default())
        .unwrap_or_else(|violation| panic!("{violation}"));
    assert!(report.exhausted);
    assert!(report.missing.is_empty(), "{:?}", report.missing);
}

struct AppleCommandSpec;

impl Spec for AppleCommandSpec {
    type Machine = AppleCommand;
    type Key = String;

    fn key(&self, state: Option<&AppleState>) -> String {
        format!("{state:?}")
    }

    fn events(&self, _state: Option<&AppleState>, now: OffsetDateTime) -> Vec<AppleEvent> {
        let at = timestamp(now);
        let complete = |status: &str| AppleEvent::Complete {
            status: status.to_owned(),
            result: None,
            acknowledged: status == "Acknowledged",
            not_now: status == "NotNow",
            at,
        };
        vec![
            AppleEvent::Create,
            AppleEvent::Deliver { at },
            AppleEvent::Cancel,
            complete("Acknowledged"),
            complete("Error"),
            complete("NotNow"),
        ]
    }

    fn label(&self, event: &AppleEvent) -> String {
        format!("{event:?}")
    }

    fn step(&self, stepped: &Stepped<'_, AppleCommand>) -> Result<(), String> {
        match (stepped.from, stepped.event) {
            (
                Some(AppleState::Queued { .. } | AppleState::Delivered { .. }),
                AppleEvent::Deliver { .. } | AppleEvent::Cancel,
            ) if stepped.outcome.is_err() => Err(format!(
                "{:?} refused from {:?}",
                stepped.event, stepped.from
            )),
            (
                Some(AppleState::Done {
                    outcome: Outcome::Cancelled,
                    ..
                }),
                AppleEvent::Complete {
                    acknowledged: true, ..
                },
            ) if stepped.outcome.is_err() => {
                Err("a late acknowledgement after a cancel was refused".to_owned())
            }
            (
                Some(AppleState::Done {
                    outcome: Outcome::Cancelled,
                    ..
                }),
                AppleEvent::Complete {
                    acknowledged: false,
                    ..
                },
            ) if stepped.outcome.is_ok() => {
                Err("a late error restored a cancelled command".to_owned())
            }
            _ => Ok(()),
        }
    }

    fn invariant(&self, state: Option<&AppleState>) -> Result<(), String> {
        match state {
            Some(AppleState::Done { outcome, .. }) => {
                let (acknowledged, status) = match outcome {
                    Outcome::Acknowledged { status, .. } => (true, status),
                    Outcome::Failed { status, .. } => (false, status),
                    Outcome::Cancelled => return Ok(()),
                };
                if acknowledged == (status == "Acknowledged") {
                    Ok(())
                } else {
                    Err(format!("the outcome {outcome:?} does not match its status"))
                }
            }
            _ => Ok(()),
        }
    }

    fn terminal(&self, state: Option<&AppleState>) -> bool {
        matches!(state, None | Some(AppleState::Done { .. }))
    }
}

#[test]
fn apple_command_machine_meets_its_spec() {
    let report = explore(&AppleCommandSpec, Limits::default())
        .unwrap_or_else(|violation| panic!("{violation}"));
    assert!(report.exhausted);
    assert!(report.missing.is_empty(), "{:?}", report.missing);
}
