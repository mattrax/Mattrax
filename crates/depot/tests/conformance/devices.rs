use super::*;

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
        .device_enroll(new_enrollment(tenant, mode, &key, &handoff, None)), DeviceEnrollOutcome::Enrolled(device) => device)
}

/// An approved enrollment for one device key.
pub(crate) fn new_enrollment(
    tenant: &TenantId,
    mode: ManagementMode,
    key: &str,
    handoff: &str,
    max_devices: Option<u32>,
) -> NewDeviceEnrollment {
    NewDeviceEnrollment {
        tenant_id: tenant.clone(),
        device_id: DeviceId::generate(&SystemClock, &SystemEntropy),
        mode,
        device_public_key_spki: key.to_owned(),
        handoff_id: EnrollmentSessionId::from_label(handoff),
        enrolled_user: None,
        max_devices,
        now: test_now(),
    }
}

pub(crate) async fn test_android_device_enrollment(depot: &Depot) {
    let tenant = create_test_tenant(depot, "enrollment").await;
    let key = format!("spki-{}", DeviceId::generate(&SystemClock, &SystemEntropy));
    let mut first = new_enrollment(
        &tenant,
        ManagementMode::WorkProfile,
        &key,
        "handoff-a",
        None,
    );
    first.enrolled_user = Some(EnrolledUser {
        provider: "provider".to_owned(),
        subject: "subject".to_owned(),
        email: Some("owner@example.com".to_owned()),
    });
    let device = expect!(depot.device_enroll(first.clone()), DeviceEnrollOutcome::Enrolled(device) => device);
    assert_eq!(device.enrolled_user, first.enrolled_user);
    assert_eq!(
        device.android().expect("Android fields").handoff_id,
        EnrollmentSessionId::from_label("handoff-a")
    );
    assert_eq!(
        ok(depot.device_by_key(&tenant, &key).await).map(|found| found.id),
        Some(device.id.clone())
    );

    let retry = new_enrollment(
        &tenant,
        ManagementMode::WorkProfile,
        &key,
        "handoff-a",
        None,
    );
    expect!(depot.device_enroll(retry), DeviceEnrollOutcome::Existing(found) => assert_eq!(found.id, device.id));

    let other = new_enrollment(
        &tenant,
        ManagementMode::WorkProfile,
        &key,
        "handoff-b",
        None,
    );
    assert!(matches!(
        ok(depot.device_enroll(other).await),
        DeviceEnrollOutcome::Retired(_)
    ));

    let full = new_enrollment(
        &tenant,
        ManagementMode::WorkProfile,
        &format!("spki-{}", DeviceId::generate(&SystemClock, &SystemEntropy)),
        "handoff-c",
        Some(1),
    );
    assert!(matches!(
        ok(depot.device_enroll(full).await),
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
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: device.id.clone(),
                manifest_token: Some(manifest_token.clone()),
                status_token: Some(status_token.clone()),
                statuses: Some(statuses.clone()),
                facts: facts.clone(),
                command_acks: Vec::new(),
                last_error: Some("first-error".to_owned()),
                now,
            })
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
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: device.id.clone(),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: facts.clone(),
                command_acks: Vec::new(),
                last_error: None,
                now: now2,
            })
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
            .device_sync(DeviceSyncUpdate {
                tenant_id: tenant.clone(),
                device_id: DeviceId::generate(&SystemClock, &SystemEntropy),
                manifest_token: None,
                status_token: None,
                statuses: None,
                facts: DeviceFacts::default(),
                command_acks: Vec::new(),
                last_error: None,
                now: now2,
            })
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
        .device_unenrolled(&tenant, &android.id, now.add_seconds(1))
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
    ok(depot.device_wake_get(tenant, device).await).unwrap_or_else(|| panic!("device is missing"))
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
            .device_wake_get(&tenant, &DeviceId::generate(&SystemClock, &SystemEntropy))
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
        .device_unenrolled(&tenant, &device_c.id, test_now())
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
