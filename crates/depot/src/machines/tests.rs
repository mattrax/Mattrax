use mttx_domain::{SystemEntropy, Timestamp};
use mttx_machine::{Coverage, Cx, drive, run};

use super::device::{Event as DeviceEvent, Lifecycle, State as DeviceState};
use super::device_action::{DeviceAction, Event as ActionEvent, State as ActionState};
use super::tenant::{
    Error as TenantError, Event as TenantEvent, RESTORE_WINDOW_DAYS, Tenant, TenantState,
};
use super::{DomainEntropy, machine_now};
use crate::lifecycle::CommandState;
use android_dm_protocol::CommandOutcome;

fn at(seconds: i64) -> Timestamp {
    Timestamp::from_unix_timestamp(1_800_000_000 + seconds).expect("valid timestamp")
}

static SYSTEM_ENTROPY: SystemEntropy = SystemEntropy;

fn cx(now: Timestamp) -> MachineCx<'static> {
    MachineCx {
        entropy: DomainEntropy(&SYSTEM_ENTROPY),
        now: machine_now(now),
    }
}

struct MachineCx<'a> {
    entropy: DomainEntropy<'a>,
    now: time::OffsetDateTime,
}

impl<'a> MachineCx<'a> {
    fn as_cx(&self) -> Cx<'_> {
        Cx {
            now: self.now,
            entropy: &self.entropy,
        }
    }
}

#[test]
fn tenant_transitions_cover_every_table_row() {
    const DAY: i64 = 86_400;
    let mut coverage = Coverage::new::<Tenant>();
    let mut state = Some(TenantState::Active);
    for (event, seconds) in [
        (TenantEvent::Delete, 0),
        (TenantEvent::Delete, 0),
        (TenantEvent::Restore, 0),
        (TenantEvent::Delete, 0),
        (TenantEvent::BeginPurge, 0),
        (TenantEvent::BeginPurge, 31 * DAY),
        (TenantEvent::BeginPurge, 31 * DAY),
        (TenantEvent::FinishPurge, 31 * DAY),
    ] {
        let cx = cx(at(seconds));
        if let Ok(transition) = run::<Tenant>(state.as_ref(), event, &cx.as_cx()) {
            coverage.record(&transition).expect("row");
            state = transition.to().cloned();
        }
    }
    assert_eq!(coverage.missing(), Vec::new());
    assert_eq!(state, None);
}

#[tear_pbt::test]
fn tenant_restore_never_succeeds_once_a_purge_has_begun(deleted: i32, now: i32) {
    let state = TenantState::Purging {
        at: at(i64::from(deleted)),
    };
    let refused = run::<Tenant>(
        Some(&state),
        TenantEvent::Restore,
        &cx(at(i64::from(now))).as_cx(),
    );
    assert_eq!(refused.err(), Some(TenantError::Expired));
}

#[tear_pbt::test]
fn tenant_purge_begins_exactly_once_the_restore_window_has_passed(deleted: i32, now: i32) {
    let state = TenantState::Deleted {
        at: at(i64::from(deleted)),
    };
    let begun = run::<Tenant>(
        Some(&state),
        TenantEvent::BeginPurge,
        &cx(at(i64::from(now))).as_cx(),
    );
    let window = i64::from(deleted) + RESTORE_WINDOW_DAYS * 86_400;
    assert_eq!(begun.is_ok(), i64::from(now) >= window);
}

#[test]
fn device_action_transitions_cover_every_table_row() {
    let cx = cx(at(0));
    let scripts: Vec<Vec<ActionEvent>> = vec![
        vec![ActionEvent::Create, ActionEvent::Cancel { at: at(1) }],
        vec![
            ActionEvent::Create,
            ActionEvent::Delivered { at: at(1) },
            ActionEvent::Delivered { at: at(2) },
            ActionEvent::Cancel { at: at(3) },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Delivered { at: at(1) },
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Received,
                detail: None,
                at: at(2),
            },
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Completed,
                detail: None,
                at: at(3),
            },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Received,
                detail: None,
                at: at(1),
            },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Completed,
                detail: None,
                at: at(1),
            },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Failed,
                detail: Some("boom".to_owned()),
                at: at(1),
            },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Failed {
                code: "no push token".to_owned(),
                at: at(1),
            },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Delivered { at: at(1) },
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Completed,
                detail: None,
                at: at(2),
            },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Delivered { at: at(1) },
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Unsupported,
                detail: None,
                at: at(2),
            },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Delivered { at: at(1) },
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Received,
                detail: None,
                at: at(2),
            },
            ActionEvent::Failed {
                code: "too late".to_owned(),
                at: at(3),
            },
        ],
        vec![ActionEvent::Create, ActionEvent::CheckedIn { at: at(1) }],
        vec![
            ActionEvent::Create,
            ActionEvent::Delivered { at: at(1) },
            ActionEvent::CheckedIn { at: at(2) },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Received,
                detail: None,
                at: at(1),
            },
            ActionEvent::CheckedIn { at: at(2) },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Delivered { at: at(1) },
            ActionEvent::Failed {
                code: "failed".to_owned(),
                at: at(2),
            },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Received,
                detail: None,
                at: at(1),
            },
            ActionEvent::Failed {
                code: "failed".to_owned(),
                at: at(2),
            },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Received,
                detail: None,
                at: at(1),
            },
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Failed,
                detail: Some("failed".to_owned()),
                at: at(2),
            },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Delivered { at: at(1) },
            ActionEvent::NotNow { at: at(2) },
            ActionEvent::Delivered { at: at(3) },
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Completed,
                detail: None,
                at: at(4),
            },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Delivered { at: at(1) },
            ActionEvent::NotNow { at: at(2) },
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Received,
                detail: None,
                at: at(3),
            },
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Completed,
                detail: None,
                at: at(4),
            },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Delivered { at: at(1) },
            ActionEvent::NotNow { at: at(2) },
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Failed,
                detail: Some("failed".to_owned()),
                at: at(3),
            },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Delivered { at: at(1) },
            ActionEvent::NotNow { at: at(2) },
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Completed,
                detail: None,
                at: at(3),
            },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Delivered { at: at(1) },
            ActionEvent::NotNow { at: at(2) },
            ActionEvent::Failed {
                code: "failed".to_owned(),
                at: at(3),
            },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Delivered { at: at(1) },
            ActionEvent::NotNow { at: at(2) },
            ActionEvent::CheckedIn { at: at(3) },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Delivered { at: at(1) },
            ActionEvent::NotNow { at: at(2) },
            ActionEvent::Cancel { at: at(3) },
        ],
        vec![
            ActionEvent::Create,
            ActionEvent::Cancel { at: at(1) },
            ActionEvent::Acknowledged {
                outcome: CommandOutcome::Completed,
                detail: None,
                at: at(2),
            },
        ],
    ];
    let mut coverage = Coverage::new::<DeviceAction>();
    for script in scripts {
        drive::<DeviceAction>(script, &cx.as_cx(), &mut coverage, |_| {})
            .expect("every accepted transition is a row");
    }
    assert_eq!(coverage.missing(), Vec::new());
}

#[test]
fn device_action_terminal_states_refuse_moves() {
    let cx = cx(at(0));
    let completed = run::<DeviceAction>(None, ActionEvent::Create, &cx.as_cx())
        .and_then(|t| {
            run::<DeviceAction>(
                t.to(),
                ActionEvent::Acknowledged {
                    outcome: CommandOutcome::Completed,
                    detail: None,
                    at: at(1),
                },
                &cx.as_cx(),
            )
        })
        .expect("completed");
    let state = completed.to().cloned();
    assert_eq!(
        state.as_ref().map(ActionState::status),
        Some(CommandState::Completed)
    );
    for event in [
        ActionEvent::Cancel { at: at(2) },
        ActionEvent::CheckedIn { at: at(2) },
        ActionEvent::Failed {
            code: "late".to_owned(),
            at: at(2),
        },
    ] {
        assert!(run::<DeviceAction>(state.as_ref(), event, &cx.as_cx()).is_err());
    }
}

#[test]
fn device_transitions_cover_the_table() {
    let cx = cx(at(0));
    let scripts: Vec<Vec<DeviceEvent>> = vec![
        vec![DeviceEvent::EnrollAndroid],
        vec![DeviceEvent::AuthenticateApple],
        vec![
            DeviceEvent::AuthenticateApple,
            DeviceEvent::AuthenticateApple,
        ],
        vec![
            DeviceEvent::AuthenticateApple,
            DeviceEvent::TokenUpdate,
            DeviceEvent::AuthenticateApple,
        ],
        vec![
            DeviceEvent::AuthenticateApple,
            DeviceEvent::StartUnenroll,
            DeviceEvent::AuthenticateApple,
        ],
        vec![
            DeviceEvent::AuthenticateApple,
            DeviceEvent::UnenrollCompleted,
            DeviceEvent::AuthenticateApple,
        ],
        vec![
            DeviceEvent::AuthenticateApple,
            DeviceEvent::Revoke,
            DeviceEvent::AuthenticateApple,
        ],
        vec![DeviceEvent::AuthenticateApple, DeviceEvent::TokenUpdate],
        vec![
            DeviceEvent::AuthenticateApple,
            DeviceEvent::TokenUpdate,
            DeviceEvent::TokenUpdate,
        ],
        vec![
            DeviceEvent::AuthenticateApple,
            DeviceEvent::StartUnenroll,
            DeviceEvent::TokenUpdate,
        ],
        vec![DeviceEvent::AuthenticateApple, DeviceEvent::StartUnenroll],
        vec![DeviceEvent::EnrollAndroid, DeviceEvent::StartUnenroll],
        vec![
            DeviceEvent::EnrollAndroid,
            DeviceEvent::StartUnenroll,
            DeviceEvent::StartUnenroll,
        ],
        vec![
            DeviceEvent::EnrollAndroid,
            DeviceEvent::StartUnenroll,
            DeviceEvent::UnenrollReverted,
        ],
        vec![
            DeviceEvent::AuthenticateApple,
            DeviceEvent::StartUnenroll,
            DeviceEvent::UnenrollReverted,
        ],
        vec![DeviceEvent::AuthenticateApple, DeviceEvent::MarkEnrolled],
        vec![DeviceEvent::EnrollAndroid, DeviceEvent::MarkEnrolled],
        vec![
            DeviceEvent::EnrollAndroid,
            DeviceEvent::StartUnenroll,
            DeviceEvent::MarkEnrolled,
        ],
        vec![
            DeviceEvent::AuthenticateApple,
            DeviceEvent::UnenrollCompleted,
        ],
        vec![DeviceEvent::EnrollAndroid, DeviceEvent::UnenrollCompleted],
        vec![
            DeviceEvent::EnrollAndroid,
            DeviceEvent::StartUnenroll,
            DeviceEvent::UnenrollCompleted,
        ],
        vec![
            DeviceEvent::EnrollAndroid,
            DeviceEvent::StartUnenroll,
            DeviceEvent::UnenrollUnconfirmed,
            DeviceEvent::UnenrollCompleted,
        ],
        vec![
            DeviceEvent::EnrollAndroid,
            DeviceEvent::UnenrollCompleted,
            DeviceEvent::UnenrollCompleted,
        ],
        vec![DeviceEvent::AuthenticateApple, DeviceEvent::Checkout],
        vec![
            DeviceEvent::AuthenticateApple,
            DeviceEvent::TokenUpdate,
            DeviceEvent::Checkout,
        ],
        vec![
            DeviceEvent::AuthenticateApple,
            DeviceEvent::StartUnenroll,
            DeviceEvent::Checkout,
        ],
        vec![
            DeviceEvent::AuthenticateApple,
            DeviceEvent::Checkout,
            DeviceEvent::Checkout,
        ],
        vec![
            DeviceEvent::EnrollAndroid,
            DeviceEvent::StartUnenroll,
            DeviceEvent::UnenrollUnconfirmed,
        ],
        vec![DeviceEvent::AuthenticateApple, DeviceEvent::Revoke],
        vec![DeviceEvent::EnrollAndroid, DeviceEvent::Revoke],
        vec![
            DeviceEvent::EnrollAndroid,
            DeviceEvent::StartUnenroll,
            DeviceEvent::Revoke,
        ],
        vec![
            DeviceEvent::EnrollAndroid,
            DeviceEvent::StartUnenroll,
            DeviceEvent::UnenrollUnconfirmed,
            DeviceEvent::Revoke,
        ],
        vec![
            DeviceEvent::EnrollAndroid,
            DeviceEvent::Revoke,
            DeviceEvent::Revoke,
        ],
    ];
    let mut coverage = Coverage::new::<Lifecycle>();
    for script in scripts {
        drive::<Lifecycle>(script, &cx.as_cx(), &mut coverage, |_| {}).expect("row");
    }
    assert_eq!(coverage.missing(), Vec::new());
}

fn reached(events: &[DeviceEvent]) -> Option<DeviceState> {
    let cx = cx(at(0));
    let mut state = None;
    for event in events {
        state = run::<Lifecycle>(state.as_ref(), *event, &cx.as_cx())
            .expect("allowed")
            .to()
            .copied();
    }
    state
}

#[test]
fn a_reverted_unenroll_returns_to_the_state_it_began_in() {
    assert_eq!(
        reached(&[
            DeviceEvent::AuthenticateApple,
            DeviceEvent::StartUnenroll,
            DeviceEvent::UnenrollReverted,
        ]),
        Some(DeviceState::Enrolling)
    );
    assert_eq!(
        reached(&[
            DeviceEvent::EnrollAndroid,
            DeviceEvent::StartUnenroll,
            DeviceEvent::UnenrollReverted,
        ]),
        Some(DeviceState::Enrolled)
    );
}

#[test]
fn a_token_during_an_unenroll_makes_a_revert_return_to_enrolled() {
    assert_eq!(
        reached(&[
            DeviceEvent::AuthenticateApple,
            DeviceEvent::StartUnenroll,
            DeviceEvent::TokenUpdate,
            DeviceEvent::UnenrollReverted,
        ]),
        Some(DeviceState::Enrolled)
    );
}

#[test]
fn migration_check_lists_match_stored_states() {
    use std::collections::BTreeSet;
    let sqlite = include_str!("../../migrations/sqlite/0001_init.sql");
    let mysql = include_str!("../../migrations/mysql/0001_init.sql");
    for migration in [sqlite, mysql] {
        let mut lists = Vec::new();
        let mut rest = migration;
        while let Some(index) = rest.find("state IN (") {
            rest = &rest[index + "state IN (".len()..];
            if let Some(end) = rest.find(')') {
                let list: BTreeSet<String> = rest[..end]
                    .split(',')
                    .map(|value| value.trim().trim_matches(char::from(39)).to_owned())
                    .collect();
                lists.push(list);
                rest = &rest[end..];
            }
        }
        let expected = [crate::DeviceState::STORED, CommandState::STORED];
        for values in expected {
            let values: BTreeSet<String> = values.iter().map(|value| (*value).to_owned()).collect();
            assert!(
                lists.contains(&values),
                "missing CHECK list {values:?} in {lists:?}"
            );
        }
    }
}
