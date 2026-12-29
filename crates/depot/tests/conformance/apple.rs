use super::*;
use mttx_authz::{ApnsWrite, DeviceProtocol, Grant};
use mttx_depot::AppleCommandReport;
use mttx_depot::NewDeviceCommand;
use mttx_depot::device::DeviceGrant;
use mttx_domain::audit::{
    AuditActor, AuditData, AuditEvent, AuditFilter, CheckinMessage, DeclarationChange, DeviceError,
};
use mttx_domain::{ApnsId, DevicePlatform};

pub(crate) fn apple_timestamp(value: &str) -> Timestamp {
    match Timestamp::parse(value) {
        Ok(timestamp) => timestamp,
        Err(error) => panic!("invalid test timestamp: {error}"),
    }
}

pub(crate) fn apple_binding() -> AppleCertificateBinding {
    AppleCertificateBinding {
        enrolled_user: None,
        udid: "UDID-BOUND".to_owned(),
        serial_number: "SER-BOUND".to_owned(),
    }
}

/// Authenticate `udid` through `APPLE_LINK`, with serial number `SER-{udid}` and no
/// device limit.
pub(crate) fn apple_input(
    udid: &str,
    certificate_id: &CertificateId,
    now: Timestamp,
) -> AppleAuthenticateInput {
    AppleAuthenticateInput {
        udid: udid.to_owned(),
        certificate_id: certificate_id.clone(),
        tenant_max_devices: None,
        device_name: None,
        model: None,
        model_identifier: None,
        product_name: None,
        os_version: None,
        build_version: None,
        serial_number: Some(format!("SER-{udid}")),
        now,
    }
}

/// The device protocol's grant for `device` in `tenant`, as the API's certificate check mints it.
pub(crate) fn device_principal(
    tenant: &TenantId,
    device: &DeviceId,
) -> Grant<DeviceProtocol, Tenant, mttx_authz::Device> {
    mint(
        mttx_authz::Device {
            device: device.clone(),
            platform: DevicePlatform::Apple,
            origin: None,
        },
        Tenant { id: tenant.clone() },
    )
}

/// The device protocol's grant bound to an enrolled `device`.
pub(crate) fn device_grant(tenant: &TenantId, device: &Device) -> DeviceGrant {
    device_principal(tenant, &device.id)
        .bind(device.clone())
        .unwrap_or_else(|_| panic!("device is outside its tenant"))
}

/// Send `input` as the device that `udid` is, or as a new device when `udid` has none, first
/// issuing its certificate if it does not exist.
pub(crate) async fn apple_authenticate(
    depot: &Depot,
    tenant: &TenantId,
    input: AppleAuthenticateInput,
) -> AppleAuthenticateOutcome {
    let device = match ok(depot.apple_device_id_for_udid(tenant, &input.udid).await) {
        Some(device) => device,
        None => DeviceId::from_label(&format!("apd-{}", new_id::<TenantId>())),
    };
    apple_authenticate_as(depot, tenant, device, input).await
}

/// Send `input` as `device`, first issuing its certificate if it does not exist.
pub(crate) async fn apple_authenticate_as(
    depot: &Depot,
    tenant: &TenantId,
    device: DeviceId,
    input: AppleAuthenticateInput,
) -> AppleAuthenticateOutcome {
    if ok(depot
        .apple_certificate_get(tenant, &input.certificate_id)
        .await)
    .is_none()
    {
        ok(depot
            .apple_certificate_create(NewAppleIssuedCertificate {
                id: input.certificate_id.clone(),
                tenant_id: tenant.clone(),
                device_id: None,
                serial: format!("apple-serial-{}", new_id::<TenantId>()),
                issuer_id: "apple-issuer".to_owned(),
                certificate_chain_pem: "chain".to_owned(),
                issued_at: input.now,
                expires_at: input.now.add_days(365),
                binding: apple_binding(),
            })
            .await);
    }
    ok(depot
        .apple_device_authenticate(&device_principal(tenant, &device), input)
        .await)
}

pub(crate) async fn apple_authenticated(
    depot: &Depot,
    tenant: &TenantId,
    input: AppleAuthenticateInput,
) -> Device {
    match apple_authenticate(depot, tenant, input).await {
        AppleAuthenticateOutcome::Authenticated(device) => *device,
        other => panic!("Apple device was not authenticated: {other:?}"),
    }
}

pub(crate) async fn apple_authenticated_as(
    depot: &Depot,
    tenant: &TenantId,
    device: DeviceId,
    input: AppleAuthenticateInput,
) -> Device {
    match apple_authenticate_as(depot, tenant, device, input).await {
        AppleAuthenticateOutcome::Authenticated(device) => *device,
        other => panic!("Apple device was not authenticated: {other:?}"),
    }
}

pub(crate) fn unique_certificate() -> CertificateId {
    new_id::<CertificateId>()
}

pub(crate) async fn test_apple(depot: &Depot) {
    test_apple_devices(depot).await;
    test_apple_unenroll_revert_resumes_prior_state(depot).await;
    test_apple_certificate_stays_with_its_device(depot).await;
    test_apple_device_limits(depot).await;
    test_tenant_services_allowance(depot).await;
    test_apple_ca_certs(depot).await;
    test_apple_commands(depot).await;
    test_apple_command_not_now(depot).await;
    test_apple_command_cancel_after_delivery(depot).await;
    test_apple_apns_requests(depot).await;
    test_apple_checkin_audit(depot).await;
    test_apple_purge(depot).await;
}

pub(crate) async fn test_apple_certificate_stays_with_its_device(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Apple Certificate Binding").await;
    let now = test_now();
    let certificate = unique_certificate();
    let first = apple_authenticated(depot, &tenant, apple_input("UDID-A", &certificate, now)).await;

    assert_eq!(
        apple_authenticate(depot, &tenant, apple_input("UDID-B", &certificate, now)).await,
        AppleAuthenticateOutcome::CertificateBoundToAnotherDevice
    );
    let resent =
        apple_authenticated(depot, &tenant, apple_input("UDID-A", &certificate, now)).await;
    assert_eq!(resent.id, first.id);

    let mut other_serial = apple_input("UDID-A", &unique_certificate(), now);
    other_serial.serial_number = Some("SER-OTHER".to_owned());
    assert_eq!(
        apple_authenticate(depot, &tenant, other_serial).await,
        AppleAuthenticateOutcome::SerialNumberMismatch
    );
    let renewed_certificate = unique_certificate();
    let reenrolled = apple_authenticated(
        depot,
        &tenant,
        apple_input("UDID-A", &renewed_certificate, now),
    )
    .await;
    assert_eq!(reenrolled.id, first.id);
    assert_eq!(
        some(reenrolled.apple(), "Apple fields").certificate_id,
        Some(renewed_certificate)
    );
}

pub(crate) async fn test_apple_device_limits(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Apple Device Limits").await;
    let now = test_now();
    let through = |udid: &str| {
        let mut input = apple_input(udid, &unique_certificate(), now);
        input.tenant_max_devices = Some(2);
        input
    };

    let first = apple_authenticated(depot, &tenant, through("LIMIT-1")).await;
    apple_authenticated(depot, &tenant, through("LIMIT-2")).await;
    assert_eq!(
        apple_authenticate(depot, &tenant, through("LIMIT-3")).await,
        AppleAuthenticateOutcome::DeviceLimitReached
    );

    ok(depot
        .apple_device_checkout(&device_grant(&tenant, &first), now)
        .await);
    apple_authenticated(depot, &tenant, through("LIMIT-3")).await;
}

pub(crate) async fn test_apple_devices(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Apple Devices").await;
    let now = apple_timestamp("2026-03-01T00:00:00Z");

    let cert = ok(depot
        .apple_certificate_create(NewAppleIssuedCertificate {
            id: CertificateId::from_label("apple-cert-device-1"),
            tenant_id: tenant.clone(),
            device_id: None,
            serial: format!("apple-serial-{}", new_id::<TenantId>()),
            issuer_id: "apple-issuer".to_owned(),
            certificate_chain_pem: "-----BEGIN CERTIFICATE-----\ntest\n-----END CERTIFICATE-----"
                .to_owned(),
            issued_at: now,
            expires_at: now.add_days(365),
            binding: apple_binding(),
        })
        .await);
    assert_eq!(cert.device_id, None);
    assert_eq!(cert.revoked_at, None);

    let first = apple_authenticated_as(
        depot,
        &tenant,
        DeviceId::from_label("apple-dev-1"),
        AppleAuthenticateInput {
            udid: "UDID-APPLE-1".to_owned(),
            certificate_id: cert.id.clone(),
            tenant_max_devices: None,
            device_name: Some("Bob iPad".to_owned()),
            model: Some("iPad14,3".to_owned()),
            model_identifier: Some("iPad14,3".to_owned()),
            product_name: Some("iPad Pro".to_owned()),
            os_version: Some("18.1".to_owned()),
            build_version: Some("22B83".to_owned()),
            serial_number: Some("SER-ONE".to_owned()),
            now,
        },
    )
    .await;
    assert_eq!(first.id, DeviceId::from_label("apple-dev-1"));
    assert_eq!(first.tenant_id, tenant);
    assert_eq!(first.state, DeviceState::Enrolling);
    assert_eq!(first.enrolled_at, now);
    assert_eq!(first.last_check_in_at, Some(now));
    assert_eq!(first.manifest_token, None);
    let apple = some(first.apple(), "Apple fields");
    assert_eq!(apple.udid, "UDID-APPLE-1");
    assert_eq!(apple.certificate_id, Some(cert.id.clone()));
    assert_eq!(
        apple.facts,
        AppleFacts {
            device_name: Some("Bob iPad".to_owned()),
            model: Some("iPad14,3".to_owned()),
            model_identifier: Some("iPad14,3".to_owned()),
            product_name: Some("iPad Pro".to_owned()),
            os_version: Some("18.1".to_owned()),
            build_version: Some("22B83".to_owned()),
            serial_number: Some("SER-ONE".to_owned()),
            supervised: None,
        }
    );
    assert_eq!(apple.push(), None);
    assert_eq!(apple.bootstrap_token, None);

    let bound_cert = some(
        ok(depot.apple_certificate_get(&tenant, &cert.id).await),
        "bound certificate",
    );
    assert_eq!(
        bound_cert.device_id,
        Some(DeviceId::from_label("apple-dev-1"))
    );
    assert_eq!(
        ok(depot.device_get(&tenant, &first.id).await),
        Some(first.clone())
    );
    assert_eq!(
        apple_search(depot, &tenant, "UDID-APPLE-1").await,
        [first.id.as_str()]
    );
    assert_eq!(
        ok(depot.device_by_certificate(&cert.id).await),
        Some(first.clone())
    );
    assert!(apple_search(depot, &tenant, "MISSING").await.is_empty());

    let now2 = now.add_minutes(1);
    let enrolled = some(
        ok(depot
            .apple_device_token_update(
                &device_grant(&tenant, &first),
                AppleTokenUpdateInput {
                    topic: "com.apple.mgmt.External.topic".to_owned(),
                    token: vec![1, 2, 3, 4],
                    push_magic: "magic-1".to_owned(),
                    unlock_token: Some(vec![9, 9, 9]),
                    awaiting_configuration: Some(false),
                    now: now2,
                },
            )
            .await),
        "token updated device",
    );
    assert_eq!(enrolled.state, DeviceState::Enrolled);
    assert_eq!(enrolled.enrolled_at, now2);
    assert_eq!(enrolled.last_check_in_at, Some(now2));
    let pushed = some(enrolled.apple(), "Apple fields");
    assert_eq!(
        pushed.topic,
        Some("com.apple.mgmt.External.topic".to_owned())
    );
    assert_eq!(pushed.push(), Some((&[1u8, 2, 3, 4][..], "magic-1")));
    assert_eq!(pushed.unlock_token, Some(vec![9, 9, 9]));
    let now3 = now.add_minutes(3);
    let supervised = some(
        ok(depot
            .apple_device_change(
                &device_grant(&tenant, &first),
                CheckinMessage::AppleDeclarativeManagement {
                    endpoint: "status".to_owned(),
                },
                DeviceChange::AppleFacts(AppleFacts {
                    supervised: Some(true),
                    ..AppleFacts::default()
                }),
                Vec::new(),
                now3,
            )
            .await),
        "supervised device",
    );
    assert_eq!(
        some(supervised.apple(), "Apple fields").facts.supervised,
        Some(true)
    );
    assert_eq!(supervised.last_check_in_at, Some(now3));

    let manifest = sha("apple-manifest-1");
    let with_manifest = some(
        ok(depot
            .apple_device_change(
                &device_grant(&tenant, &first),
                CheckinMessage::AppleDeclarativeManagement {
                    endpoint: "tokens".to_owned(),
                },
                DeviceChange::Manifest(manifest.clone()),
                Vec::new(),
                now3,
            )
            .await),
        "manifest device",
    );
    assert_eq!(with_manifest.manifest_token, Some(manifest));

    let bootstrapped = some(
        ok(depot
            .apple_device_change(
                &device_grant(&tenant, &first),
                CheckinMessage::AppleOther {
                    message_type: "SetBootstrapToken".to_owned(),
                },
                DeviceChange::BootstrapToken(Some(vec![7, 8])),
                Vec::new(),
                now3,
            )
            .await),
        "bootstrap device",
    );
    assert_eq!(
        some(bootstrapped.apple(), "Apple fields").bootstrap_token,
        Some(vec![7, 8])
    );

    let woken = some(
        ok(depot
            .device_change(&tenant, &first.id, DeviceChange::Woken, now3)
            .await),
        "woken device",
    );
    assert_eq!(
        some(woken.apple(), "Apple fields").last_woken_at,
        Some(now3)
    );

    let cleared = some(
        ok(depot
            .device_change(&tenant, &first.id, DeviceChange::ClearPush, now3)
            .await),
        "cleared device",
    );
    let cleared_apple = some(cleared.apple(), "Apple fields");
    assert_eq!(cleared_apple.topic, None);
    assert_eq!(cleared_apple.push(), None);
    assert_eq!(cleared_apple.unlock_token, Some(vec![9, 9, 9]));
    let second = apple_authenticated_as(
        depot,
        &tenant,
        DeviceId::from_label("apple-dev-2"),
        AppleAuthenticateInput {
            udid: "UDID-APPLE-2".to_owned(),
            certificate_id: CertificateId::from_label("cert-other"),
            tenant_max_devices: None,
            device_name: Some("Alice Café iPhone".to_owned()),
            model: Some("iPhone15,2".to_owned()),
            model_identifier: None,
            product_name: Some("iPhone".to_owned()),
            os_version: Some("18.0".to_owned()),
            build_version: None,
            serial_number: Some("SER-ABC".to_owned()),
            now: now2,
        },
    )
    .await;
    assert_eq!(second.id, DeviceId::from_label("apple-dev-2"));
    assert_eq!(second.state, DeviceState::Enrolling);
    assert_eq!(ok(depot.tenant_enrolled_device_count(&tenant).await), 2);

    let page1 = ok(depot
        .device_list_all(
            &tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Apple),
                mode: None,
                state: None,
                search: None,
                limit: 1,
                cursor: None,
            },
        )
        .await);
    assert_eq!(page1.items.len(), 1);
    assert_eq!(page1.items[0].id, DeviceId::from_label("apple-dev-1"));
    assert_eq!(page1.next_cursor, Some(DeviceId::from_label("apple-dev-1")));
    let page2 = ok(depot
        .device_list_all(
            &tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Apple),
                mode: None,
                state: None,
                search: None,
                limit: 1,
                cursor: page1.next_cursor.clone(),
            },
        )
        .await);
    assert_eq!(page2.items.len(), 1);
    assert_eq!(page2.items[0].id, DeviceId::from_label("apple-dev-2"));
    assert_eq!(page2.next_cursor, None);

    for (search, expected) in [
        ("aLiCe", "apple-dev-2"),
        ("ser-abc", "apple-dev-2"),
        ("CAFÉ", "apple-dev-2"),
    ] {
        let found = ok(depot
            .device_list_all(
                &tenant,
                DeviceListFilter {
                    platform: Some(DevicePlatform::Apple),
                    mode: None,
                    state: None,
                    search: Some(search.to_owned()),
                    limit: 10,
                    cursor: None,
                },
            )
            .await);
        assert_eq!(found.items.len(), 1, "search {search}");
        assert_eq!(found.items[0].id, DeviceId::from_label(expected));
    }
    let enrolling = ok(depot
        .device_list_all(
            &tenant,
            DeviceListFilter {
                platform: Some(DevicePlatform::Apple),
                mode: None,
                state: Some(DeviceState::Enrolling),
                search: None,
                limit: 10,
                cursor: None,
            },
        )
        .await);
    assert_eq!(enrolling.items.len(), 1);
    assert_eq!(enrolling.items[0].id, DeviceId::from_label("apple-dev-2"));

    let now7 = now.add_minutes(7);
    let unenrolling = some(
        ok(depot
            .device_lifecycle(&tenant, &first.id, DeviceEvent::StartUnenroll, now7)
            .await),
        "unenrolling device",
    );
    assert_eq!(unenrolling.state, DeviceState::Unenrolling);
    assert_eq!(unenrolling.unenroll_resume, Some(Resume::Enrolled));
    let now8 = now.add_minutes(8);
    let unenrolled = some(
        ok(depot
            .device_lifecycle(&tenant, &first.id, DeviceEvent::UnenrollCompleted, now8)
            .await),
        "unenrolled device",
    );
    assert_eq!(unenrolled.state, DeviceState::Unenrolled);
    assert_eq!(unenrolled.unenroll_resume, None);
    assert_eq!(
        ok(depot
            .device_lifecycle(&tenant, &first.id, DeviceEvent::Revoke, now8)
            .await),
        None
    );
    let checked_out = some(
        ok(depot
            .apple_device_checkout(&device_grant(&tenant, &second), now8)
            .await),
        "checked out device",
    );
    assert_eq!(checked_out.state, DeviceState::Unenrolled);
    assert_eq!(checked_out.last_check_in_at, Some(now8));
    assert_eq!(some(checked_out.apple(), "Apple fields").push(), None);
    assert_eq!(
        some(
            ok(depot
                .apple_certificate_get(&tenant, &CertificateId::from_label("cert-other"))
                .await),
            "checked out certificate",
        )
        .revoked_at,
        Some(now8)
    );
    assert_eq!(ok(depot.tenant_enrolled_device_count(&tenant).await), 0);
    let now9 = now.add_minutes(9);
    let reauthenticated = apple_authenticated(
        depot,
        &tenant,
        AppleAuthenticateInput {
            udid: "UDID-APPLE-1".to_owned(),
            certificate_id: CertificateId::from_label("cert-reenroll"),
            tenant_max_devices: None,
            device_name: Some("Bob iPad 2".to_owned()),
            model: Some("iPad14,3".to_owned()),
            model_identifier: None,
            product_name: None,
            os_version: Some("18.2".to_owned()),
            build_version: None,
            serial_number: Some("SER-ONE".to_owned()),
            now: now9,
        },
    )
    .await;
    assert_eq!(reauthenticated.id, DeviceId::from_label("apple-dev-1"));
    assert_eq!(reauthenticated.state, DeviceState::Enrolling);
    assert_eq!(reauthenticated.enrolled_at, now9);
    assert_eq!(reauthenticated.last_check_in_at, Some(now9));
    assert_eq!(reauthenticated.manifest_token, None);
    let reauthenticated_apple = some(reauthenticated.apple(), "Apple fields");
    assert_eq!(
        reauthenticated_apple.certificate_id,
        Some(CertificateId::from_label("cert-reenroll"))
    );
    assert_eq!(reauthenticated_apple.topic, None);
    assert_eq!(reauthenticated_apple.push(), None);
    assert_eq!(reauthenticated_apple.unlock_token, None);
    assert_eq!(reauthenticated_apple.bootstrap_token, None);
    assert_eq!(
        reauthenticated_apple.facts,
        AppleFacts {
            device_name: Some("Bob iPad 2".to_owned()),
            model: Some("iPad14,3".to_owned()),
            os_version: Some("18.2".to_owned()),
            serial_number: Some("SER-ONE".to_owned()),
            ..AppleFacts::default()
        }
    );
    let checked_out1 = some(
        ok(depot
            .apple_device_checkout(&device_grant(&tenant, &first), now.add_minutes(10))
            .await),
        "checked out first device",
    );
    assert_eq!(checked_out1.state, DeviceState::Unenrolled);

    let channel_time = now.add_minutes(20);
    let channel = ok(depot
        .apple_user_channel_upsert(
            &device_grant(&tenant, &reauthenticated),
            NewAppleUserChannel {
                user_id: "user-1".to_owned(),
                user_short_name: Some("bob".to_owned()),
                user_long_name: Some("Bob iPad".to_owned()),
                topic: Some("com.apple.mgmt.User.topic".to_owned()),
                push_token: Some(vec![5, 6]),
                push_magic: Some("user-magic".to_owned()),
                configured: false,
                now: channel_time,
            },
        )
        .await);
    assert_eq!(channel.tenant_id, tenant);
    assert_eq!(channel.device_id, DeviceId::from_label("apple-dev-1"));
    assert_eq!(channel.user_id, "user-1");
    assert_eq!(channel.user_short_name, Some("bob".to_owned()));
    assert_eq!(channel.user_long_name, Some("Bob iPad".to_owned()));
    assert_eq!(channel.topic, Some("com.apple.mgmt.User.topic".to_owned()));
    assert_eq!(channel.push_token, Some(vec![5, 6]));
    assert_eq!(channel.push_magic, Some("user-magic".to_owned()));
    assert!(!channel.configured);
    assert_eq!(channel.created_at, channel_time);
    assert_eq!(channel.updated_at, channel_time);
    let channel_time2 = channel_time.add_minutes(1);
    let updated_channel = ok(depot
        .apple_user_channel_upsert(
            &device_grant(&tenant, &reauthenticated),
            NewAppleUserChannel {
                user_id: "user-1".to_owned(),
                user_short_name: Some("bobby".to_owned()),
                user_long_name: Some("Bob iPad 2".to_owned()),
                topic: Some("com.apple.mgmt.User.topic2".to_owned()),
                push_token: Some(vec![5, 6, 7]),
                push_magic: Some("user-magic-2".to_owned()),
                configured: true,
                now: channel_time2,
            },
        )
        .await);
    assert_eq!(updated_channel.created_at, channel_time);
    assert_eq!(updated_channel.updated_at, channel_time2);
    assert_eq!(updated_channel.user_short_name, Some("bobby".to_owned()));
    assert_eq!(
        updated_channel.user_long_name,
        Some("Bob iPad 2".to_owned())
    );
    assert_eq!(
        updated_channel.topic,
        Some("com.apple.mgmt.User.topic2".to_owned())
    );
    assert_eq!(updated_channel.push_token, Some(vec![5, 6, 7]));
    assert_eq!(updated_channel.push_magic, Some("user-magic-2".to_owned()));
    assert!(updated_channel.configured);
    ok(depot
        .apple_user_channel_upsert(
            &device_grant(&tenant, &reauthenticated),
            NewAppleUserChannel {
                user_id: "user-2".to_owned(),
                user_short_name: Some("alice".to_owned()),
                user_long_name: None,
                topic: None,
                push_token: None,
                push_magic: None,
                configured: false,
                now: channel_time2,
            },
        )
        .await);
    let channels = ok(depot
        .apple_user_channel_list(&tenant, &DeviceId::from_label("apple-dev-1"))
        .await);
    assert_eq!(channels.len(), 2);
    assert_eq!(channels[0].user_id, "user-1");
    assert_eq!(channels[1].user_id, "user-2");
    assert!(ok(depot
        .apple_user_channel_clear_push(&tenant, &DeviceId::from_label("apple-dev-1"), "user-1")
        .await));
    let cleared_channel = some(
        ok(depot
            .apple_user_channel_list(&tenant, &DeviceId::from_label("apple-dev-1"))
            .await)
        .into_iter()
        .find(|channel| channel.user_id == "user-1"),
        "cleared channel",
    );
    assert_eq!(cleared_channel.topic, None);
    assert_eq!(cleared_channel.push_token, None);
    assert_eq!(cleared_channel.push_magic, None);
    assert!(cleared_channel.configured);
    assert!(!ok(depot
        .apple_user_channel_clear_push(&tenant, &DeviceId::from_label("apple-dev-1"), "missing")
        .await));
}

pub(crate) async fn test_apple_unenroll_revert_resumes_prior_state(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Apple Revert").await;
    let now = test_now();
    let device = apple_authenticated(
        depot,
        &tenant,
        apple_input("UDID-REVERT", &unique_certificate(), now),
    )
    .await;
    let unenrolling = some(
        ok(depot
            .device_lifecycle(&tenant, &device.id, DeviceEvent::StartUnenroll, now)
            .await),
        "unenrolling device",
    );
    assert_eq!(unenrolling.unenroll_resume, Some(Resume::Enrolling));
    let reverted = some(
        ok(depot
            .device_lifecycle(&tenant, &device.id, DeviceEvent::UnenrollReverted, now)
            .await),
        "reverted device",
    );
    assert_eq!(reverted.state, DeviceState::Enrolling);
    assert_eq!(reverted.unenroll_resume, None);
}

pub(crate) async fn test_apple_ca_certs(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Apple CA").await;
    let now = apple_timestamp("2026-03-03T00:00:00Z");
    assert_eq!(ok(depot.apple_ca_current(&tenant).await), None);
    assert!(ok(depot.apple_ca_history(&tenant).await).is_empty());

    let first = ok(depot
        .apple_ca_add(NewAppleCa {
            tenant_id: tenant.clone(),
            issuer_id: "issuer-1".to_owned(),
            generation: 1,
            cert_pem: "-----BEGIN CERTIFICATE-----\nca1\n-----END CERTIFICATE-----".to_owned(),
            key_storage_key: "apple-ca-key-1".to_owned(),
            created_at: now,
            not_after: now.add_days(365),
        })
        .await);
    assert_eq!(first.generation, 1);
    assert_eq!(
        ok(depot.apple_ca_current(&tenant).await),
        Some(first.clone())
    );

    let now2 = now.add_days(30);
    let second = ok(depot
        .apple_ca_add(NewAppleCa {
            tenant_id: tenant.clone(),
            issuer_id: "issuer-2".to_owned(),
            generation: 2,
            cert_pem: "-----BEGIN CERTIFICATE-----\nca2\n-----END CERTIFICATE-----".to_owned(),
            key_storage_key: "apple-ca-key-2".to_owned(),
            created_at: now2,
            not_after: now2.add_days(365),
        })
        .await);
    assert_eq!(second.generation, 2);
    assert_eq!(
        ok(depot.apple_ca_current(&tenant).await),
        Some(second.clone())
    );
    assert!(
        depot
            .apple_ca_add(NewAppleCa {
                tenant_id: tenant.clone(),
                issuer_id: "issuer-3".to_owned(),
                generation: 2,
                cert_pem: "ca3".to_owned(),
                key_storage_key: "apple-ca-key-3".to_owned(),
                created_at: now2,
                not_after: now2.add_days(365),
            })
            .await
            .is_err()
    );
    assert_eq!(
        ok(depot.apple_ca_current(&tenant).await),
        Some(second.clone())
    );
    let history = ok(depot.apple_ca_history(&tenant).await);
    assert_eq!(history, vec![second, first]);

    let serial = format!("apple-cert-serial-{}", new_id::<TenantId>());
    let certificate = ok(depot
        .apple_certificate_create(NewAppleIssuedCertificate {
            id: CertificateId::from_label("apple-cert-1"),
            tenant_id: tenant.clone(),
            device_id: Some(DeviceId::from_label("apple-device-a")),
            serial: serial.clone(),
            issuer_id: "issuer-2".to_owned(),
            certificate_chain_pem: "-----BEGIN CERTIFICATE-----\ndev\n-----END CERTIFICATE-----"
                .to_owned(),
            issued_at: now2,
            expires_at: now2.add_days(90),
            binding: apple_binding(),
        })
        .await);
    assert_eq!(
        certificate.device_id,
        Some(DeviceId::from_label("apple-device-a"))
    );
    assert_eq!(certificate.revoked_at, None);
    assert_eq!(
        ok(depot.apple_certificate_find_by_serial(&serial).await),
        Some(certificate.clone())
    );
    assert_eq!(
        ok(depot
            .apple_certificate_find_by_serial("missing-serial")
            .await),
        None
    );
    assert_eq!(
        ok(depot
            .apple_certificate_get(&tenant, &CertificateId::from_label("apple-cert-1"))
            .await),
        Some(certificate.clone())
    );
    assert_eq!(
        ok(depot
            .apple_certificate_get(&tenant, &CertificateId::from_label("missing"))
            .await),
        None
    );
}

pub(crate) fn apple_command_device_input(udid: &str, now: Timestamp) -> AppleAuthenticateInput {
    AppleAuthenticateInput {
        udid: udid.to_owned(),
        certificate_id: CertificateId::from_label(&format!("cert-{udid}")),
        tenant_max_devices: None,
        device_name: None,
        model: None,
        model_identifier: None,
        product_name: None,
        os_version: None,
        build_version: None,
        serial_number: None,
        now,
    }
}

pub(crate) fn internal_command(id: &str, requested_at: Timestamp) -> NewDeviceCommand {
    NewDeviceCommand {
        id: CommandId::from_label(id),
        action_type: CommandKind::DeviceInformation,
        parameters: "{}".to_owned(),
        encrypted_secret: None,
        requested_at,
    }
}

pub(crate) async fn test_apple_commands(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Apple Commands").await;
    let actor = actor_for(email("apple-commands-actor"));
    let now = apple_timestamp("2026-03-04T00:00:00Z");
    let device = apple_authenticated_as(
        depot,
        &tenant,
        DeviceId::from_label("apple-UDID-COMMANDS"),
        apple_command_device_input("UDID-COMMANDS", now),
    )
    .await;
    let other = apple_authenticated_as(
        depot,
        &tenant,
        DeviceId::from_label("apple-UDID-OTHER"),
        apple_command_device_input("UDID-OTHER", now),
    )
    .await;
    let device_id = device.id.clone();

    assert!(matches!(
        ok(request_action(
            depot,
            &tenant,
            &device_id,
            "apple-cmd-1",
            "restart",
            now,
            &actor
        )
        .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    assert!(matches!(
        ok(depot
            .device_command_queue(
                &device_grant(&tenant, &device),
                internal_command("apple-cmd-2", now.add_seconds(1))
            )
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    assert!(matches!(
        ok(request_action(
            depot,
            &tenant,
            &device_id,
            "apple-sync",
            "sync",
            now.add_seconds(2),
            &actor
        )
        .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    let listed: Vec<CommandId> = ok(depot
        .device_action_list(&bound_read(depot, &tenant, &device_id).await)
        .await)
    .into_iter()
    .map(|action| action.id)
    .collect();
    assert_eq!(
        listed,
        [
            CommandId::from_label("apple-cmd-1"),
            CommandId::from_label("apple-sync")
        ]
    );

    let now2 = now.add_minutes(1);
    let first = some(
        ok(depot
            .apple_command_report(
                &device_grant(&tenant, &device),
                poll_report(AppleStatus::Idle),
                now2,
            )
            .await),
        "first delivered command",
    );
    assert_eq!(first.id, CommandId::from_label("apple-cmd-1"));
    assert_eq!(first.state, CommandState::Delivered);
    assert_eq!(first.delivered_at, Some(now2));
    assert_eq!(
        ok(depot
            .apple_command_report(
                &device_grant(&tenant, &device),
                poll_report(AppleStatus::Idle),
                now2
            )
            .await)
        .map(|command| command.id),
        Some(CommandId::from_label("apple-cmd-1"))
    );

    let now3 = now.add_minutes(2);
    assert!(
        answer_apple_command(
            depot,
            &tenant,
            &other,
            &CommandId::from_label("apple-cmd-2"),
            AppleStatus::Acknowledged,
            None,
            now3
        )
        .await
        .is_none()
    );
    assert!(
        answer_apple_command(
            depot,
            &tenant,
            &device,
            &CommandId::from_label("apple-cmd-1"),
            AppleStatus::Acknowledged,
            Some("{\"ok\":true}".to_owned()),
            now3
        )
        .await
        .is_some()
    );
    assert!(
        answer_apple_command(
            depot,
            &tenant,
            &device,
            &CommandId::from_label("apple-cmd-1"),
            AppleStatus::Acknowledged,
            None,
            now3
        )
        .await
        .is_none()
    );
    assert!(
        answer_apple_command(
            depot,
            &tenant,
            &device,
            &CommandId::from_label("missing"),
            AppleStatus::Acknowledged,
            None,
            now3
        )
        .await
        .is_none()
    );

    assert_eq!(
        ok(depot
            .apple_command_report(
                &device_grant(&tenant, &device),
                poll_report(AppleStatus::Idle),
                now3
            )
            .await)
        .map(|command| command.id),
        Some(CommandId::from_label("apple-cmd-2"))
    );

    let done = some(
        ok(depot
            .device_action_get(
                &bound_read(depot, &tenant, &device_id).await,
                &CommandId::from_label("apple-cmd-1"),
            )
            .await),
        "finished command",
    );
    assert_eq!(done.state, CommandState::Completed);
    assert_eq!(done.completed_at, Some(now3));
    assert_eq!(done.result, Some("{\"ok\":true}".to_owned()));
    let pending = some(
        ok(depot
            .device_action_get(
                &bound_read(depot, &tenant, &device_id).await,
                &CommandId::from_label("apple-cmd-2"),
            )
            .await),
        "pending command",
    );
    assert_eq!(pending.state, CommandState::Delivered);
}

pub(crate) async fn test_apple_command_not_now(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Apple Command NotNow").await;
    let actor = actor_for(email("notnow-actor"));
    let now = test_now();
    let device = apple_authenticated_as(
        depot,
        &tenant,
        DeviceId::from_label("apple-UDID-NOTNOW"),
        apple_command_device_input("UDID-NOTNOW", now),
    )
    .await;
    let device_id = device.id.clone();
    assert!(matches!(
        ok(request_action(
            depot,
            &tenant,
            &device_id,
            "act-apple-notnow",
            "restart",
            now,
            &actor
        )
        .await),
        DeviceActionCreateOutcome::Created(_)
    ));

    let delivered = some(
        ok(depot
            .apple_command_report(
                &device_grant(&tenant, &device),
                poll_report(AppleStatus::Idle),
                now.add_seconds(1),
            )
            .await),
        "initial delivery",
    );
    assert_eq!(delivered.state, CommandState::Delivered);

    assert!(
        answer_apple_command(
            depot,
            &tenant,
            &device,
            &CommandId::from_label("act-apple-notnow"),
            AppleStatus::NotNow,
            Some("[]".to_owned()),
            now.add_seconds(2)
        )
        .await
        .is_some()
    );
    let deferred = some(
        ok(depot
            .device_action_get(
                &bound_read(depot, &tenant, &device_id).await,
                &CommandId::from_label("act-apple-notnow"),
            )
            .await),
        "deferred action",
    );
    assert_eq!(deferred.state, CommandState::Deferred);
    assert_eq!(deferred.delivered_at, Some(now.add_seconds(1)));
    assert_eq!(deferred.acknowledged_at, None);
    assert_eq!(deferred.result, None);

    let redelivered = some(
        ok(depot
            .apple_command_report(
                &device_grant(&tenant, &device),
                poll_report(AppleStatus::Idle),
                now.add_seconds(3),
            )
            .await),
        "redelivered command",
    );
    assert_eq!(redelivered.id, CommandId::from_label("act-apple-notnow"));
    assert_eq!(redelivered.state, CommandState::Delivered);
    assert_eq!(redelivered.delivered_at, Some(now.add_seconds(3)));

    assert!(
        answer_apple_command(
            depot,
            &tenant,
            &device,
            &CommandId::from_label("act-apple-notnow"),
            AppleStatus::Acknowledged,
            Some("{}".to_owned()),
            now.add_seconds(4)
        )
        .await
        .is_some()
    );
    let completed = some(
        ok(depot
            .device_action_get(
                &bound_read(depot, &tenant, &device_id).await,
                &CommandId::from_label("act-apple-notnow"),
            )
            .await),
        "completed action",
    );
    assert_eq!(completed.state, CommandState::Completed);
    assert_eq!(completed.acknowledged_at, Some(now.add_seconds(4)));
    assert_eq!(completed.completed_at, Some(now.add_seconds(4)));
    assert_eq!(completed.failed_at, None);

    assert!(matches!(
        ok(request_action(
            depot,
            &tenant,
            &device_id,
            "act-apple-notnow-cancel",
            "restart",
            now.add_seconds(5),
            &actor
        )
        .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    some(
        ok(depot
            .apple_command_report(
                &device_grant(&tenant, &device),
                poll_report(AppleStatus::Idle),
                now.add_seconds(6),
            )
            .await),
        "delivery before the not-now answer",
    );
    assert!(
        answer_apple_command(
            depot,
            &tenant,
            &device,
            &CommandId::from_label("act-apple-notnow-cancel"),
            AppleStatus::NotNow,
            None,
            now.add_seconds(7)
        )
        .await
        .is_some()
    );
    assert!(matches!(
        ok(depot
            .device_action_cancel(
                &bound_manage(depot, &tenant, &device_id).await,
                &CommandId::from_label("act-apple-notnow-cancel"),
                now.add_seconds(8)
            )
            .await),
        DeviceActionCancelOutcome::Cancelled(_)
    ));
    assert!(
        ok(depot
            .apple_command_report(
                &device_grant(&tenant, &device),
                poll_report(AppleStatus::Idle),
                now.add_seconds(9)
            )
            .await)
        .is_none()
    );
}

pub(crate) async fn test_apple_command_cancel_after_delivery(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Apple Command Cancel").await;
    let actor = actor_for(email("apple-cancel-actor"));
    let now = test_now();
    let device = apple_authenticated_as(
        depot,
        &tenant,
        DeviceId::from_label("apple-UDID-CANCEL"),
        apple_command_device_input("UDID-CANCEL", now),
    )
    .await;
    let device_id = device.id.clone();
    assert!(matches!(
        ok(request_action(
            depot,
            &tenant,
            &device_id,
            "act-apple-late",
            "restart",
            now,
            &actor
        )
        .await),
        DeviceActionCreateOutcome::Created(_)
    ));

    let delivered = some(
        ok(depot
            .apple_command_report(
                &device_grant(&tenant, &device),
                poll_report(AppleStatus::Idle),
                now.add_seconds(1),
            )
            .await),
        "initial delivery",
    );
    assert_eq!(delivered.id, CommandId::from_label("act-apple-late"));
    assert_eq!(delivered.state, CommandState::Delivered);
    assert!(
        answer_apple_command(
            depot,
            &tenant,
            &device,
            &CommandId::from_label("act-apple-late"),
            AppleStatus::NotNow,
            Some("[]".to_owned()),
            now.add_seconds(2)
        )
        .await
        .is_some()
    );
    assert!(
        ok(depot
            .apple_command_report(
                &device_grant(&tenant, &device),
                poll_report(AppleStatus::NotNow),
                now.add_seconds(3)
            )
            .await)
        .is_none()
    );
    let resent = some(
        ok(depot
            .apple_command_report(
                &device_grant(&tenant, &device),
                poll_report(AppleStatus::Idle),
                now.add_seconds(4),
            )
            .await),
        "resent after NotNow",
    );
    assert_eq!(resent.id, CommandId::from_label("act-apple-late"));
    assert_eq!(resent.state, CommandState::Delivered);

    assert!(matches!(
        ok(depot
            .device_action_cancel(
                &bound_manage(depot, &tenant, &device_id).await,
                &CommandId::from_label("act-apple-late"),
                now.add_seconds(5),
            )
            .await),
        DeviceActionCancelOutcome::Cancelled(_)
    ));
    let cancelled = some(
        ok(depot
            .device_action_get(
                &bound_read(depot, &tenant, &device_id).await,
                &CommandId::from_label("act-apple-late"),
            )
            .await),
        "cancelled action",
    );
    assert_eq!(cancelled.state, CommandState::Cancelled);
    assert_eq!(cancelled.cancelled_at, Some(now.add_seconds(5)));
    assert!(
        ok(depot
            .apple_command_report(
                &device_grant(&tenant, &device),
                poll_report(AppleStatus::Idle),
                now.add_seconds(6)
            )
            .await)
        .is_none()
    );

    assert!(
        answer_apple_command(
            depot,
            &tenant,
            &device,
            &CommandId::from_label("act-apple-late"),
            AppleStatus::Acknowledged,
            Some("{}".to_owned()),
            now.add_seconds(7)
        )
        .await
        .is_some()
    );
    let healed = some(
        ok(depot
            .device_action_get(
                &bound_read(depot, &tenant, &device_id).await,
                &CommandId::from_label("act-apple-late"),
            )
            .await),
        "healed action",
    );
    assert_eq!(healed.state, CommandState::Completed);
    assert_eq!(healed.completed_at, Some(now.add_seconds(7)));
    assert_eq!(healed.cancelled_at, Some(now.add_seconds(5)));
}

pub(crate) async fn test_apple_apns_requests(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Apple APNs").await;
    let now = apple_timestamp("2026-03-05T00:00:00Z");
    let creator = account(&email("apple-apns-creator"));
    let created = ok(depot
        .apple_apns_request_create(
            &grant_as::<ApnsWrite>(&tenant, &creator),
            NewAppleApnsRequest {
                id: ApnsId::from_label("apple-apns-1"),
                apple_id: "apple-id-1".to_owned(),
                encrypted_key: "encrypted-key".to_owned(),
                csr_der: vec![0x30, 0x82, 0x01],
                plist: vec![0x42],
                created_at: now,
            },
        )
        .await);
    assert_eq!(
        created.state,
        ApnsState::Signed {
            csr_der: vec![0x30, 0x82, 0x01],
            plist: vec![0x42],
        }
    );
    assert_eq!(created.created_by, creator);
    assert_eq!(
        ok(depot.apple_apns_request_list(&tenant).await),
        vec![created.clone()]
    );

    let importer = account(&email("apple-apns-importer"));
    let certificate = ApnsCertificate {
        certificate_pem: "-----BEGIN CERTIFICATE-----".to_owned(),
        topic: "com.apple.mgmt.External.topic".to_owned(),
        fingerprint: "fingerprint-1".to_owned(),
        not_before: now.add_days(-1),
        not_after: now.add_days(364),
        imported_by: importer.clone(),
        imported_at: now.add_minutes(3),
    };
    assert_eq!(
        ok(depot
            .apple_apns_import(
                &grant_as::<ApnsWrite>(&tenant, &importer),
                ApnsImportSource::Pending {
                    id: ApnsId::from_label("missing")
                },
                certificate.clone(),
            )
            .await),
        None
    );
    assert_eq!(
        ok(depot
            .apple_apns_import(
                &grant_as::<ApnsWrite>(&new_id::<TenantId>(), &creator),
                ApnsImportSource::Pending {
                    id: ApnsId::from_label("apple-apns-1")
                },
                certificate.clone(),
            )
            .await),
        None
    );
    let imported = some(
        ok(depot
            .apple_apns_import(
                &grant_as::<ApnsWrite>(&tenant, &importer),
                ApnsImportSource::Pending {
                    id: ApnsId::from_label("apple-apns-1"),
                },
                certificate.clone(),
            )
            .await),
        "imported APNs request",
    );
    assert_eq!(imported.id, ApnsId::from_label("apple-apns-1"));
    assert_eq!(imported.state, ApnsState::Imported(certificate.clone()));
    assert_eq!(
        ok(depot
            .apple_apns_import(
                &grant_as::<ApnsWrite>(&tenant, &importer),
                ApnsImportSource::Pending {
                    id: ApnsId::from_label("apple-apns-1")
                },
                certificate.clone(),
            )
            .await),
        None,
        "an imported request can't be imported again"
    );

    let own_key = ok(depot
        .apple_apns_import(
            &grant_as::<ApnsWrite>(&tenant, &importer),
            ApnsImportSource::OwnKey {
                id: ApnsId::from_label("apple-apns-2"),
                apple_id: "apple-id-2".to_owned(),
                encrypted_key: "encrypted-key-2".to_owned(),
                created_at: now.add_minutes(1),
            },
            ApnsCertificate {
                imported_at: now.add_minutes(4),
                ..certificate.clone()
            },
        )
        .await);
    let own_key = some(own_key, "own-key APNs request");
    assert_eq!(
        own_key.state,
        ApnsState::Imported(ApnsCertificate {
            imported_at: now.add_minutes(4),
            ..certificate
        })
    );

    let listed = ok(depot.apple_apns_request_list(&tenant).await);
    assert_eq!(listed, vec![own_key, imported]);
}

async fn audit_newest_first(depot: &Depot, tenant: &TenantId) -> Vec<AuditEvent> {
    ok(depot.audit_list(tenant, &AuditFilter::All, None, 500).await).items
}

/// The events recorded since `mark` events were, oldest first, and moves `mark` past them.
async fn take_new(depot: &Depot, tenant: &TenantId, mark: &mut usize) -> Vec<AuditEvent> {
    let mut events = audit_newest_first(depot, tenant).await;
    let fresh = events.len() - *mark;
    events.truncate(fresh);
    events.reverse();
    *mark += fresh;
    events
}

fn kinds(events: &[AuditEvent]) -> Vec<String> {
    let mut kinds: Vec<String> = events
        .iter()
        .map(|event| event.data.kind().as_str().to_owned())
        .collect();
    kinds.sort();
    kinds
}

pub(crate) async fn test_apple_checkin_audit(depot: &Depot) {
    let tenant = create_test_tenant(depot, "Apple Check-in Audit").await;
    let now = apple_timestamp("2026-03-06T00:00:00Z");
    let certificate = unique_certificate();
    let mut mark = audit_newest_first(depot, &tenant).await.len();

    let device =
        apple_authenticated(depot, &tenant, apple_input("UDID-AUDIT", &certificate, now)).await;
    let events = take_new(depot, &tenant, &mut mark).await;
    assert_eq!(
        kinds(&events),
        ["device.checkin", "device.enrolled"].map(str::to_owned)
    );
    assert!(
        events
            .iter()
            .all(|event| matches!(event.actor, AuditActor::Device { .. }))
    );

    let grant = device_grant(&tenant, &device);
    ok(depot
        .apple_device_token_update(
            &grant,
            AppleTokenUpdateInput {
                topic: "com.apple.mgmt.External.topic".to_owned(),
                token: vec![1, 2, 3, 4],
                push_magic: "magic-1".to_owned(),
                unlock_token: None,
                awaiting_configuration: None,
                now: now.add_minutes(1),
            },
        )
        .await);
    let events = take_new(depot, &tenant, &mut mark).await;
    assert_eq!(kinds(&events), ["device.checkin"].map(str::to_owned));
    assert!(matches!(
        events[0].data,
        AuditData::DeviceCheckin {
            message: CheckinMessage::AppleTokenUpdate,
            ..
        }
    ));

    let status = CheckinMessage::AppleDeclarativeManagement {
        endpoint: "status".to_owned(),
    };
    let facts = AppleFacts {
        supervised: Some(true),
        ..some(device.apple(), "Apple fields").facts.clone()
    };
    ok(depot
        .apple_device_change(
            &grant,
            status.clone(),
            DeviceChange::AppleFacts(facts.clone()),
            Vec::new(),
            now.add_minutes(2),
        )
        .await);
    let events = take_new(depot, &tenant, &mut mark).await;
    assert_eq!(
        kinds(&events),
        ["device.checkin", "device.sync"].map(str::to_owned)
    );
    assert!(events.iter().any(|event| matches!(
        &event.data,
        AuditData::DeviceSync { applied: 0, facts: changes, .. } if changes.len() == 1
    )));

    ok(depot
        .apple_device_change(
            &grant,
            status.clone(),
            DeviceChange::AppleFacts(facts.clone()),
            Vec::new(),
            now.add_minutes(2),
        )
        .await);
    let events = take_new(depot, &tenant, &mut mark).await;
    assert_eq!(kinds(&events), ["device.checkin"].map(str::to_owned));

    let declaration = DeclarationChange {
        identifier: "decl-1".to_owned(),
        server_token: Some("token-1".to_owned()),
        active: Some(true),
        valid: Some("valid".to_owned()),
        reasons: Vec::new(),
    };
    ok(depot
        .apple_device_change(
            &grant,
            status.clone(),
            DeviceChange::AppleFacts(facts.clone()),
            vec![declaration],
            now.add_minutes(3),
        )
        .await);
    let events = take_new(depot, &tenant, &mut mark).await;
    assert_eq!(
        kinds(&events),
        ["device.checkin", "device.declaration_status"].map(str::to_owned)
    );
    assert!(events.iter().any(|event| matches!(
        &event.data,
        AuditData::DeviceDeclarationStatus { changes, .. }
            if changes.len() == 1 && changes[0].identifier == "decl-1"
    )));

    let command = CommandId::from_label("audit-command-1");
    assert!(matches!(
        ok(depot
            .device_command_queue(
                &grant,
                NewDeviceCommand {
                    id: command.clone(),
                    action_type: CommandKind::DeviceInformation,
                    parameters: "{}".to_owned(),
                    encrypted_secret: None,
                    requested_at: now.add_minutes(4),
                },
            )
            .await),
        DeviceActionCreateOutcome::Created(_)
    ));
    assert!(take_new(depot, &tenant, &mut mark).await.is_empty());
    let delivered = some(
        ok(depot
            .apple_command_report(&grant, poll_report(AppleStatus::Idle), now.add_minutes(5))
            .await),
        "delivered command",
    );
    assert_eq!(delivered.id, command);
    let events = take_new(depot, &tenant, &mut mark).await;
    assert_eq!(
        kinds(&events),
        ["device.checkin", "device.command_delivered"].map(str::to_owned)
    );

    let errors = vec![DeviceError {
        domain: Some("MCMDMErrorDomain".to_owned()),
        code: Some("12".to_owned()),
        message: "boom".to_owned(),
    }];
    ok(depot
        .apple_command_report(
            &grant,
            AppleCommandReport {
                checkin: CheckinMessage::AppleOther {
                    message_type: "CommandResults".to_owned(),
                },
                facts: None,
                command: Some(command.clone()),
                status: AppleStatus::Error,
                result: Some("boom".to_owned()),
                errors: errors.clone(),
            },
            now.add_minutes(6),
        )
        .await);
    let events = take_new(depot, &tenant, &mut mark).await;
    assert_eq!(
        kinds(&events),
        ["device.checkin", "device.command_result"].map(str::to_owned)
    );
    assert!(events.iter().any(|event| matches!(
        &event.data,
        AuditData::DeviceCommandResult { errors: recorded, .. } if *recorded == errors
    )));

    ok(depot
        .apple_device_checkout(&grant, now.add_minutes(7))
        .await);
    let events = take_new(depot, &tenant, &mut mark).await;
    assert_eq!(
        kinds(&events),
        ["device.checkin", "device.unenrolled"].map(str::to_owned)
    );

    let creator = account(&email("audit-apns-creator"));
    let apns = grant_as::<ApnsWrite>(&tenant, &creator);
    let request = ApnsId::from_label("audit-apns-1");
    ok(depot
        .apple_apns_request_create(
            &apns,
            NewAppleApnsRequest {
                id: request.clone(),
                apple_id: "apple-id".to_owned(),
                encrypted_key: "encrypted".to_owned(),
                csr_der: vec![0x30],
                plist: vec![0x31],
                created_at: now.add_minutes(8),
            },
        )
        .await);
    let events = take_new(depot, &tenant, &mut mark).await;
    assert_eq!(kinds(&events), ["apns.request_started"].map(str::to_owned));

    ok(depot
        .apple_apns_import(
            &apns,
            ApnsImportSource::Pending { id: request },
            ApnsCertificate {
                certificate_pem: "-----BEGIN CERTIFICATE-----".to_owned(),
                topic: "com.apple.mgmt.External.topic".to_owned(),
                fingerprint: "fingerprint-audit".to_owned(),
                not_before: now.add_days(-1),
                not_after: now.add_days(364),
                imported_by: creator,
                imported_at: now.add_minutes(9),
            },
        )
        .await);
    let events = take_new(depot, &tenant, &mut mark).await;
    assert_eq!(
        kinds(&events),
        ["apns.certificate_imported"].map(str::to_owned)
    );
}

pub(crate) async fn test_apple_purge(depot: &Depot) {
    let owner = email("apple-purge-owner");
    let tenant = new_id::<TenantId>();
    let now = test_now();
    create_tenant(depot, &tenant, "Apple Purge", &owner).await;

    let certificate = ok(depot
        .apple_certificate_create(NewAppleIssuedCertificate {
            id: CertificateId::from_label("apple-purge-cert"),
            tenant_id: tenant.clone(),
            device_id: None,
            serial: format!("apple-purge-serial-{}", new_id::<TenantId>()),
            issuer_id: "apple-purge-issuer".to_owned(),
            certificate_chain_pem: "chain".to_owned(),
            issued_at: now,
            expires_at: now.add_days(30),
            binding: apple_binding(),
        })
        .await);
    let purge_device = apple_authenticated_as(
        depot,
        &tenant,
        DeviceId::from_label("apple-purge-device"),
        AppleAuthenticateInput {
            udid: "apple-purge-udid".to_owned(),
            certificate_id: certificate.id.clone(),
            tenant_max_devices: None,
            device_name: Some("Purge Device".to_owned()),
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
        .apple_user_channel_upsert(
            &device_grant(&tenant, &purge_device),
            NewAppleUserChannel {
                user_id: "apple-purge-user".to_owned(),
                user_short_name: Some("purge".to_owned()),
                user_long_name: None,
                topic: Some("topic".to_owned()),
                push_token: Some(vec![1]),
                push_magic: Some("magic".to_owned()),
                configured: true,
                now,
            },
        )
        .await);
    ok(depot
        .apple_ca_add(NewAppleCa {
            tenant_id: tenant.clone(),
            issuer_id: "apple-purge-ca".to_owned(),
            generation: 1,
            cert_pem: "ca-pem".to_owned(),
            key_storage_key: "ca-key".to_owned(),
            created_at: now,
            not_after: now.add_days(365),
        })
        .await);
    ok(depot
        .apple_apns_request_create(
            &grant_as::<ApnsWrite>(&tenant, &default_actor()),
            NewAppleApnsRequest {
                id: ApnsId::from_label("apple-purge-apns"),
                apple_id: "apple-id".to_owned(),
                encrypted_key: "encrypted".to_owned(),
                csr_der: vec![0x30],
                plist: vec![0x31],
                created_at: now,
            },
        )
        .await);

    let now = test_now();
    let later = now.add_days(31);
    let deleted = ok(depot
        .tenant_delete(&grant_as::<TenantsWrite>(&tenant, &default_actor()), now)
        .await);
    assert!(deleted.is_ok_and(|deleted| deleted.is_some()));
    assert!(
        ok(depot
            .tenant_purge_begin(&system_grant::<Purge>(&tenant), later)
            .await)
        .is_ok()
    );
    assert!(ok(depot.tenant_purge_due(later, 10_000).await).contains(&tenant));
    assert_eq!(
        ok(depot
            .tenant_purge_finish(&system_grant::<Purge>(&tenant), later)
            .await),
        Ok(None)
    );

    assert_eq!(
        ok(depot
            .device_get(&tenant, &DeviceId::from_label("apple-purge-device"))
            .await),
        None
    );
    assert!(
        apple_search(depot, &tenant, "apple-purge-udid")
            .await
            .is_empty()
    );
    assert_eq!(
        ok(depot
            .device_list_all(
                &tenant,
                DeviceListFilter {
                    platform: Some(DevicePlatform::Apple),
                    mode: None,
                    state: None,
                    search: None,
                    limit: 10,
                    cursor: None,
                },
            )
            .await)
        .items
        .len(),
        0
    );
    assert_eq!(ok(depot.tenant_enrolled_device_count(&tenant).await), 0);
    assert!(
        ok(depot
            .apple_user_channel_list(&tenant, &DeviceId::from_label("apple-purge-device"))
            .await)
        .is_empty()
    );
    assert_eq!(ok(depot.apple_ca_current(&tenant).await), None);
    assert!(ok(depot.apple_ca_history(&tenant).await).is_empty());
    assert_eq!(
        ok(depot.apple_certificate_get(&tenant, &certificate.id).await),
        None
    );
    assert!(ok(depot.apple_apns_request_list(&tenant).await).is_empty());
}
