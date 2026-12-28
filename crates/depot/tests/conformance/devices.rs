use super::*;
use mttx_domain::DeviceActionType;
use mttx_domain::audit::{
    AuditActor, AuditData, AuditEvent, AuditFilter, AuditKind, CommandStatus, DeviceError,
    FactChange, Outcome, SettingFailure, SystemTask,
};

pub(crate) async fn create_enrolled_device(
    depot: &Depot,
    tenant: &TenantId,
    mode: ManagementMode,
) -> Device {
    let key = format!("spki-{}", DeviceId::generate(&SystemClock, &SystemEntropy));
    let handoff = format!(
        "handoff-{}",
        DeviceId::generate(&SystemClock, &SystemEntropy)
    );
    expect!(depot
        .device_enroll(&enrollment_grant(tenant), new_enrollment(mode, &key, &handoff, None)), DeviceEnrollOutcome::Enrolled(device) => device)
}

/// An approved enrollment for one device key.
pub(crate) fn new_enrollment(
    mode: ManagementMode,
    key: &str,
    handoff: &str,
    max_devices: Option<u32>,
) -> NewDeviceEnrollment {
    NewDeviceEnrollment {
        mode,
        device_public_key_spki: key.to_owned(),
        handoff_id: EnrollmentSessionId::from_label(handoff),
        enrolled_user: None,
        max_devices,
        now: test_now(),
    }
}

/// The grant an Android device holds once it has authenticated, for device protocol methods.
pub(crate) fn protocol_grant(
    tenant: &TenantId,
    device: &DeviceId,
) -> Grant<DeviceProtocol, Tenant, mttx_authz::Device> {
    mint(
        mttx_authz::Device {
            device: device.clone(),
            platform: DevicePlatform::Android,
            origin: None,
        },
        Tenant { id: tenant.clone() },
    )
}

/// The grant for a device that is about to enroll under a fresh identifier.
pub(crate) fn enrollment_grant(
    tenant: &TenantId,
) -> Grant<DeviceProtocol, Tenant, mttx_authz::Device> {
    protocol_grant(tenant, &DeviceId::generate(&SystemClock, &SystemEntropy))
}

pub(crate) async fn test_android_device_enrollment(depot: &Depot) {
    let tenant = create_test_tenant(depot, "enrollment").await;
    let key = format!("spki-{}", DeviceId::generate(&SystemClock, &SystemEntropy));
    let mut first = new_enrollment(ManagementMode::WorkProfile, &key, "handoff-a", None);
    first.enrolled_user = Some(EnrolledUser {
        provider: "provider".to_owned(),
        subject: "subject".to_owned(),
        email: Some("owner@example.com".to_owned()),
    });
    let device = expect!(depot.device_enroll(&enrollment_grant(&tenant), first.clone()), DeviceEnrollOutcome::Enrolled(device) => device);
    assert_eq!(device.enrolled_user, first.enrolled_user);
    assert_eq!(
        device.android().expect("Android fields").handoff_id,
        EnrollmentSessionId::from_label("handoff-a")
    );
    assert_eq!(
        ok(depot.device_by_key(&tenant, &key).await).map(|found| found.id),
        Some(device.id.clone())
    );

    let retry = new_enrollment(ManagementMode::WorkProfile, &key, "handoff-a", None);
    expect!(depot.device_enroll(&enrollment_grant(&tenant), retry), DeviceEnrollOutcome::Existing(found) => assert_eq!(found.id, device.id));

    let other = new_enrollment(ManagementMode::WorkProfile, &key, "handoff-b", None);
    assert!(matches!(
        ok(depot.device_enroll(&enrollment_grant(&tenant), other).await),
        DeviceEnrollOutcome::Retired(_)
    ));

    let full = new_enrollment(
        ManagementMode::WorkProfile,
        &format!("spki-{}", DeviceId::generate(&SystemClock, &SystemEntropy)),
        "handoff-c",
        Some(1),
    );
    assert!(matches!(
        ok(depot.device_enroll(&enrollment_grant(&tenant), full).await),
        DeviceEnrollOutcome::LimitReached
    ));
}

pub(crate) async fn test_android_devices(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Android Devices").await;
    let device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let device2 = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let device3 = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;

    assert_eq!(
        ok(depot.device_get(&tenant, &device.id).await),
        Some(device.clone())
    );
    assert_eq!(
        ok(depot.device_get(&new_id::<TenantId>(), &device.id).await),
        None
    );

    let mut expected_ids = [device.id.clone(), device2.id.clone(), device3.id.clone()];
    expected_ids.sort();
    let page1 = ok(depot
        .device_list_all(
            &tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Android),
                mode: Some(ManagementMode::WorkProfile),
                state: Some(DeviceState::Enrolled),
                search: None,
                limit: 2,
                cursor: None,
            },
        )
        .await);
    assert_eq!(
        page1.items.iter().map(stored_device_id).collect::<Vec<_>>(),
        expected_ids[..2].to_vec()
    );
    assert_eq!(page1.next_cursor, Some(expected_ids[1].clone()));
    let page2 = ok(depot
        .device_list_all(
            &tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Android),
                mode: None,
                state: None,
                search: None,
                limit: 2,
                cursor: Some(expected_ids[1].clone()),
            },
        )
        .await);
    assert_eq!(
        page2.items.iter().map(stored_device_id).collect::<Vec<_>>(),
        expected_ids[2..].to_vec()
    );
    assert_eq!(page2.next_cursor, None);

    let searched = ok(depot
        .device_list_all(
            &tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Android),
                mode: None,
                state: None,
                search: Some(device2.id.as_str().to_uppercase()),
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert_eq!(searched.items.len(), 1);
    assert_eq!(stored_device_id(&searched.items[0]), device2.id);
    assert!(
        ok(depot
            .device_list_all(
                &tenant,
                DeviceListFilter {
                    platform: Some(DevicePlatform::Android),
                    mode: None,
                    state: Some(DeviceState::Unenrolled),
                    search: None,
                    limit: 10,
                    cursor: None,
                },
            )
            .await)
        .items
        .is_empty()
    );

    let manifest_token = sha("android-device-manifest");
    let status_token = sha("android-device-status");
    let statuses = vec![DeclarationStatus {
        id: declaration_id("status"),
        token: sha("status-declaration-token"),
        state: DeclarationState::Active,
    }];
    let facts = DeviceFacts {
        os_version: Some("14".to_owned()),
        sdk_int: Some(34),
        management_mode: Some(ManagementMode::WorkProfile),
        capabilities: BTreeSet::from(["play_services".to_owned()]),
    };
    let now = test_now();
    let outcome = some(
        ok(depot
            .device_sync(
                &protocol_grant(&tenant, &device.id),
                DeviceSyncUpdate {
                    manifest_token: Some(manifest_token.clone()),
                    status_token: Some(status_token.clone()),
                    statuses: Some(statuses.clone()),
                    facts: facts.clone(),
                    command_acks: Vec::new(),
                    last_error: Some("first-error".to_owned()),
                    now,
                },
            )
            .await),
        "sync outcome",
    );
    assert_eq!(outcome.device.manifest_token, Some(manifest_token.clone()));
    assert_eq!(
        outcome
            .device
            .android()
            .expect("Android fields")
            .last_status_token,
        Some(status_token.clone())
    );
    assert_eq!(
        outcome.device.android().expect("Android fields").statuses,
        statuses
    );
    assert_eq!(
        outcome.device.android().expect("Android fields").facts,
        facts
    );
    assert_eq!(
        outcome.device.android().expect("Android fields").last_error,
        Some("first-error".to_owned())
    );
    assert_eq!(outcome.device.last_check_in_at, Some(now));
    assert!(outcome.commands.is_empty());
    assert_eq!(outcome.stored_status_token, Some(status_token.clone()));

    let now2 = now.add_seconds(5);
    let outcome2 = some(
        ok(depot
            .device_sync(
                &protocol_grant(&tenant, &device.id),
                DeviceSyncUpdate {
                    manifest_token: None,
                    status_token: None,
                    statuses: None,
                    facts: facts.clone(),
                    command_acks: Vec::new(),
                    last_error: None,
                    now: now2,
                },
            )
            .await),
        "second sync outcome",
    );
    assert_eq!(outcome2.device.manifest_token, Some(manifest_token));
    assert_eq!(
        outcome2
            .device
            .android()
            .expect("Android fields")
            .last_status_token,
        Some(status_token.clone())
    );
    assert_eq!(
        outcome2.device.android().expect("Android fields").statuses,
        statuses
    );
    assert_eq!(
        outcome2
            .device
            .android()
            .expect("Android fields")
            .last_error,
        None
    );
    assert_eq!(outcome2.device.last_check_in_at, Some(now2));
    assert_eq!(outcome2.stored_status_token, Some(status_token));
    assert!(
        ok(depot
            .device_sync(
                &protocol_grant(&tenant, &DeviceId::generate(&SystemClock, &SystemEntropy)),
                DeviceSyncUpdate {
                    manifest_token: None,
                    status_token: None,
                    statuses: None,
                    facts: DeviceFacts::default(),
                    command_acks: Vec::new(),
                    last_error: None,
                    now: now2,
                }
            )
            .await)
        .is_none()
    );

    let facts_search = ok(depot
        .device_list_all(
            &tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Android),
                mode: None,
                state: None,
                search: Some("PLAY_SERV".to_owned()),
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert!(
        facts_search
            .items
            .iter()
            .any(|item| stored_device_id(item) == device.id)
    );
}
pub(crate) fn stored_device_id(device: &Device) -> DeviceId {
    device.id.clone()
}

pub(crate) async fn test_device_delete(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Device Delete").await;
    let actor = actor_for(email("delete-actor"));
    let android = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    assert_eq!(
        ok(depot
            .device_delete(&bound_manage(depot, &tenant, &android.id).await)
            .await),
        DeviceDeleteOutcome::StillManaged
    );
    let now = test_now();
    assert!(matches!(
        ok(depot
            .device_action_create(action_request(
                &tenant,
                "act-delete-1",
                &android.id,
                "unenroll",
                now,
                &actor,
            ))
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    ok(depot
        .device_unenrolled(
            &protocol_grant(&tenant, &android.id),
            CheckinMessage::AndroidEvent {
                event: "unenroll_request".to_owned(),
            },
            None,
            now.add_seconds(1),
        )
        .await);
    let stale = bound_manage(depot, &tenant, &android.id).await;
    assert_eq!(
        ok(depot.device_delete(&stale).await),
        DeviceDeleteOutcome::Deleted
    );
    assert_eq!(ok(depot.device_get(&tenant, &android.id).await), None);
    assert_eq!(
        ok(depot.device_command_list(&tenant, &android.id).await),
        Vec::new()
    );
    assert_eq!(
        ok(depot.device_delete(&stale).await),
        DeviceDeleteOutcome::NotFound
    );
    assert!(
        ok(depot
            .device_bind(&grant_as::<DevicesManage>(&tenant, &actor), &android.id)
            .await)
        .is_none()
    );

    let enrolling = apple_authenticated(
        depot,
        AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: DeviceId::from_label("apple-enrolling-delete"),
            udid: "UDID-DELETE-1".to_owned(),
            certificate_id: CertificateId::from_label("cert-delete-1"),
            tenant_max_devices: None,
            device_name: None,
            model: None,
            model_identifier: None,
            product_name: None,
            os_version: None,
            build_version: None,
            serial_number: None,
            now,
        },
    )
    .await;
    assert_eq!(
        ok(depot
            .device_delete(&bound_manage(depot, &tenant, &enrolling.id).await)
            .await),
        DeviceDeleteOutcome::Deleted
    );
    assert_eq!(ok(depot.device_get(&tenant, &enrolling.id).await), None);

    let apple = apple_authenticated(
        depot,
        AppleAuthenticateInput {
            tenant_id: tenant.clone(),
            new_device_id: DeviceId::from_label("apple-enrolled-delete"),
            udid: "UDID-DELETE-2".to_owned(),
            certificate_id: CertificateId::from_label("cert-delete-2"),
            tenant_max_devices: None,
            device_name: None,
            model: None,
            model_identifier: None,
            product_name: None,
            os_version: None,
            build_version: None,
            serial_number: None,
            now,
        },
    )
    .await;
    ok(depot
        .apple_device_token_update(
            &tenant,
            &apple.id,
            AppleTokenUpdateInput {
                topic: "com.apple.mgmt.test".to_owned(),
                token: vec![1, 2, 3],
                push_magic: "magic".to_owned(),
                unlock_token: None,
                awaiting_configuration: None,
                now: now.add_seconds(1),
            },
        )
        .await);
    assert_eq!(
        ok(depot
            .device_delete(&bound_manage(depot, &tenant, &apple.id).await)
            .await),
        DeviceDeleteOutcome::StillManaged
    );
    ok(depot
        .apple_device_checkout(&tenant, &apple.id, now.add_seconds(2))
        .await);
    assert_eq!(
        ok(depot
            .device_delete(&bound_manage(depot, &tenant, &apple.id).await)
            .await),
        DeviceDeleteOutcome::Deleted
    );
    assert_eq!(ok(depot.device_get(&tenant, &apple.id).await), None);
}

pub(crate) async fn test_android_pki_state(depot: &Depot) {
    let key = format!("pki-{}", new_id::<TenantId>());
    assert_eq!(ok(depot.pki_state_get(&key).await), None);
    ok(depot.pki_state_put(&key, "value-1").await);
    assert_eq!(
        ok(depot.pki_state_get(&key).await),
        Some("value-1".to_owned())
    );
    ok(depot.pki_state_put(&key, "value-2").await);
    assert_eq!(
        ok(depot.pki_state_get(&key).await),
        Some("value-2".to_owned())
    );
    assert_eq!(
        ok(depot.pki_state_get(&format!("{key}-missing")).await),
        None
    );
}

pub(crate) async fn device_wake(depot: &Depot, tenant: &TenantId, device: &DeviceId) -> DeviceWake {
    ok(depot.device_wake_get(&protocol_grant(tenant, device)).await)
        .unwrap_or_else(|| panic!("device is missing"))
}

pub(crate) fn wake_seq(wake: &DeviceWake) -> u64 {
    wake.seq().map_or(0, |seq| seq.get())
}

pub(crate) async fn wake_seqs(depot: &Depot, tenant: &TenantId, devices: &[&DeviceId]) -> Vec<u64> {
    let mut seqs = Vec::new();
    for device in devices {
        seqs.push(wake_seq(&device_wake(depot, tenant, device).await));
    }
    seqs
}

pub(crate) async fn test_android_wake_sequence(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Android Wake Sequence").await;
    let actor = actor_for(email("wake-actor"));
    let device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let other = create_enrolled_device(depot, &tenant, ManagementMode::DeviceOwner).await;
    let before = wake_seq(&device_wake(depot, &tenant, &device.id).await);
    let other_before = wake_seq(&device_wake(depot, &tenant, &other.id).await);
    let now = test_now();
    let mut times = Vec::new();
    for offset in 0..3 {
        let at = now.add_seconds(offset);
        let id = format!("act-wake-{offset}");
        assert!(matches!(
            ok(depot
                .device_action_create(action_request(
                    &tenant, &id, &device.id, "unenroll", at, &actor,
                ))
                .await),
            DeviceActionCreateOutcome::Created(_)
        ));
        assert!(matches!(
            ok(depot
                .device_action_cancel(
                    &bound_manage(depot, &tenant, &device.id).await,
                    &CommandId::from_label(&id),
                    at.add_seconds(1)
                )
                .await),
            DeviceActionCancelOutcome::Cancelled(_)
        ));
        times.push(at);
    }
    let wake = device_wake(depot, &tenant, &device.id).await;
    assert_eq!(wake_seq(&wake), before + 3);
    assert!(matches!(
        wake,
        DeviceWake::Woken { reason: WakeReason::CommandQueued, at, .. } if at == times[2]
    ));
    assert_eq!(
        wake_seq(&device_wake(depot, &tenant, &other.id).await),
        other_before
    );
    assert_eq!(
        ok(depot
            .device_wake_get(&protocol_grant(
                &tenant,
                &DeviceId::generate(&SystemClock, &SystemEntropy)
            ))
            .await),
        None
    );
}

pub(crate) async fn test_android_deployment_wakes(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Android Deployment Wakes").await;
    let device_a = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let device_b = create_enrolled_device(depot, &tenant, ManagementMode::DeviceOwner).await;
    let device_c = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    ok(depot
        .device_unenrolled(
            &protocol_grant(&tenant, &device_c.id),
            CheckinMessage::AndroidEvent {
                event: "unenroll_request".to_owned(),
            },
            None,
            test_now(),
        )
        .await);
    let owner = email("android-deployment-wakes");
    let actor = account(&owner);
    let make_deployment = |config: Sha256| deployment_of(config);
    let dep1 = expect!(depot
        .deployment_create(&grant_as::<DeploymentsWrite>(&tenant, &actor), make_deployment(sha("android-wake-1"))), DeploymentCreate::Created(deployment) => deployment);
    let dep2 = expect!(depot
        .deployment_create(&grant_as::<DeploymentsWrite>(&tenant, &actor), make_deployment(sha("android-wake-2"))), DeploymentCreate::Created(deployment) => deployment);
    let devices = [&device_a.id, &device_b.id, &device_c.id];

    let before = wake_seqs(depot, &tenant, &devices).await;
    expect!(depot
        .deployment_approve(&grant_as::<DeploymentsApprove>(&tenant, &actor), dep1.id.clone(), plan(false, None)), DeploymentApprove::Approved(_) => {});
    let after = wake_seqs(depot, &tenant, &devices).await;
    assert_eq!(after, vec![before[0] + 1, before[1] + 1, before[2]]);
    assert!(matches!(
        device_wake(depot, &tenant, &device_a.id).await,
        DeviceWake::Woken {
            reason: WakeReason::DesiredStateChanged,
            ..
        }
    ));

    let before = after;
    expect!(depot
        .deployment_approve(&grant_as::<DeploymentsApprove>(&tenant, &actor), dep2.id.clone(), plan(true, None)), DeploymentApprove::Approved(_) => {});
    let after = wake_seqs(depot, &tenant, &devices).await;
    assert_eq!(after, vec![before[0] + 1, before[1] + 1, before[2]]);

    let before = after;
    expect!(depot
        .deployment_approve(&grant_as::<DeploymentsApprove>(&tenant, &actor), dep1.id.clone(), plan(false, None)), DeploymentApprove::Approved(_) => {});
    let after = wake_seqs(depot, &tenant, &devices).await;
    assert_eq!(after, vec![before[0] + 1, before[1] + 1, before[2]]);

    let before = after;
    assert_eq!(
        ok(depot
            .deployment_approve(
                &grant_as::<DeploymentsApprove>(&tenant, &actor),
                dep1.id.clone(),
                plan(false, None)
            )
            .await),
        DeploymentApprove::AlreadyActive
    );
    assert_eq!(wake_seqs(depot, &tenant, &devices).await, before);
}

async fn android_events_of(depot: &Depot, tenant: &TenantId, kind: AuditKind) -> Vec<AuditEvent> {
    ok(depot.audit_list(tenant, &AuditFilter::All, None, 500).await)
        .items
        .into_iter()
        .filter(|event| event.data.kind() == kind)
        .collect()
}

fn only(events: Vec<AuditEvent>) -> AuditEvent {
    assert_eq!(events.len(), 1, "exactly one event");
    events.into_iter().next().expect("one event")
}

fn assert_event(
    event: &AuditEvent,
    tenant: &TenantId,
    actor: &AuditActor,
    outcome: &Outcome,
    data: &AuditData,
) {
    assert_eq!(&event.tenant, tenant);
    assert_eq!(&event.actor, actor);
    assert_eq!(&event.outcome, outcome);
    assert_eq!(&event.data, data);
}

fn android_sync(
    statuses: Option<Vec<DeclarationStatus>>,
    facts: DeviceFacts,
    command_acks: Vec<CommandAck>,
    now: Timestamp,
) -> DeviceSyncUpdate {
    DeviceSyncUpdate {
        manifest_token: None,
        status_token: None,
        statuses,
        facts,
        command_acks,
        last_error: None,
        now,
    }
}

pub(crate) async fn test_android_device_audit(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Android Audit").await;
    let key = format!("spki-{}", DeviceId::generate(&SystemClock, &SystemEntropy));
    let mut enrollment = new_enrollment(ManagementMode::WorkProfile, &key, "handoff-audit", None);
    enrollment.enrolled_user = Some(EnrolledUser {
        provider: "provider".to_owned(),
        subject: "subject".to_owned(),
        email: Some("owner@example.com".to_owned()),
    });
    let device = expect!(depot.device_enroll(&enrollment_grant(&tenant), enrollment.clone()), DeviceEnrollOutcome::Enrolled(device) => device);
    let grant = protocol_grant(&tenant, &device.id);
    let actor = AuditActor::Device {
        device: device.id.clone(),
        platform: DevicePlatform::Android,
    };
    let facts = DeviceFacts {
        os_version: Some("14".to_owned()),
        ..DeviceFacts::default()
    };

    assert_event(
        &only(android_events_of(depot, &tenant, AuditKind::DeviceEnrolled).await),
        &tenant,
        &actor,
        &Outcome::Success,
        &AuditData::DeviceEnrolled {
            device: device.id.clone(),
            platform: DevicePlatform::Android,
            user: Some("owner@example.com".to_owned()),
        },
    );
    expect!(depot.device_enroll(&enrollment_grant(&tenant), enrollment.clone()), DeviceEnrollOutcome::Existing(_) => {});
    assert_eq!(
        android_events_of(depot, &tenant, AuditKind::DeviceEnrolled)
            .await
            .len(),
        1
    );

    let wifi = declaration_id("wifi");
    let report = vec![
        DeclarationStatus {
            id: declaration_id("camera"),
            token: sha("camera-token"),
            state: DeclarationState::Applied,
        },
        DeclarationStatus {
            id: wifi.clone(),
            token: sha("wifi-token"),
            state: DeclarationState::Failed {
                code: "wifi_error".to_owned(),
            },
        },
    ];
    ok(depot
        .device_sync(
            &grant,
            android_sync(Some(report), facts.clone(), Vec::new(), test_now()),
        )
        .await);
    assert_event(
        &only(android_events_of(depot, &tenant, AuditKind::DeviceSync).await),
        &tenant,
        &actor,
        &Outcome::Failure {
            code: "settings_failed".to_owned(),
            message: "1 setting(s) failed to apply".to_owned(),
        },
        &AuditData::DeviceSync {
            device: device.id.clone(),
            platform: DevicePlatform::Android,
            applied: 1,
            failures: vec![SettingFailure {
                setting: wifi.to_string(),
                code: Some("wifi_error".to_owned()),
                message: "wifi_error".to_owned(),
            }],
            facts: vec![FactChange {
                name: "os_version".to_owned(),
                before: None,
                after: Some("14".to_owned()),
            }],
        },
    );
    ok(depot
        .device_sync(
            &grant,
            android_sync(None, facts.clone(), Vec::new(), test_now().add_seconds(1)),
        )
        .await);
    assert_eq!(
        android_events_of(depot, &tenant, AuditKind::DeviceSync)
            .await
            .len(),
        1
    );
    let checkins = android_events_of(depot, &tenant, AuditKind::DeviceCheckin).await;
    assert_eq!(checkins.len(), 2);
    assert!(checkins.iter().all(|event| event.actor == actor
        && event.data
            == AuditData::DeviceCheckin {
                device: device.id.clone(),
                platform: DevicePlatform::Android,
                message: CheckinMessage::AndroidSync
            }));

    let admin = actor_for(email("android-audit-admin"));
    let now = test_now();
    expect!(depot.device_action_create(action_request(&tenant, "act-audit-lock", &device.id, "lock", now, &admin)), DeviceActionCreateOutcome::Created(_) => {});
    expect!(depot.device_action_create(action_request(&tenant, "act-audit-wipe", &device.id, "wipe", now, &admin)), DeviceActionCreateOutcome::Created(_) => {});
    let due = some(
        ok(depot
            .device_sync(
                &grant,
                android_sync(None, facts.clone(), Vec::new(), now.add_seconds(1)),
            )
            .await),
        "deliver commands",
    );
    assert_eq!(due.commands.len(), 2);
    let deliveries = android_events_of(depot, &tenant, AuditKind::DeviceCommandDelivered).await;
    assert_eq!(deliveries.len(), 2);
    assert!(
        deliveries
            .iter()
            .all(|event| event.actor == actor && event.outcome == Outcome::Success)
    );
    assert!(deliveries.iter().any(|event| event.data
        == AuditData::DeviceCommandDelivered {
            device: device.id.clone(),
            command: CommandId::from_label("act-audit-lock"),
            request_type: "lock".to_owned()
        }));

    let completed = CommandAck {
        id: CommandId::from_label("act-audit-lock"),
        outcome: CommandOutcome::Completed,
        detail: None,
    };
    let failed = CommandAck {
        id: CommandId::from_label("act-audit-wipe"),
        outcome: CommandOutcome::Failed,
        detail: Some("policy_denied".to_owned()),
    };
    ok(depot
        .device_sync(
            &grant,
            android_sync(
                None,
                facts.clone(),
                vec![completed.clone(), failed],
                now.add_seconds(2),
            ),
        )
        .await);
    let results = android_events_of(depot, &tenant, AuditKind::DeviceCommandResult).await;
    assert_eq!(results.len(), 2);
    assert!(results.iter().any(|event| event.data
        == AuditData::DeviceCommandResult {
            device: device.id.clone(),
            command: CommandId::from_label("act-audit-lock"),
            request_type: Some("lock".to_owned()),
            status: CommandStatus::Acknowledged,
            errors: Vec::new(),
        }
        && event.outcome == Outcome::Success));
    assert!(results.iter().any(|event| event.data
        == AuditData::DeviceCommandResult {
            device: device.id.clone(),
            command: CommandId::from_label("act-audit-wipe"),
            request_type: Some("wipe".to_owned()),
            status: CommandStatus::Error,
            errors: vec![DeviceError {
                domain: None,
                code: None,
                message: "policy_denied".to_owned()
            }],
        }
        && event.outcome
            == Outcome::Failure {
                code: "failed".to_owned(),
                message: "policy_denied".to_owned()
            }));
    ok(depot
        .device_sync(
            &grant,
            android_sync(None, facts.clone(), vec![completed], now.add_seconds(3)),
        )
        .await);
    assert_eq!(
        android_events_of(depot, &tenant, AuditKind::DeviceCommandResult)
            .await
            .len(),
        2
    );

    ok(depot
        .device_unenrolled(
            &grant,
            CheckinMessage::AndroidEvent {
                event: "unenroll_request".to_owned(),
            },
            Some("user asked".to_owned()),
            now.add_seconds(4),
        )
        .await);
    assert_event(
        &only(android_events_of(depot, &tenant, AuditKind::DeviceUnenrolled).await),
        &tenant,
        &actor,
        &Outcome::Success,
        &AuditData::DeviceUnenrolled {
            device: device.id.clone(),
            platform: DevicePlatform::Android,
            reason: Some("user asked".to_owned()),
        },
    );
    ok(depot
        .device_unenrolled(
            &grant,
            CheckinMessage::AndroidEvent {
                event: "unenroll_report".to_owned(),
            },
            None,
            now.add_seconds(5),
        )
        .await);
    assert_eq!(
        android_events_of(depot, &tenant, AuditKind::DeviceUnenrolled)
            .await
            .len(),
        1
    );
    let unenroll_checkins = android_events_of(depot, &tenant, AuditKind::DeviceCheckin).await;
    assert_eq!(unenroll_checkins.len(), 7);
}

pub(crate) async fn test_android_cleanup_audit(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Android Cleanup Audit").await;
    let device = create_enrolled_device(depot, &tenant, ManagementMode::WorkProfile).await;
    let grant = protocol_grant(&tenant, &device.id);
    let base = test_now();
    expect!(depot.device_action_request(
        &bound_manage(depot, &tenant, &device.id).await,
        admin_request("act-cleanup-unenroll", DeviceActionType::Unenroll, base),
    ), DeviceActionCreateOutcome::Created(_) => {});
    ok(depot
        .device_sync(
            &grant,
            android_sync(
                None,
                DeviceFacts::default(),
                Vec::new(),
                base.add_seconds(1),
            ),
        )
        .await);
    ok(depot
        .device_sync(
            &grant,
            android_sync(
                None,
                DeviceFacts::default(),
                vec![CommandAck {
                    id: CommandId::from_label("act-cleanup-unenroll"),
                    outcome: CommandOutcome::Received,
                    detail: None,
                }],
                base.add_seconds(2),
            ),
        )
        .await);
    ok(depot
        .android_cleanup(&sweep_grant(), base.add_days(1), base.add_seconds(3))
        .await);
    assert_event(
        &only(android_events_of(depot, &tenant, AuditKind::DeviceUnenrolled).await),
        &tenant,
        &AuditActor::System {
            task: SystemTask::Sweep,
        },
        &Outcome::Success,
        &AuditData::DeviceUnenrolled {
            device: device.id.clone(),
            platform: DevicePlatform::Android,
            reason: Some("unenroll_unconfirmed".to_owned()),
        },
    );
    ok(depot
        .android_cleanup(&sweep_grant(), base.add_days(2), base.add_seconds(3))
        .await);
    assert_eq!(
        android_events_of(depot, &tenant, AuditKind::DeviceUnenrolled)
            .await
            .len(),
        1
    );
}
