use android_dm_protocol::CommandOutcome;
use jiff::{SignedDuration, Timestamp as JiffTimestamp};
use mttx_domain::Timestamp;
use mttx_machine::check::{Limits, Spec, Stepped, explore};

use super::device::{EVENTS, Event as DeviceEvent, Lifecycle, State as DeviceState};
use super::device_action::{DeviceAction, Event as ActionEvent, State as ActionState};
use super::tenant::{Event, RESTORE_WINDOW_DAYS, Tenant, TenantState};
use super::{machine_now, timestamp};
use crate::device::Resume;

fn epoch() -> JiffTimestamp {
    JiffTimestamp::from_second(1_800_000_000).expect("valid timestamp")
}

fn shift(time: JiffTimestamp, seconds: i64) -> JiffTimestamp {
    time.checked_add(SignedDuration::from_secs(seconds))
        .expect("clock stays in range")
}

fn restore_by(deleted_at: &Timestamp) -> JiffTimestamp {
    machine_now(*deleted_at)
        .checked_add(SignedDuration::from_hours(RESTORE_WINDOW_DAYS * 24))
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

    fn clocks(&self, state: Option<&TenantState>) -> Vec<JiffTimestamp> {
        match state {
            Some(TenantState::Deleted { at } | TenantState::Purging { at }) => {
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

    fn events(&self, _state: Option<&TenantState>, _now: JiffTimestamp) -> Vec<Event> {
        vec![
            Event::Delete,
            Event::Restore,
            Event::BeginPurge,
            Event::FinishPurge,
        ]
    }

    fn label(&self, event: &Event) -> String {
        format!("{event:?}")
    }

    fn step(&self, stepped: &Stepped<'_, Tenant>) -> Result<(), String> {
        let Ok(next) = stepped.outcome else {
            return Ok(());
        };
        let next = next.state.as_ref();
        match (stepped.event, stepped.from) {
            (Event::Delete, None) => Err("a delete created a tenant".to_owned()),
            (Event::Delete, Some(TenantState::Active))
                if !matches!(next, Some(TenantState::Deleted { .. })) =>
            {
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
            (Event::Restore, Some(TenantState::Purging { .. })) => {
                Err("a restore was accepted after a purge began".to_owned())
            }
            (Event::BeginPurge, Some(TenantState::Deleted { at }))
                if stepped.now < restore_by(at) =>
            {
                Err(format!(
                    "purge accepted at {} before the restore window closed at {}",
                    stepped.now,
                    restore_by(at),
                ))
            }
            (Event::FinishPurge, Some(TenantState::Purging { .. })) if next.is_some() => {
                Err("a finished purge left the tenant behind".to_owned())
            }
            (Event::FinishPurge, Some(TenantState::Active | TenantState::Deleted { .. })) => {
                Err("a purge finished without beginning".to_owned())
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

struct DeviceSpec;

impl Spec for DeviceSpec {
    type Machine = Lifecycle;
    type Key = String;

    fn key(&self, state: Option<&DeviceState>) -> String {
        format!("{state:?}")
    }

    fn events(&self, _state: Option<&DeviceState>, _now: JiffTimestamp) -> Vec<DeviceEvent> {
        EVENTS.to_vec()
    }

    fn label(&self, event: &DeviceEvent) -> String {
        format!("{event:?}")
    }

    fn step(&self, stepped: &Stepped<'_, Lifecycle>) -> Result<(), String> {
        match (stepped.from, stepped.event, stepped.outcome) {
            (
                Some(DeviceState::Unenrolling {
                    resume: Resume::Enrolling,
                }),
                DeviceEvent::TokenUpdate,
                Ok(next),
            ) if next.state
                == Some(DeviceState::Unenrolling {
                    resume: Resume::Enrolling,
                }) =>
            {
                Err("a token arrived during an unenroll that would revert to Enrolling".to_owned())
            }
            _ => Ok(()),
        }
    }

    fn terminal(&self, state: Option<&DeviceState>) -> bool {
        matches!(state, Some(DeviceState::Unenrolled | DeviceState::Revoked))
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
        | ActionState::Deferred { delivered_at: at }
        | ActionState::Acknowledged { at, .. }
        | ActionState::Completed { at, .. }
        | ActionState::Failed { at, .. }
        | ActionState::Cancelled { at, .. } => Some(*at),
    }
}

struct DeviceActionSpec;

impl Spec for DeviceActionSpec {
    type Machine = DeviceAction;
    type Key = String;

    fn key(&self, state: Option<&ActionState>) -> String {
        let Some(state) = state else {
            return "absent".to_owned();
        };
        let Some(base) = latest(state) else {
            return "queued".to_owned();
        };
        let behind = |at: &Timestamp| (machine_now(base) - machine_now(*at)).as_secs();
        match state {
            ActionState::Queued => "queued".to_owned(),
            ActionState::Delivered { .. } => "delivered".to_owned(),
            ActionState::Deferred { delivered_at } => format!("deferred {}", behind(delivered_at)),
            ActionState::Acknowledged { delivered_at, at } => format!(
                "acknowledged {:?} {}",
                delivered_at.as_ref().map(behind),
                behind(at)
            ),
            ActionState::Completed {
                delivered_at,
                acknowledged_at,
                at,
            } => format!(
                "completed {:?} {:?} {}",
                delivered_at.as_ref().map(behind),
                acknowledged_at.as_ref().map(behind),
                behind(at)
            ),
            ActionState::Failed { code, at } => format!("failed {code:?} {}", behind(at)),
            ActionState::Cancelled { at, .. } => format!("cancelled {}", behind(at)),
        }
    }

    fn clocks(&self, state: Option<&ActionState>) -> Vec<JiffTimestamp> {
        let base = state.and_then(latest).map_or_else(epoch, machine_now);
        vec![base, shift(base, 1)]
    }

    fn events(&self, _state: Option<&ActionState>, now: JiffTimestamp) -> Vec<ActionEvent> {
        let at = timestamp(now);
        vec![
            ActionEvent::Create,
            ActionEvent::Delivered { at },
            ActionEvent::NotNow { at },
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
                acknowledged_at: None,
                ..
            }) => Err("a completion was never acknowledged".to_owned()),
            Some(ActionState::Completed {
                delivered_at,
                acknowledged_at: Some(acknowledged),
                at,
            }) => {
                let delivered_ok = delivered_at.is_none_or(|delivered| delivered <= *acknowledged);
                let acknowledged_ok = *acknowledged <= *at;
                if delivered_ok && acknowledged_ok {
                    Ok(())
                } else {
                    Err(format!(
                        "a completion is out of order: delivered {delivered_at:?}, acknowledged {acknowledged}, completed {at}"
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
                Some(
                    ActionState::Queued
                    | ActionState::Delivered { .. }
                    | ActionState::Deferred { .. },
                ),
                ActionEvent::Cancel { .. },
                Err(_),
            ) => Err(format!(
                "{:?} refused from {:?}",
                stepped.event, stepped.from
            )),
            (
                Some(
                    ActionState::Queued
                    | ActionState::Delivered { .. }
                    | ActionState::Deferred { .. },
                ),
                ActionEvent::Delivered { .. },
                Err(_),
            ) => Err(format!("a delivery was refused from {:?}", stepped.from)),
            (Some(ActionState::Acknowledged { .. }), ActionEvent::Cancel { .. }, Ok(_)) => {
                Err("a cancel was accepted after the device acknowledged".to_owned())
            }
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
            (Some(ActionState::Cancelled { .. }), ActionEvent::Acknowledged { .. }, Ok(_)) => Err(
                "a late acknowledgement that is not a completion was accepted after a cancel"
                    .to_owned(),
            ),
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
