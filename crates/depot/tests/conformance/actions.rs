use super::*;
use mttx_authz::{DevicesManage, DevicesRead, Grant, On};
use mttx_depot::{AppleCommandReport, AppleStatus, DeviceActionRecord, DeviceActionRequest};
use mttx_domain::DeviceActionType;
use mttx_domain::audit::{
    AuditActor, AuditData, AuditEvent, AuditFilter, AuditKind, CheckinMessage, Credential, Outcome,
};

/// A read grant for the tenant, for admin reads that take the tenant rather than a device.
pub(crate) fn tenant_read(tenant: &TenantId) -> Grant<DevicesRead> {
    grant_as::<DevicesRead>(tenant, &actor_for(email("device-reader")))
}

/// A read grant bound to one device of the tenant, for admin reads of its actions.
pub(crate) async fn bound_read(
    depot: &Depot,
    tenant: &TenantId,
    device: &DeviceId,
) -> Grant<DevicesRead, On<Device, Tenant>> {
    some(
        ok(depot.device_bind(&tenant_read(tenant), device).await),
        "bound device",
    )
}

/// A manage grant bound to one device of the tenant, for admin writes to it.
pub(crate) async fn bound_manage(
    depot: &Depot,
    tenant: &TenantId,
    device: &DeviceId,
) -> Grant<DevicesManage, On<Device, Tenant>> {
    let grant = grant_as::<DevicesManage>(tenant, &actor_for(email("device-manager")));
    some(ok(depot.device_bind(&grant, device).await), "bound device")
}

pub(crate) fn admin_request(
    id: &str,
    action: DeviceActionType,
    requested_at: Timestamp,
) -> DeviceActionRequest {
    DeviceActionRequest {
        id: CommandId::from_label(id),
        action,
        parameters: "{}".to_owned(),
        encrypted_secret: None,
        requested_at,
    }
}

/// The events of administrator device mutations: action requests and cancels, and deletes.
pub(crate) fn admin_device_events(events: Vec<AuditEvent>) -> Vec<AuditEvent> {
    events
        .into_iter()
        .filter(|event| {
            matches!(
                event.data.kind(),
                AuditKind::DeviceActionCreated
                    | AuditKind::DeviceActionCancelled
                    | AuditKind::DeviceDeleted
            )
        })
        .collect()
}

pub(crate) async fn apple_search(depot: &Depot, tenant: &TenantId, search: &str) -> Vec<String> {
    ok(depot
        .device_list_all(
            tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Apple),
                mode: None,
                state: None,
                search: Some(search.to_owned()),
                limit: 100,
                cursor: None,
            },
        )
        .await)
    .items
    .iter()
    .map(|device| stored_device_id(device).to_string())
    .collect()
}

/// The report of an Apple check-in that polls for the next command: `NotNow` skips deferred commands.
pub(crate) fn poll_report(status: AppleStatus) -> AppleCommandReport {
    AppleCommandReport {
        checkin: CheckinMessage::AppleIdle,
        facts: None,
        command: None,
        status,
        result: None,
        errors: Vec::new(),
    }
}

/// Reports the Apple check-in that answers `command`. Returns the command as it now reads when
/// the report changed it, and `None` when the report left it as it was.
pub(crate) async fn answer_apple_command(
    depot: &Depot,
    tenant: &TenantId,
    device: &Device,
    command: &CommandId,
    status: AppleStatus,
    result: Option<String>,
    now: Timestamp,
) -> Option<DeviceActionRecord> {
    let before = ok(depot
        .device_action_get(&bound_read(depot, tenant, &device.id).await, command)
        .await);
    ok(depot
        .apple_command_report(
            &device_grant(tenant, device),
            command_report(command, status, result),
            now,
        )
        .await);
    let after = ok(depot
        .device_action_get(&bound_read(depot, tenant, &device.id).await, command)
        .await);
    (after != before).then_some(after).flatten()
}

/// The report of an Apple check-in that answers `command`.
pub(crate) fn command_report(
    command: &CommandId,
    status: AppleStatus,
    result: Option<String>,
) -> AppleCommandReport {
    AppleCommandReport {
        checkin: CheckinMessage::AppleOther {
            message_type: "CommandResults".to_owned(),
        },
        facts: None,
        command: Some(command.clone()),
        status,
        result,
        errors: Vec::new(),
    }
}

pub(crate) async fn request_action(
    depot: &Depot,
    tenant: &TenantId,
    device: &DeviceId,
    id: &str,
    action: &str,
    requested_at: Timestamp,
    actor: &Actor,
) -> Result<DeviceActionCreateOutcome, mttx_depot::Error> {
    let action = match action {
        "sync" => DeviceActionType::Sync,
        "wipe" => DeviceActionType::Wipe,
        "lock" => DeviceActionType::Lock {
            message: None,
            phone_number: None,
        },
        "unenroll" => DeviceActionType::Unenroll,
        "restart" => DeviceActionType::Restart,
        other => panic!("unknown action {other}"),
    };
    let grant = grant_as::<DevicesManage>(tenant, actor);
    let bound = some(ok(depot.device_bind(&grant, device).await), "bound device");
    depot
        .device_action_request(&bound, admin_request(id, action, requested_at))
        .await
}

pub(crate) async fn test_device_actions(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Device Actions").await;
    let actor = actor_for(email("actions-actor"));
    let device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let device_id = device.id.clone();
    let now = test_now();

    assert!(
        ok(depot
            .device_bind(
                &grant_as::<DevicesManage>(&tenant, &actor),
                &DeviceId::generate(&SystemClock, &SystemEntropy),
            )
            .await)
        .is_none()
    );
    let before_wake = wake_seq(&device_wake(depot, &tenant, &device.id).await);
    let wipe = expect!(request_action(depot, &tenant, &device_id, "act-wipe-1", "wipe", now, &actor), DeviceActionCreateOutcome::Created(record) => record);
    assert_eq!(wipe.id, CommandId::from_label("act-wipe-1"));
    assert_eq!(wipe.tenant_id, tenant);
    assert_eq!(wipe.device_id, device_id);
    assert_eq!(
        wipe.action_type,
        CommandKind::Action(DeviceActionKind::Wipe)
    );
    assert_eq!(wipe.requested_at, now);
    assert_eq!(wipe.requested_by, Some(actor.clone()));
    assert_eq!(wipe.delivered_at, None);
    assert_eq!(wipe.acknowledged_at, None);
    assert_eq!(wipe.completed_at, None);
    assert_eq!(wipe.cancelled_at, None);
    assert_eq!(wipe.failed_at, None);
    assert_eq!(wipe.error, None);
    assert_eq!(
        ok(depot
            .device_action_get(
                &bound_read(depot, &tenant, &device_id).await,
                &CommandId::from_label("act-wipe-1")
            )
            .await),
        Some(wipe.clone())
    );
    assert_eq!(
        ok(depot
            .device_action_list(&bound_read(depot, &tenant, &device_id).await)
            .await),
        vec![wipe.clone()]
    );
    let wake = device_wake(depot, &tenant, &device.id).await;
    assert_eq!(wake_seq(&wake), before_wake + 1);
    assert!(matches!(
        wake,
        DeviceWake::Woken {
            reason: WakeReason::CommandQueued,
            ..
        }
    ));

    expect!(request_action(depot, &tenant, &device_id, "act-wipe-duplicate", "wipe", now.add_seconds(1), &actor), DeviceActionCreateOutcome::AlreadyPending(record) => {
        assert_eq!(record.id, CommandId::from_label("act-wipe-1"));
    });
    let _lock = expect!(request_action(depot, &tenant, &device_id, "act-lock-1", "lock", now, &actor), DeviceActionCreateOutcome::Created(record) => record);

    let cancel_now = now.add_seconds(2);
    let cancelled = expect!(depot
        .device_action_cancel(
&bound_manage(depot, &tenant, &device_id).await, &CommandId::from_label("act-wipe-1"), cancel_now), DeviceActionCancelOutcome::Cancelled(record) => record);
    assert_eq!(cancelled.cancelled_at, Some(cancel_now));
    assert_eq!(
        ok(depot
            .device_action_cancel(
                &bound_manage(depot, &tenant, &device_id).await,
                &CommandId::from_label("act-missing"),
                cancel_now
            )
            .await),
        DeviceActionCancelOutcome::NotFound
    );
    expect!(depot
        .device_action_cancel(
    &bound_manage(depot, &tenant, &device_id).await, &CommandId::from_label("act-wipe-1"), cancel_now), DeviceActionCancelOutcome::InvalidState(record) => {
            assert_eq!(record.cancelled_at, Some(cancel_now));
        });

    let wipe_now = now.add_seconds(3);
    expect!(request_action(depot, &tenant, &device_id, "act-wipe-2", "wipe", wipe_now, &actor), DeviceActionCreateOutcome::Created(_) => {});

    let deliver_now = now.add_seconds(4);
    let delivered = some(
        ok(depot
            .device_sync(
                &protocol_grant(&tenant, &device.id),
                DeviceSyncUpdate {
                    manifest_token: None,
                    status_token: None,
                    statuses: None,
                    facts: DeviceFacts::default(),
                    command_acks: Vec::new(),
                    last_error: None,
                    now: deliver_now,
                },
            )
            .await),
        "deliver actions",
    );
    assert_eq!(delivered.commands.len(), 2);
    assert!(delivered.commands.contains(&Command::Lock {
        id: CommandId::from_label("act-lock-1"),
    }));
    assert!(delivered.commands.contains(&Command::Wipe {
        id: CommandId::from_label("act-wipe-2"),
    }));
    assert_eq!(delivered.device.state, DeviceState::Enrolled);
    let delivered_action = some(
        ok(depot
            .device_action_get(
                &bound_read(depot, &tenant, &device_id).await,
                &CommandId::from_label("act-wipe-2"),
            )
            .await),
        "delivered action",
    );
    assert_eq!(delivered_action.delivered_at, Some(deliver_now));
    let ack_now = now.add_seconds(5);
    let acknowledged = some(
        ok(depot
            .device_sync(
                &protocol_grant(&tenant, &device.id),
                DeviceSyncUpdate {
                    manifest_token: None,
                    status_token: None,
                    statuses: None,
                    facts: DeviceFacts::default(),
                    command_acks: vec![CommandAck {
                        id: CommandId::from_label("act-wipe-2"),
                        outcome: CommandOutcome::Received,
                        detail: None,
                    }],
                    last_error: None,
                    now: ack_now,
                },
            )
            .await),
        "acknowledge action",
    );
    assert_eq!(acknowledged.device.state, DeviceState::Unenrolling);
    let acked_action = some(
        ok(depot
            .device_action_get(
                &bound_read(depot, &tenant, &device_id).await,
                &CommandId::from_label("act-wipe-2"),
            )
            .await),
        "acknowledged action",
    );
    assert_eq!(acked_action.acknowledged_at, Some(ack_now));
    expect!(depot
        .device_action_cancel(
&bound_manage(depot, &tenant, &device_id).await,
            &CommandId::from_label("act-wipe-2"),
            ack_now.add_seconds(1),
        ), DeviceActionCancelOutcome::InvalidState(_) => {});

    let complete_now = now.add_seconds(6);
    let completed = some(
        ok(depot
            .device_sync(
                &protocol_grant(&tenant, &device.id),
                DeviceSyncUpdate {
                    manifest_token: None,
                    status_token: None,
                    statuses: None,
                    facts: DeviceFacts::default(),
                    command_acks: vec![
                        CommandAck {
                            id: CommandId::from_label("act-wipe-2"),
                            outcome: CommandOutcome::Completed,
                            detail: Some("done".to_owned()),
                        },
                        CommandAck {
                            id: CommandId::from_label("act-lock-1"),
                            outcome: CommandOutcome::Completed,
                            detail: None,
                        },
                    ],
                    last_error: None,
                    now: complete_now,
                },
            )
            .await),
        "complete actions",
    );
    assert_eq!(completed.device.state, DeviceState::Unenrolled);
    let completed_action = some(
        ok(depot
            .device_action_get(
                &bound_read(depot, &tenant, &device_id).await,
                &CommandId::from_label("act-wipe-2"),
            )
            .await),
        "completed action",
    );
    assert_eq!(completed_action.completed_at, Some(complete_now));
    let lock_action = some(
        ok(depot
            .device_action_get(
                &bound_read(depot, &tenant, &device_id).await,
                &CommandId::from_label("act-lock-1"),
            )
            .await),
        "completed lock",
    );
    assert_eq!(lock_action.completed_at, Some(complete_now));
    assert_eq!(
        ok(depot
            .device_action_list(&bound_read(depot, &tenant, &device_id).await)
            .await)
        .len(),
        3
    );
    boxed(depot, |depot| {
        test_failed_and_unsupported_actions(depot, &tenant, &actor)
    })
    .await;
    boxed(depot, |depot| test_sync_actions(depot, &tenant, &actor)).await;
    boxed(depot, |depot| {
        test_user_unenroll_action(depot, &tenant, &actor)
    })
    .await;
    boxed(depot, |depot| {
        test_unconfirmed_unenroll(depot, &tenant, &actor)
    })
    .await;
    boxed(depot, |depot| test_apple_actions(depot, &tenant, &actor)).await;
}

async fn test_failed_and_unsupported_actions(depot: &Depot, tenant: &TenantId, actor: &Actor) {
    let failed_device = create_enrolled_device(depot, tenant, ManagementMode::WorkProfile).await;
    let failed_device_id = failed_device.id.clone();
    let failed_now = test_now();
    assert!(matches!(
        ok(request_action(
            depot,
            tenant,
            &failed_device_id,
            "act-fail-1",
            "unenroll",
            failed_now,
            actor
        )
        .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let delivered = some(
        ok(depot
            .device_sync(
                &protocol_grant(tenant, &failed_device.id),
                DeviceSyncUpdate {
                    manifest_token: None,
                    status_token: None,
                    statuses: None,
                    facts: DeviceFacts::default(),
                    command_acks: Vec::new(),
                    last_error: None,
                    now: failed_now.add_seconds(1),
                },
            )
            .await),
        "deliver failed action",
    );
    assert_eq!(
        delivered.commands,
        vec![Command::Unenroll {
            id: CommandId::from_label("act-fail-1"),
        }]
    );
    ok(depot
        .device_sync(
            &protocol_grant(tenant, &failed_device.id),
            DeviceSyncUpdate {
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: vec![CommandAck {
                    id: CommandId::from_label("act-fail-1"),
                    outcome: CommandOutcome::Failed,
                    detail: Some("boom".to_owned()),
                }],
                last_error: None,
                now: failed_now.add_seconds(2),
            },
        )
        .await);
    let failed_action = some(
        ok(depot
            .device_action_get(
                &bound_read(depot, tenant, &failed_device_id).await,
                &CommandId::from_label("act-fail-1"),
            )
            .await),
        "failed action",
    );
    assert_eq!(failed_action.failed_at, Some(failed_now.add_seconds(2)));
    assert_eq!(failed_action.error, Some("boom".to_owned()));
    assert!(matches!(
        ok(request_action(
            depot,
            tenant,
            &failed_device_id,
            "act-fail-2",
            "unenroll",
            failed_now.add_seconds(3),
            actor
        )
        .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .device_sync(
            &protocol_grant(tenant, &failed_device.id),
            DeviceSyncUpdate {
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: Vec::new(),
                last_error: None,
                now: failed_now.add_seconds(4),
            },
        )
        .await);
    ok(depot
        .device_sync(
            &protocol_grant(tenant, &failed_device.id),
            DeviceSyncUpdate {
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: vec![CommandAck {
                    id: CommandId::from_label("act-fail-2"),
                    outcome: CommandOutcome::Unsupported,
                    detail: None,
                }],
                last_error: None,
                now: failed_now.add_seconds(5),
            },
        )
        .await);
    let unsupported_action = some(
        ok(depot
            .device_action_get(
                &bound_read(depot, tenant, &failed_device_id).await,
                &CommandId::from_label("act-fail-2"),
            )
            .await),
        "unsupported action",
    );
    assert_eq!(
        unsupported_action.failed_at,
        Some(failed_now.add_seconds(5))
    );
    assert_eq!(unsupported_action.error, Some("unsupported".to_owned()));
}

async fn test_sync_actions(depot: &Depot, tenant: &TenantId, actor: &Actor) {
    let sync_device = create_enrolled_device(depot, tenant, ManagementMode::WorkProfile).await;
    let sync_device_id = sync_device.id.clone();
    let sync_now = test_now();
    assert!(matches!(
        ok(request_action(
            depot,
            tenant,
            &sync_device_id,
            "act-sync-1",
            "sync",
            sync_now,
            actor
        )
        .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let delivered = some(
        ok(depot
            .device_sync(
                &protocol_grant(tenant, &sync_device.id),
                DeviceSyncUpdate {
                    manifest_token: None,
                    status_token: None,
                    statuses: None,
                    facts: DeviceFacts::default(),
                    command_acks: Vec::new(),
                    last_error: None,
                    now: sync_now.add_seconds(1),
                },
            )
            .await),
        "sync outcome",
    );
    assert_eq!(
        delivered.commands,
        vec![Command::Sync {
            id: CommandId::from_label("act-sync-1"),
        }]
    );
    let sync_action = some(
        ok(depot
            .device_action_get(
                &bound_read(depot, tenant, &sync_device_id).await,
                &CommandId::from_label("act-sync-1"),
            )
            .await),
        "sync action",
    );
    assert_eq!(sync_action.delivered_at, Some(sync_now.add_seconds(1)));
    assert_eq!(sync_action.completed_at, None);
    ok(depot
        .device_sync(
            &protocol_grant(tenant, &sync_device.id),
            DeviceSyncUpdate {
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: vec![CommandAck {
                    id: CommandId::from_label("act-sync-1"),
                    outcome: CommandOutcome::Completed,
                    detail: None,
                }],
                last_error: None,
                now: sync_now.add_seconds(2),
            },
        )
        .await);
    let sync_action = some(
        ok(depot
            .device_action_get(
                &bound_read(depot, tenant, &sync_device_id).await,
                &CommandId::from_label("act-sync-1"),
            )
            .await),
        "sync action",
    );
    assert_eq!(sync_action.completed_at, Some(sync_now.add_seconds(2)));
    assert_eq!(sync_action.acknowledged_at, Some(sync_now.add_seconds(2)));

    assert!(matches!(
        ok(request_action(
            depot,
            tenant,
            &sync_device_id,
            "act-sync-2",
            "sync",
            sync_now.add_seconds(2),
            actor
        )
        .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let completed_pending = ok(depot
        .device_action_complete_pending(
            &device_grant(tenant, &sync_device),
            CommandKind::Action(DeviceActionKind::Sync),
            sync_now.add_seconds(3),
        )
        .await);
    assert_eq!(completed_pending.len(), 1);
    assert_eq!(completed_pending[0].id, CommandId::from_label("act-sync-2"));
    assert_eq!(
        completed_pending[0].completed_at,
        Some(sync_now.add_seconds(3))
    );

    for (id, at) in [("act-sync-3", 4), ("act-sync-4", 6)] {
        assert!(matches!(
            ok(request_action(
                depot,
                tenant,
                &sync_device_id,
                id,
                "sync",
                sync_now.add_seconds(at),
                actor
            )
            .await),
            DeviceActionCreateOutcome::Created(_)
        ));
        if id == "act-sync-3" {
            let marked = some(
                ok(depot
                    .device_action_mark_delivered(
                        tenant,
                        &sync_device_id,
                        &CommandId::from_label(id),
                        sync_now.add_seconds(5),
                    )
                    .await),
                "delivered sync action",
            );
            assert_eq!(marked.delivered_at, Some(sync_now.add_seconds(5)));
            assert_eq!(marked.completed_at, None);
            ok(depot
                .device_action_complete_pending(
                    &device_grant(tenant, &sync_device),
                    CommandKind::Action(DeviceActionKind::Sync),
                    sync_now.add_seconds(5),
                )
                .await);
        }
    }
    let failed = some(
        ok(depot
            .device_action_fail(
                tenant,
                &sync_device_id,
                &CommandId::from_label("act-sync-4"),
                "no push token",
                sync_now.add_seconds(7),
            )
            .await),
        "failed sync action",
    );
    assert_eq!(failed.failed_at, Some(sync_now.add_seconds(7)));
    assert_eq!(failed.error.as_deref(), Some("no push token"));
    let unchanged = some(
        ok(depot
            .device_action_fail(
                tenant,
                &sync_device_id,
                &CommandId::from_label("act-sync-3"),
                "too late",
                sync_now.add_seconds(8),
            )
            .await),
        "completed sync action",
    );
    assert_eq!(unchanged.failed_at, None);
    assert_eq!(unchanged.completed_at, Some(sync_now.add_seconds(5)));
}

async fn test_user_unenroll_action(depot: &Depot, tenant: &TenantId, actor: &Actor) {
    let user_device = create_enrolled_device(depot, tenant, ManagementMode::WorkProfile).await;
    let user_device_id = user_device.id.clone();
    let user_now = test_now();
    assert!(matches!(
        ok(request_action(
            depot,
            tenant,
            &user_device_id,
            "act-user-1",
            "unenroll",
            user_now,
            actor
        )
        .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let user_updated = some(
        ok(depot
            .device_unenrolled(
                &protocol_grant(tenant, &user_device.id),
                CheckinMessage::AndroidEvent {
                    event: "unenroll_request".to_owned(),
                },
                None,
                user_now.add_seconds(1),
            )
            .await),
        "user unenroll",
    );
    assert_eq!(user_updated.state, DeviceState::Unenrolled);
    let user_action = some(
        ok(depot
            .device_action_get(
                &bound_read(depot, tenant, &user_device_id).await,
                &CommandId::from_label("act-user-1"),
            )
            .await),
        "user action",
    );
    assert_eq!(user_action.completed_at, Some(user_now.add_seconds(1)));
}

async fn test_unconfirmed_unenroll(depot: &Depot, tenant: &TenantId, actor: &Actor) {
    let unconfirmed_device =
        create_enrolled_device(depot, tenant, ManagementMode::WorkProfile).await;
    let unconfirmed_device_id = unconfirmed_device.id.clone();
    let base = test_now();
    assert!(matches!(
        ok(request_action(
            depot,
            tenant,
            &unconfirmed_device_id,
            "act-unconfirmed-1",
            "unenroll",
            base,
            actor
        )
        .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .device_sync(
            &protocol_grant(tenant, &unconfirmed_device.id),
            DeviceSyncUpdate {
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: Vec::new(),
                last_error: None,
                now: base.add_seconds(1),
            },
        )
        .await);
    ok(depot
        .device_sync(
            &protocol_grant(tenant, &unconfirmed_device.id),
            DeviceSyncUpdate {
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: vec![CommandAck {
                    id: CommandId::from_label("act-unconfirmed-1"),
                    outcome: CommandOutcome::Received,
                    detail: None,
                }],
                last_error: None,
                now: base.add_seconds(2),
            },
        )
        .await);
    ok(depot
        .android_cleanup(&sweep_grant(), base.add_days(1), base.add_seconds(3))
        .await);
    let unconfirmed = some(
        ok(depot.device_get(tenant, &unconfirmed_device.id).await),
        "unconfirmed device",
    );
    assert_eq!(unconfirmed.state, DeviceState::UnenrollUnconfirmed);
}

async fn test_apple_actions(depot: &Depot, tenant: &TenantId, actor: &Actor) {
    let apple_now = test_now();
    let apple = apple_authenticated_as(
        depot,
        tenant,
        DeviceId::from_label("apple-action-device"),
        AppleAuthenticateInput {
            udid: "UDID-ACTION".to_owned(),
            certificate_id: CertificateId::from_label("cert-action"),
            tenant_max_devices: None,
            device_name: None,
            model: None,
            model_identifier: None,
            product_name: None,
            os_version: None,
            build_version: None,
            serial_number: None,
            now: apple_now,
        },
    )
    .await;
    assert!(matches!(
        ok(request_action(
            depot,
            tenant,
            &apple.id,
            "act-apple-wipe",
            "wipe",
            apple_now,
            actor
        )
        .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let next = some(
        ok(depot
            .apple_command_report(
                &device_grant(tenant, &apple),
                poll_report(AppleStatus::Idle),
                apple_now.add_seconds(1),
            )
            .await),
        "apple command next",
    );
    assert_eq!(next.id, CommandId::from_label("act-apple-wipe"));
    let delivered_apple_action = some(
        ok(depot
            .device_action_get(
                &bound_read(depot, tenant, &apple.id).await,
                &CommandId::from_label("act-apple-wipe"),
            )
            .await),
        "delivered apple action",
    );
    assert_eq!(
        delivered_apple_action.delivered_at,
        Some(apple_now.add_seconds(1))
    );
    assert!(
        answer_apple_command(
            depot,
            tenant,
            &apple,
            &CommandId::from_label("act-apple-wipe"),
            AppleStatus::parse("Acknowledged"),
            Some("{}".to_owned()),
            apple_now.add_seconds(2)
        )
        .await
        .is_some()
    );
    let apple_action = some(
        ok(depot
            .device_action_get(
                &bound_read(depot, tenant, &apple.id).await,
                &CommandId::from_label("act-apple-wipe"),
            )
            .await),
        "apple action",
    );
    assert_eq!(apple_action.acknowledged_at, Some(apple_now.add_seconds(2)));
    assert_eq!(apple_action.completed_at, Some(apple_now.add_seconds(2)));

    assert!(matches!(
        ok(request_action(
            depot,
            tenant,
            &apple.id,
            "act-apple-error",
            "restart",
            apple_now.add_seconds(3),
            actor
        )
        .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .apple_command_report(
            &device_grant(tenant, &apple),
            poll_report(AppleStatus::Idle),
            apple_now.add_seconds(4),
        )
        .await);
    assert!(
        answer_apple_command(
            depot,
            tenant,
            &apple,
            &CommandId::from_label("act-apple-error"),
            AppleStatus::parse("Error"),
            Some("nope".to_owned()),
            apple_now.add_seconds(5)
        )
        .await
        .is_some()
    );
    let apple_error = some(
        ok(depot
            .device_action_get(
                &bound_read(depot, tenant, &apple.id).await,
                &CommandId::from_label("act-apple-error"),
            )
            .await),
        "apple error action",
    );
    assert_eq!(apple_error.failed_at, Some(apple_now.add_seconds(5)));
    assert_eq!(apple_error.error, Some("nope".to_owned()));

    assert!(matches!(
        ok(request_action(
            depot,
            tenant,
            &apple.id,
            "act-apple-cancel",
            "lock",
            apple_now.add_seconds(6),
            actor
        )
        .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    assert!(matches!(
        ok(depot
            .device_action_cancel(
                &bound_manage(depot, tenant, &apple.id).await,
                &CommandId::from_label("act-apple-cancel"),
                apple_now.add_seconds(7),
            )
            .await),
        DeviceActionCancelOutcome::Cancelled(_)
    ));
    assert!(
        ok(depot
            .apple_command_report(
                &device_grant(tenant, &apple),
                poll_report(AppleStatus::Idle),
                apple_now.add_seconds(8)
            )
            .await)
        .is_none()
    );
}

pub(crate) async fn test_device_action_pages(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Device Action Pages").await;
    let actor = actor_for(email("action-pages-actor"));
    let device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let device_id = device.id.clone();
    let other = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let other_id = other.id.clone();
    let now = test_now();
    for (id, action_type, offset) in [
        ("act-page-1", "wipe", 0),
        ("act-page-2", "lock", 1),
        ("act-page-3", "restart", 2),
    ] {
        ok(request_action(
            depot,
            &tenant,
            &device_id,
            id,
            action_type,
            now.add_seconds(offset),
            &actor,
        )
        .await);
    }
    let completed = ok(depot
        .device_action_complete_pending(
            &device_grant(&tenant, &device),
            CommandKind::Action(DeviceActionKind::Wipe),
            now.add_seconds(3),
        )
        .await);
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0].id, CommandId::from_label("act-page-1"));

    assert_eq!(
        ok(depot
            .device_action_pending_counts(&tenant_read(&tenant), std::slice::from_ref(&device_id))
            .await),
        BTreeMap::from([(device_id.clone(), 2)])
    );
    assert_eq!(
        ok(depot
            .device_action_pending_counts(&tenant_read(&tenant), &[device_id.clone(), other_id])
            .await),
        BTreeMap::from([(device_id.clone(), 2)])
    );
    assert!(
        ok(depot
            .device_action_pending_counts(&tenant_read(&tenant), &[])
            .await)
        .is_empty()
    );

    let page_filter = |state, cursor| DeviceActionListFilter {
        state,
        limit: 2,
        cursor,
    };
    let first = ok(depot
        .device_action_page(
            &bound_read(depot, &tenant, &device_id).await,
            page_filter(None, None),
        )
        .await);
    assert_eq!(
        first
            .items
            .iter()
            .map(|action| action.id.clone())
            .collect::<Vec<_>>(),
        [
            CommandId::from_label("act-page-3"),
            CommandId::from_label("act-page-2")
        ]
    );
    let cursor_id = some(first.next_cursor.clone(), "next cursor");
    let cursor_action = some(
        ok(depot
            .device_action_get(&bound_read(depot, &tenant, &device_id).await, &cursor_id)
            .await),
        "cursor action",
    );
    let second = ok(depot
        .device_action_page(
            &bound_read(depot, &tenant, &device_id).await,
            page_filter(
                None,
                Some(DeviceActionCursor {
                    requested_at: cursor_action.requested_at,
                    id: cursor_action.id,
                }),
            ),
        )
        .await);
    assert_eq!(
        second
            .items
            .iter()
            .map(|action| action.id.clone())
            .collect::<Vec<_>>(),
        [CommandId::from_label("act-page-1")]
    );
    assert_eq!(second.next_cursor, None);

    let completed_only = ok(depot
        .device_action_page(
            &bound_read(depot, &tenant, &device_id).await,
            page_filter(Some(mttx_domain::DeviceActionState::Completed), None),
        )
        .await);
    assert_eq!(
        completed_only
            .items
            .iter()
            .map(|action| action.id.clone())
            .collect::<Vec<_>>(),
        [CommandId::from_label("act-page-1")]
    );
}

/// Admin device mutations record one event each, attributed to the requester. A request that
/// returns the pending action, a refused cancel, a refused delete and a delete of a missing
/// device record nothing.
pub(crate) async fn test_device_admin_mutations_record_audit_events(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Device admin audit").await;
    let author = actor_for(email("device-admin-author"));
    let manage = grant_as::<DevicesManage>(&tenant, &author);
    let device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let doomed = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let bound = some(
        ok(depot.device_bind(&manage, &device.id).await),
        "bound device",
    );
    let bound_doomed = some(
        ok(depot.device_bind(&manage, &doomed.id).await),
        "bound doomed device",
    );
    let now = test_now();

    assert!(
        admin_device_events(
            ok(depot
                .audit_list(&tenant, &AuditFilter::All, None, 500)
                .await)
            .items
        )
        .is_empty()
    );
    let wipe = expect!(depot.device_action_request(
        &bound,
        admin_request("act-admin-wipe", DeviceActionType::Wipe, now),
    ), DeviceActionCreateOutcome::Created(record) => record);
    assert_eq!(wipe.requested_by, Some(author.clone()));
    expect!(depot.device_action_request(
        &bound,
        admin_request("act-admin-repeat", DeviceActionType::Wipe, now.add_seconds(1)),
    ), DeviceActionCreateOutcome::AlreadyPending(record) => assert_eq!(record.id, wipe.id));
    let wipe_id = CommandId::from_label("act-admin-wipe");
    expect!(depot.device_action_cancel(&bound, &wipe_id, now.add_seconds(2)), DeviceActionCancelOutcome::Cancelled(_) => {});
    expect!(depot.device_action_cancel(&bound, &wipe_id, now.add_seconds(3)), DeviceActionCancelOutcome::InvalidState(_) => {});
    expect!(depot.device_action_cancel(
        &bound,
        &CommandId::from_label("act-admin-missing"),
        now.add_seconds(3),
    ), DeviceActionCancelOutcome::NotFound => {});
    assert_eq!(
        ok(depot.device_delete(&bound).await),
        DeviceDeleteOutcome::StillManaged
    );

    expect!(depot.device_action_request(
        &bound_doomed,
        admin_request("act-admin-unenroll", DeviceActionType::Unenroll, now.add_seconds(4)),
    ), DeviceActionCreateOutcome::Created(_) => {});
    ok(depot
        .device_unenrolled(
            &protocol_grant(&tenant, &doomed.id),
            CheckinMessage::AndroidEvent {
                event: "unenroll_request".to_owned(),
            },
            None,
            now.add_seconds(5),
        )
        .await);
    assert_eq!(
        ok(depot.device_delete(&bound_doomed).await),
        DeviceDeleteOutcome::Deleted
    );
    assert_eq!(
        ok(depot.device_delete(&bound_doomed).await),
        DeviceDeleteOutcome::NotFound
    );

    let events = admin_device_events(
        ok(depot
            .audit_list(&tenant, &AuditFilter::All, None, 500)
            .await)
        .items,
    );
    let mut kinds: Vec<AuditKind> = events.iter().map(|event| event.data.kind()).collect();
    kinds.sort();
    let mut expected = vec![
        AuditKind::DeviceActionCreated,
        AuditKind::DeviceActionCreated,
        AuditKind::DeviceActionCancelled,
        AuditKind::DeviceDeleted,
    ];
    expected.sort();
    assert_eq!(kinds, expected);
    for event in &events {
        assert_eq!(event.tenant, tenant);
        assert_eq!(
            event.actor,
            AuditActor::identity(&author, Credential::Cookie, None)
        );
        assert_eq!(event.outcome, Outcome::Success);
    }
    assert!(events.iter().any(|event| matches!(
        &event.data,
        AuditData::DeviceDeleted { device: deleted } if *deleted == doomed.id
    )));
}
