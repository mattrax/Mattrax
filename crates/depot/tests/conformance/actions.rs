use super::*;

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

pub(crate) fn action_request(
    tenant: &TenantId,
    id: &str,
    device_id: &DeviceId,
    action_type: &str,
    requested_at: Timestamp,
    actor: &Actor,
) -> NewDeviceAction {
    NewDeviceAction {
        id: CommandId::from_label(id),
        tenant_id: tenant.clone(),
        device_id: device_id.clone(),
        action_type: CommandKind::parse(action_type).expect("a known command kind"),
        parameters: "{}".to_owned(),
        encrypted_secret: None,
        requested_at,
        requested_by: Some(actor.clone()),
    }
}

pub(crate) async fn test_device_actions(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Device Actions").await;
    let actor = actor_for(email("actions-actor"));
    let device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let device_id = device.id.clone();
    let now = test_now();

    assert_eq!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-missing",
                &DeviceId::generate(&SystemClock, &SystemEntropy),
                "wipe",
                now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::DeviceNotFound
    );
    let before_wake = wake_seq(&device_wake(depot, &tenant, &device.id).await);
    let wipe = expect!(depot
        .device_action_create(action_request(
            &tenant,
            "act-wipe-1",
            &device_id,
            "wipe",
            now,
            &actor,
        )), DeviceActionCreateOutcome::Created(record) => record);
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
            .device_action_get(&tenant, &device_id, &CommandId::from_label("act-wipe-1"))
            .await),
        Some(wipe.clone())
    );
    assert_eq!(
        ok(depot.device_action_list(&tenant, &device_id).await),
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

    expect!(depot
    .device_action_create(action_request(
        &tenant,
        "act-wipe-duplicate",
        &device_id,
        "wipe",
        now.add_seconds(1),
        &actor,
    )), DeviceActionCreateOutcome::AlreadyPending(record) => {
        assert_eq!(record.id, CommandId::from_label("act-wipe-1"));
    });
    let _lock = expect!(depot
        .device_action_create(action_request(
            &tenant,
            "act-lock-1",
            &device_id,
            "lock",
            now,
            &actor,
        )), DeviceActionCreateOutcome::Created(record) => record);

    let cancel_now = now.add_seconds(2);
    let cancelled = expect!(depot
        .device_action_cancel(&tenant, &device_id, &CommandId::from_label("act-wipe-1"), cancel_now), DeviceActionCancelOutcome::Cancelled(record) => record);
    assert_eq!(cancelled.cancelled_at, Some(cancel_now));
    assert_eq!(
        ok(depot
            .device_action_cancel(
                &tenant,
                &device_id,
                &CommandId::from_label("act-missing"),
                cancel_now
            )
            .await),
        DeviceActionCancelOutcome::NotFound
    );
    expect!(depot
    .device_action_cancel(&tenant, &device_id, &CommandId::from_label("act-wipe-1"), cancel_now), DeviceActionCancelOutcome::InvalidState(record) => {
        assert_eq!(record.cancelled_at, Some(cancel_now));
    });

    let wipe_now = now.add_seconds(3);
    expect!(depot
        .device_action_create(action_request(
            &tenant,
            "act-wipe-2",
            &device_id,
            "wipe",
            wipe_now,
            &actor,
        )), DeviceActionCreateOutcome::Created(_) => {});

    let deliver_now = now.add_seconds(4);
    let delivered = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: device.id.clone(),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: Vec::new(),
                last_error: None,
                now: deliver_now,
            })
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
            .device_action_get(&tenant, &device_id, &CommandId::from_label("act-wipe-2"))
            .await),
        "delivered action",
    );
    assert_eq!(delivered_action.delivered_at, Some(deliver_now));
    let ack_now = now.add_seconds(5);
    let acknowledged = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: device.id.clone(),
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
            })
            .await),
        "acknowledge action",
    );
    assert_eq!(acknowledged.device.state, DeviceState::Unenrolling);
    let acked_action = some(
        ok(depot
            .device_action_get(&tenant, &device_id, &CommandId::from_label("act-wipe-2"))
            .await),
        "acknowledged action",
    );
    assert_eq!(acked_action.acknowledged_at, Some(ack_now));
    expect!(depot
        .device_action_cancel(
            &tenant,
            &device_id,
            &CommandId::from_label("act-wipe-2"),
            ack_now.add_seconds(1),
        ), DeviceActionCancelOutcome::InvalidState(_) => {});

    let complete_now = now.add_seconds(6);
    let completed = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: device.id.clone(),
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
            })
            .await),
        "complete actions",
    );
    assert_eq!(completed.device.state, DeviceState::Unenrolled);
    let completed_action = some(
        ok(depot
            .device_action_get(&tenant, &device_id, &CommandId::from_label("act-wipe-2"))
            .await),
        "completed action",
    );
    assert_eq!(completed_action.completed_at, Some(complete_now));
    let lock_action = some(
        ok(depot
            .device_action_get(&tenant, &device_id, &CommandId::from_label("act-lock-1"))
            .await),
        "completed lock",
    );
    assert_eq!(lock_action.completed_at, Some(complete_now));
    assert_eq!(
        ok(depot.device_action_list(&tenant, &device_id).await).len(),
        3
    );

    let failed_device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let failed_device_id = failed_device.id.clone();
    let failed_now = test_now();
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-fail-1",
                &failed_device_id,
                "unenroll",
                failed_now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let delivered = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: failed_device.id.clone(),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: Vec::new(),
                last_error: None,
                now: failed_now.add_seconds(1),
            })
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
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: failed_device.id.clone(),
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
        })
        .await);
    let failed_action = some(
        ok(depot
            .device_action_get(
                &tenant,
                &failed_device_id,
                &CommandId::from_label("act-fail-1"),
            )
            .await),
        "failed action",
    );
    assert_eq!(failed_action.failed_at, Some(failed_now.add_seconds(2)));
    assert_eq!(failed_action.error, Some("boom".to_owned()));
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-fail-2",
                &failed_device_id,
                "unenroll",
                failed_now.add_seconds(3),
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: failed_device.id.clone(),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: DeviceFacts::default(),
            command_acks: Vec::new(),
            last_error: None,
            now: failed_now.add_seconds(4),
        })
        .await);
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: failed_device.id.clone(),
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
        })
        .await);
    let unsupported_action = some(
        ok(depot
            .device_action_get(
                &tenant,
                &failed_device_id,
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

    let sync_device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let sync_device_id = sync_device.id.clone();
    let sync_now = test_now();
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-sync-1",
                &sync_device_id,
                "sync",
                sync_now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let delivered = some(
        ok(depot
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: sync_device.id.clone(),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: Vec::new(),
                last_error: None,
                now: sync_now.add_seconds(1),
            })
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
                &tenant,
                &sync_device_id,
                &CommandId::from_label("act-sync-1"),
            )
            .await),
        "sync action",
    );
    assert_eq!(sync_action.delivered_at, Some(sync_now.add_seconds(1)));
    assert_eq!(sync_action.completed_at, None);
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: sync_device.id.clone(),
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
        })
        .await);
    let sync_action = some(
        ok(depot
            .device_action_get(
                &tenant,
                &sync_device_id,
                &CommandId::from_label("act-sync-1"),
            )
            .await),
        "sync action",
    );
    assert_eq!(sync_action.completed_at, Some(sync_now.add_seconds(2)));
    assert_eq!(sync_action.acknowledged_at, Some(sync_now.add_seconds(2)));

    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-sync-2",
                &sync_device_id,
                "sync",
                sync_now.add_seconds(2),
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let completed_pending = ok(depot
        .device_action_complete_pending(
            &tenant,
            &sync_device_id,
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
            ok(depot
                .device_action_create(action_request(
                    &tenant,
                    id,
                    &sync_device_id,
                    "sync",
                    sync_now.add_seconds(at),
                    &actor,
                ))
                .await),
            DeviceActionCreateOutcome::Created(_)
        ));
        if id == "act-sync-3" {
            let marked = some(
                ok(depot
                    .device_action_mark_delivered(
                        &tenant,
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
                    &tenant,
                    &sync_device_id,
                    CommandKind::Action(DeviceActionKind::Sync),
                    sync_now.add_seconds(5),
                )
                .await);
        }
    }
    let failed = some(
        ok(depot
            .device_action_fail(
                &tenant,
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
                &tenant,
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

    let user_device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let user_device_id = user_device.id.clone();
    let user_now = test_now();
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-user-1",
                &user_device_id,
                "unenroll",
                user_now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let user_updated = some(
        ok(depot
            .device_unenrolled(&tenant, &user_device.id, user_now.add_seconds(1))
            .await),
        "user unenroll",
    );
    assert_eq!(user_updated.state, DeviceState::Unenrolled);
    let user_action = some(
        ok(depot
            .device_action_get(
                &tenant,
                &user_device_id,
                &CommandId::from_label("act-user-1"),
            )
            .await),
        "user action",
    );
    assert_eq!(user_action.completed_at, Some(user_now.add_seconds(1)));

    let unconfirmed_device =
        create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let unconfirmed_device_id = unconfirmed_device.id.clone();
    let base = test_now();
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-unconfirmed-1",
                &unconfirmed_device_id,
                "unenroll",
                base,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: unconfirmed_device.id.clone(),
            manifest_token: None,
            status_token: None,
            statuses: None,
            facts: DeviceFacts::default(),
            command_acks: Vec::new(),
            last_error: None,
            now: base.add_seconds(1),
        })
        .await);
    ok(depot
        .device_sync(DeviceSyncUpdate {
            tenant_id: tenant.clone(),
            device_id: unconfirmed_device.id.clone(),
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
        })
        .await);
    ok(depot
        .android_cleanup(base.add_days(1), base.add_seconds(3))
        .await);
    let unconfirmed = some(
        ok(depot.device_get(&tenant, &unconfirmed_device.id).await),
        "unconfirmed device",
    );
    assert_eq!(unconfirmed.state, DeviceState::UnenrollUnconfirmed);

    let apple_now = test_now();
    let apple = apple_authenticated(
        depot,
        AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: DeviceId::from_label("apple-action-device"),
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
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-apple-wipe",
                &apple.id,
                "wipe",
                apple_now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let next = some(
        ok(depot
            .command_next(&tenant, &apple.id, apple_now.add_seconds(1), false)
            .await),
        "apple command next",
    );
    assert_eq!(next.id, CommandId::from_label("act-apple-wipe"));
    let delivered_apple_action = some(
        ok(depot
            .device_action_get(&tenant, &apple.id, &CommandId::from_label("act-apple-wipe"))
            .await),
        "delivered apple action",
    );
    assert_eq!(
        delivered_apple_action.delivered_at,
        Some(apple_now.add_seconds(1))
    );
    assert!(
        ok(depot
            .command_result(
                &tenant,
                &apple.id,
                &CommandId::from_label("act-apple-wipe"),
                AppleStatus::parse("Acknowledged"),
                Some("{}".to_owned()),
                apple_now.add_seconds(2),
            )
            .await)
        .is_some()
    );
    let apple_action = some(
        ok(depot
            .device_action_get(&tenant, &apple.id, &CommandId::from_label("act-apple-wipe"))
            .await),
        "apple action",
    );
    assert_eq!(apple_action.acknowledged_at, Some(apple_now.add_seconds(2)));
    assert_eq!(apple_action.completed_at, Some(apple_now.add_seconds(2)));

    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-apple-error",
                &apple.id,
                "restart",
                apple_now.add_seconds(3),
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .command_next(&tenant, &apple.id, apple_now.add_seconds(4), false)
        .await);
    assert!(
        ok(depot
            .command_result(
                &tenant,
                &apple.id,
                &CommandId::from_label("act-apple-error"),
                AppleStatus::parse("Error"),
                Some("nope".to_owned()),
                apple_now.add_seconds(5),
            )
            .await)
        .is_some()
    );
    let apple_error = some(
        ok(depot
            .device_action_get(
                &tenant,
                &apple.id,
                &CommandId::from_label("act-apple-error"),
            )
            .await),
        "apple error action",
    );
    assert_eq!(apple_error.failed_at, Some(apple_now.add_seconds(5)));
    assert_eq!(apple_error.error, Some("nope".to_owned()));

    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-apple-cancel",
                &apple.id,
                "lock",
                apple_now.add_seconds(6),
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    assert!(matches!(
        ok(depot
            .device_action_cancel(
                &tenant,
                &apple.id,
                &CommandId::from_label("act-apple-cancel"),
                apple_now.add_seconds(7),
            )
            .await),
        DeviceActionCancelOutcome::Cancelled(_)
    ));
    assert!(
        ok(depot
            .command_next(&tenant, &apple.id, apple_now.add_seconds(8), false)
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
        ok(depot
            .device_action_create(action_request(
                &tenant,
                id,
                &device_id,
                action_type,
                now.add_seconds(offset),
                &actor,
            ))
            .await);
    }
    let completed = ok(depot
        .device_action_complete_pending(
            &tenant,
            &device_id,
            CommandKind::Action(DeviceActionKind::Wipe),
            now.add_seconds(3),
        )
        .await);
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0].id, CommandId::from_label("act-page-1"));

    assert_eq!(
        ok(depot
            .device_action_pending_counts(&tenant, std::slice::from_ref(&device_id))
            .await),
        BTreeMap::from([(device_id.clone(), 2)])
    );
    assert_eq!(
        ok(depot
            .device_action_pending_counts(&tenant, &[device_id.clone(), other_id])
            .await),
        BTreeMap::from([(device_id.clone(), 2)])
    );
    assert!(ok(depot.device_action_pending_counts(&tenant, &[]).await).is_empty());

    let page_filter = |state, cursor| DeviceActionListFilter {
        state,
        limit: 2,
        cursor,
    };
    let first = ok(depot
        .device_action_page(&tenant, &device_id, page_filter(None, None))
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
            .device_action_get(&tenant, &device_id, &cursor_id)
            .await),
        "cursor action",
    );
    let second = ok(depot
        .device_action_page(
            &tenant,
            &device_id,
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
            &tenant,
            &device_id,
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
