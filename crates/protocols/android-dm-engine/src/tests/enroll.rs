use super::*;

#[test]
fn token_enrollment_syncs_manifest_merges_policies_and_reports_status() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_declarations(&[
        (
            "pol_01ARZ3NDEKTSV4RRFFQ69G5FAV",
            policy(
                serde_json::json!({
                    "cameraDisabled": false,
                    "passwords.minimumLength": 8,
                }),
                Some(serde_json::json!({"os_version": ">= 14"})),
            ),
        ),
        (
            "pol_01ARZ3NDEKTSV4RRFFQ69G5FAW",
            policy(
                serde_json::json!({
                    "cameraDisabled": true,
                    "passwords.minimumLength": 12,
                    "statusBarDisabled": true,
                }),
                None,
            ),
        ),
    ]);
    server.set_manifest(manifest.clone(), declarations);

    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J00000000000000000000008",
        ManagementMode::DeviceOwner,
    );
    let snapshot = engine.snapshot();
    assert_eq!(
        snapshot.device_id().as_deref(),
        Some(android_dm_protocol::DeviceId::from_label("dev_1").as_str())
    );
    assert_eq!(snapshot.mode(), Some(ManagementMode::DeviceOwner));
    assert_eq!(
        snapshot.device_key().as_ref().map(|c| c.backing.as_str()),
        Some("strongbox")
    );
    assert!(
        snapshot.last_error().is_none(),
        "unexpected error: {:?}",
        snapshot.last_error()
    );

    let applied = platform.applied_settings();
    assert_eq!(applied.get("cameraDisabled"), Some(&Value::Bool(true)));
    assert_eq!(
        applied.get("passwords.minimumLength"),
        Some(&Value::from(12))
    );
    assert_eq!(applied.get("statusBarDisabled"), Some(&Value::Bool(true)));
    assert_eq!(
        platform.applied_in_scope(DpmScope::Device, "cameraDisabled"),
        Some(Value::Bool(true))
    );

    let first_sync = server
        .sync_requests()
        .into_iter()
        .next()
        .expect("first sync request");
    assert!(first_sync.manifest_token.is_none());
    assert!(first_sync.statuses.is_none());
    assert_eq!(platform.applied_settings().len(), 3);

    let snapshot = engine.snapshot();
    let config_id = "pol_01ARZ3NDEKTSV4RRFFQ69G5FAV:configuration";
    let declarations_list = snapshot.declarations();
    let active_config = declarations_list
        .iter()
        .find(|entry| entry.id == "pol_01ARZ3NDEKTSV4RRFFQ69G5FAW:configuration")
        .expect("second configuration declaration");
    assert_eq!(active_config.state, "applied");
    assert!(
        snapshot
            .declarations()
            .iter()
            .any(|entry| entry.id == config_id)
    );
    assert!(snapshot.desired().iter().any(|entry| entry.id
        == "pol_01ARZ3NDEKTSV4RRFFQ69G5FAW:configuration"
        && entry.state == "active"));

    let before = server.sync_requests().len();
    let _ = engine.submit_intent(Intent::SyncNow);
    let after = server.sync_requests();
    assert_eq!(after.len(), before + 1, "expected one more sync");
    let second = after.last().unwrap();
    assert_eq!(second.manifest_token.as_ref(), Some(&manifest.token));
    assert!(second.status_token.is_some());
    assert!(second.statuses.is_some());

    server.set_request_status(true);
    let _ = engine.submit_intent(Intent::SyncNow);
    let third = server.sync_requests().pop().unwrap();
    assert!(third.statuses.is_none());
    let _ = engine.submit_intent(Intent::SyncNow);
    let fourth = server.sync_requests().pop().unwrap();
    assert!(fourth.statuses.is_some());

    assert!(platform.scheduled().iter().any(|work| matches!(
        work,
        crate::platform::ScheduledWork::PeriodicSync {
            interval_minutes: 60
        }
    )));
    let apply_count = platform.apply_log().len();
    let _ = engine.submit_intent(Intent::SyncNow);
    assert_eq!(platform.apply_log().len(), apply_count);
    engine.stop().expect("stop");
}

#[test]
fn provisioning_and_links_without_a_tenant_url_are_refused() {
    let server = TestServer::new();
    let platform = Arc::new(FakePlatform::new());
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    let snapshot = engine.submit_intent(Intent::EnrollProvisioning {
        extras: ProvisioningExtras {
            key: Some(server.key_pin.clone()),
            mode: Some(ManagementMode::DeviceOwner),
            ..ProvisioningExtras::default()
        },
    });
    assert_eq!(
        snapshot.last_error().as_deref(),
        Some("invalid_provisioning_extras")
    );
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    serializer
        .append_pair("v", "2")
        .append_pair("server", &server.origin)
        .append_pair("key", &server.key_pin)
        .append_pair("token", "tnt_01J00000000000000000000007")
        .append_pair("mode", "device_owner");
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: format!("mattrax://enroll?{}", serializer.finish()),
    });
    assert_eq!(snapshot.last_error().as_deref(), Some("invalid_enroll_uri"));
    assert!(server.start_requests().is_empty());
    engine.stop().expect("stop");
}

#[test]
fn capability_failures_are_explicit() {
    let server = TestServer::new();
    let platform = Arc::new(FakePlatform::new());
    platform.remove_capability("play_services");
    platform.remove_capability("play_store");
    let (manifest, declarations) = compile_single(
        serde_json::json!({"management.playIntegrityEnabled": true}),
        None,
    );
    server.set_manifest(manifest, declarations);
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000A",
        ManagementMode::DeviceOwner,
    );
    let snapshot = engine.snapshot();
    let declarations_list = snapshot.declarations();
    let status = declarations_list
        .iter()
        .find(|entry| entry.id.ends_with(":management"))
        .expect("management declaration status");
    assert_eq!(status.state, "unsupported");
    assert_eq!(status.error.as_deref(), Some("play_services_missing"));
    assert!(platform.applied_settings().is_empty());

    let result = engine.google_adapter(GoogleAdapterRequest::new("bind_enterprise"));
    assert!(!result.ok);
    assert_eq!(result.code.as_deref(), Some("play_services_missing"));
    assert!(
        !platform
            .operations()
            .iter()
            .any(|op| op.starts_with("google_adapter:"))
    );

    let result = engine.install_package(PackageInstallRequest {
        package: "com.example.app".into(),
        provider: PackageProvider::ManagedGooglePlay,
        version: None,
        url: None,
        checksum: None,
    });
    assert!(!result.ok);
    assert_eq!(result.code.as_deref(), Some("play_services_missing"));

    // With Play Services but an unavailable tenant integration it does not
    // silently fall back either.
    platform.add_capability("play_services");
    platform.add_capability("play_store");
    let result = engine.google_adapter(GoogleAdapterRequest::new("bind_enterprise"));
    assert!(!result.ok);
    assert_eq!(
        result.code.as_deref(),
        Some("managed_google_play_unavailable")
    );
    let result = engine.install_package(PackageInstallRequest {
        package: "com.example.app".into(),
        provider: PackageProvider::ManagedGooglePlay,
        version: None,
        url: None,
        checksum: None,
    });
    assert!(!result.ok);
    assert_eq!(
        result.code.as_deref(),
        Some("managed_google_play_unavailable")
    );

    platform.remove_capability("play_services");
    platform.remove_capability("play_store");
    let result = engine.install_package(PackageInstallRequest {
        package: "com.example.app".into(),
        provider: PackageProvider::SelfHostedApk,
        version: None,
        url: Some("https://mdm.example/app.apk".into()),
        checksum: None,
    });
    assert!(result.ok);
    engine.stop().expect("stop");
}

#[test]
fn email_discovery_and_browser_callback_enroll() {
    let server = TestServer::new();
    let origin_url = url::Url::parse(&server.origin).expect("origin url");
    let host = origin_url.host_str().expect("host").to_owned();
    let port = origin_url.port().expect("port");
    let discovery = DiscoveryDocument {
        tenant_id: TenantId::parse("tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV").expect("tenant id"),
        tenant_name: "Acme".into(),
        domain: Some("example.com".into()),
        server_url: server.origin.clone(),
        server_key_id: server.key_id.clone(),
        server_public_key_spki_b64: server.public_key_spki_b64.clone(),
        supported_modes: vec![ManagementMode::WorkProfile],
        enrollment_session_url: format!("{}/mdm/v1/enroll/sessions", server.origin),
    };
    server.state().discovery = Some(discovery);
    let platform = Arc::new(FakePlatform::new());
    platform.set_role(ManagementRole::WorkProfile);
    platform.set_dns(
        "androidenrollment.example.com",
        vec![format!("{host}:{port}")],
    );
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    let snapshot = engine.submit_intent(Intent::EnrollEmail {
        email: "alice@example.com".into(),
        mode: Some(ManagementMode::WorkProfile),
    });
    assert!(
        snapshot.last_error().is_none(),
        "error: {:?}",
        snapshot.last_error()
    );
    assert!(!snapshot.enrolled());
    let session_id = awaiting_session(&snapshot);
    let Snapshot::Enrolling { progress, .. } = &snapshot else {
        panic!("expected an enrollment awaiting handoff");
    };
    assert_eq!(progress.flow, "email");
    assert_eq!(
        progress
            .discovery
            .as_ref()
            .map(|value| value.tenant_name.as_str()),
        Some("Acme")
    );

    let failed = engine.submit_intent(Intent::EnrollCallback {
        uri: format!(
            "mattrax://enroll/callback?id={}",
            EnrollmentSessionId::from_label("ens_unknown")
        ),
    });
    assert!(matches!(failed, Snapshot::Enrolling { .. }));
    assert_eq!(
        failed.last_error().as_deref(),
        Some("enrollment_session_mismatch"),
        "error: {:?}",
        failed.last_error()
    );

    confirm_pending(&server, &session_id);
    let snapshot = engine.submit_intent(Intent::EnrollCallback {
        uri: format!("mattrax://enroll/callback?id={session_id}"),
    });
    assert!(snapshot.enrolled(), "error: {:?}", snapshot.last_error());
    assert_eq!(snapshot.mode(), Some(ManagementMode::WorkProfile));
    assert_eq!(snapshot.tenant_name().as_deref(), Some("Acme"));
    assert_eq!(
        platform.applied_in_scope(DpmScope::Profile, "cameraDisabled"),
        None
    );
    engine.stop().expect("stop");
}

#[test]
fn token_enrollment_shows_the_code_the_server_issued() {
    let server = TestServer::new();
    let platform = Arc::new(FakePlatform::new());
    platform.set_role(ManagementRole::DeviceOwner);
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    server.enroll_by_url(
        "tnt_01J0000000000000000000000B",
        vec![ManagementMode::DeviceOwner],
    );
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: server.enrollment_link(
            "tnt_01J0000000000000000000000B",
            ManagementMode::DeviceOwner,
        ),
    });
    let session_id = awaiting_session(&snapshot);
    let Snapshot::Enrolling { progress, .. } = &snapshot else {
        panic!("expected an enrollment awaiting handoff");
    };
    let issued = server
        .state()
        .pending
        .get(&session_id)
        .expect("pending session")
        .user_code
        .clone();
    assert_eq!(progress.user_code.as_deref(), Some(issued.as_str()));
    assert_eq!(progress.flow, "url");
    assert!(!snapshot.enrolled());
    assert_eq!(platform.key_count(), 1, "the key waits for the handoff");
    engine.stop().expect("stop");
}

#[test]
fn email_discovery_failure_exposes_admin_detail() {
    let platform = Arc::new(FakePlatform::new());
    platform.set_role(ManagementRole::WorkProfile);
    let engine = Engine::new(temp_data_dir(), platform).expect("engine");
    let snapshot = engine.submit_intent(Intent::EnrollEmail {
        email: "alice@missing.example".into(),
        mode: Some(ManagementMode::WorkProfile),
    });
    assert_eq!(
        snapshot.last_error().as_deref(),
        Some("discovery_not_found")
    );
    assert_eq!(
        snapshot.last_error_detail().as_deref(),
        Some("No DNS record was found for androidenrollment.missing.example.")
    );
    engine.stop().expect("stop");
}

#[test]
fn state_persists_across_engine_restart() {
    let server = TestServer::new();
    let (manifest, declarations) =
        compile_single(serde_json::json!({"cameraDisabled": true}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let dir = temp_data_dir();
    let engine =
        Engine::new(dir.clone(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    server.enroll_by_url(
        "tnt_01J0000000000000000000000F",
        vec![ManagementMode::DeviceOwner],
    );
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: server.enrollment_link(
            "tnt_01J0000000000000000000000F",
            ManagementMode::DeviceOwner,
        ),
    });
    let snapshot = complete_handoff(&server, &engine, &snapshot);
    assert!(snapshot.enrolled());
    assert_eq!(platform.applied_settings().len(), 1);
    engine.stop().expect("stop");
    drop(engine);

    let restarted = Engine::new(dir, Arc::clone(&platform) as Arc<dyn Platform>).expect("restart");
    let snapshot = restarted.snapshot();
    assert!(snapshot.enrolled());
    assert_eq!(
        snapshot.device_id().as_deref(),
        Some(android_dm_protocol::DeviceId::from_label("dev_1").as_str())
    );
    assert_eq!(
        snapshot.device_key().as_ref().map(|c| c.alias.as_str()),
        Some("dev-key-1")
    );
    assert!(!snapshot.declarations().is_empty());
    restarted.stop().expect("stop");
}

#[test]
fn wrong_key_pin_refuses_enrollment() {
    let server = TestServer::new();
    let platform = Arc::new(FakePlatform::new());
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    let tenant = "tnt_01J0000000000000000000000W";
    server.enroll_by_url(tenant, vec![ManagementMode::DeviceOwner]);
    let wrong_pin = "A".repeat(43);
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: server.url_link(tenant, Some(&wrong_pin), Some("device_owner")),
    });
    assert!(!snapshot.enrolled());
    assert_eq!(snapshot.last_error().as_deref(), Some("key_pin_mismatch"));
    assert_eq!(platform.key_count(), 0);
    engine.stop().expect("stop");
}

#[test]
fn enrollment_url_link_enrolls_with_the_tenants_token_mode_and_handoff() {
    let server = TestServer::new();
    server.enroll_by_url(
        "tnt_01J00000000000000000000005",
        vec![ManagementMode::DeviceOwner],
    );
    let platform = Arc::new(FakePlatform::new());
    platform.set_role(ManagementRole::DeviceOwner);
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: server.url_link(
            "tnt_01J00000000000000000000005",
            Some(&server.key_pin),
            None,
        ),
    });
    assert!(
        snapshot.last_error().is_none(),
        "error: {:?}",
        snapshot.last_error()
    );
    let Snapshot::Enrolling { progress, .. } = &snapshot else {
        panic!("expected an enrollment awaiting handoff, got {snapshot:?}");
    };
    assert_eq!(progress.flow, "url");
    assert_eq!(progress.mode, Some(ManagementMode::DeviceOwner));
    assert!(
        server
            .requests()
            .iter()
            .any(|request| request.method == "GET"
                && request.path == "/.well-known/mattrax-android-enrollment?token=tnt_01J00000000000000000000005")
    );
    let starts = server.start_requests();
    assert_eq!(starts.len(), 1);
    assert_eq!(
        starts[0].tenant.as_ref().map(TenantId::as_str),
        Some("tnt_01J00000000000000000000005")
    );
    assert_eq!(starts[0].email, None);
    assert_eq!(starts[0].mode, ManagementMode::DeviceOwner);

    let snapshot = complete_handoff(&server, &engine, &snapshot);
    assert!(snapshot.enrolled(), "error: {:?}", snapshot.last_error());
    engine.stop().expect("stop");
}

#[test]
fn enrollment_url_without_a_pin_or_mode_uses_the_tenants_only_mode() {
    let server = TestServer::new();
    server.enroll_by_url(
        "tnt_01J00000000000000000000006",
        vec![ManagementMode::WorkProfile],
    );
    let platform = Arc::new(FakePlatform::new());
    platform.set_role(ManagementRole::WorkProfile);
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: server.url_link("tnt_01J00000000000000000000006", None, None),
    });
    let snapshot = complete_handoff(&server, &engine, &snapshot);
    assert!(snapshot.enrolled(), "error: {:?}", snapshot.last_error());
    assert_eq!(server.start_requests()[0].mode, ManagementMode::WorkProfile);
    engine.stop().expect("stop");
}

#[test]
fn enrollment_url_refusals_stop_before_a_key_or_start_request() {
    let wrong_pin = "A".repeat(43);
    let cases = [
        (
            "tnt_01J00000000000000000000004",
            None,
            None,
            ManagementRole::DeviceOwner,
            "enrollment_not_found",
        ),
        (
            "tnt_01J00000000000000000000002",
            None,
            Some("work_profile"),
            ManagementRole::WorkProfile,
            "mode_not_supported",
        ),
        (
            "tnt_01J00000000000000000000002",
            None,
            None,
            ManagementRole::WorkProfile,
            "management_role_mismatch",
        ),
        (
            "tnt_01J00000000000000000000002",
            Some(wrong_pin.as_str()),
            None,
            ManagementRole::DeviceOwner,
            "key_pin_mismatch",
        ),
        (
            "tnt_01J00000000000000000000002",
            None,
            None,
            ManagementRole::None,
            "management_role_required",
        ),
    ];
    for (token, key, mode, role, expected) in cases {
        let server = TestServer::new();
        server.enroll_by_url(
            "tnt_01J00000000000000000000002",
            vec![ManagementMode::DeviceOwner],
        );
        let platform = Arc::new(FakePlatform::new());
        platform.set_role(role);
        let engine = Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>)
            .expect("engine");
        let snapshot = engine.submit_intent(Intent::EnrollUri {
            uri: server.url_link(token, key, mode),
        });
        assert!(!snapshot.enrolled());
        assert_eq!(
            snapshot.last_error().as_deref(),
            Some(expected),
            "{token} {mode:?}"
        );
        assert_eq!(platform.key_count(), 0);
        assert!(server.start_requests().is_empty());
        engine.stop().expect("stop");
    }
}

#[test]
fn enrollment_url_refuses_a_server_that_describes_another_origin() {
    let server = TestServer::new();
    server.enroll_by_url(
        "tnt_01J00000000000000000000001",
        vec![ManagementMode::DeviceOwner],
    );
    if let Some(discovery) = server.state().discovery.as_mut() {
        discovery.server_url = "https://elsewhere.example".into();
        discovery.enrollment_session_url =
            "https://elsewhere.example/mdm/v1/enroll/sessions".into();
    }
    let platform = Arc::new(FakePlatform::new());
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: server.url_link("tnt_01J00000000000000000000001", None, None),
    });
    assert_eq!(snapshot.last_error().as_deref(), Some("server_mismatch"));
    assert!(server.start_requests().is_empty());
    engine.stop().expect("stop");
}

#[test]
fn provisioning_extras_with_the_enrollment_url_enroll() {
    let server = TestServer::new();
    server.enroll_by_url(
        "tnt_01J00000000000000000000003",
        vec![ManagementMode::DeviceOwner],
    );
    let platform = Arc::new(FakePlatform::new());
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    let snapshot = engine.submit_intent(Intent::EnrollProvisioning {
        extras: ProvisioningExtras {
            url: Some(format!(
                "{}/enroll/tnt_01J00000000000000000000003",
                server.origin
            )),
            key: Some(server.key_pin.clone()),
            ..ProvisioningExtras::default()
        },
    });
    let snapshot = complete_handoff(&server, &engine, &snapshot);
    assert!(snapshot.enrolled(), "error: {:?}", snapshot.last_error());
    assert_eq!(
        server.start_requests()[0]
            .tenant
            .as_ref()
            .map(TenantId::as_str),
        Some("tnt_01J00000000000000000000003")
    );
    engine.stop().expect("stop");
}
