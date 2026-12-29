use super::*;

#[test]
fn server_unenroll_acknowledges_releases_reports_and_deletes_key() {
    let server = TestServer::new();
    let (manifest, declarations) =
        compile_single(serde_json::json!({"cameraDisabled": true}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000P",
        ManagementMode::DeviceOwner,
    );
    assert_eq!(platform.applied_settings().len(), 1);
    let keys_before = platform.key_aliases();
    assert_eq!(keys_before.len(), 1);

    server.queue_command(Command::Unenroll {
        id: CommandId::from_label("cmd-unenroll-1"),
    });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(!snapshot.enrolled());
    assert!(platform.applied_settings().is_empty());
    assert!(platform.key_count() == 0);
    let operations = platform.operations();
    let release_pos = operations
        .iter()
        .position(|op| op.starts_with("release:"))
        .expect("release");
    let delete_pos = operations
        .iter()
        .position(|op| op.starts_with("key_delete:"))
        .expect("delete");
    assert!(
        release_pos < delete_pos,
        "release must happen before key deletion: {operations:?}"
    );

    let requests = server.requests();
    let _ack_request = requests
        .iter()
        .find(|request| {
            request.path == "/mdm/v1/sync"
                && serde_json::from_slice::<SyncRequest>(
                    request.plaintext.as_deref().unwrap_or(&request.body),
                )
                .ok()
                .is_some_and(|sync| {
                    sync.command_acks.iter().any(|ack| {
                        ack.id == CommandId::from_label("cmd-unenroll-1")
                            && ack.outcome == CommandOutcome::Received
                    })
                })
        })
        .expect("command Received acknowledgement");
    assert!(
        requests
            .iter()
            .any(|request| request.path == "/mdm/v1/unenroll/report")
    );
    assert_eq!(server.state().unenroll_report_count, 1);
    engine.stop().expect("stop");
}

#[test]
fn server_sync_reapplies_settings_and_completes_with_statuses() {
    let server = TestServer::new();
    let (manifest, declarations) =
        compile_single(serde_json::json!({"cameraDisabled": true}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000M",
        ManagementMode::DeviceOwner,
    );
    engine.submit_intent(Intent::SyncNow);
    let applies_before = platform.apply_log().len();

    let id = CommandId::from_label("cmd-sync-1");
    server.queue_command(Command::Sync { id: id.clone() });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error().is_none(),
        "error: {:?}",
        snapshot.last_error()
    );
    assert_eq!(
        platform.apply_log().len(),
        applies_before + 1,
        "sync must re-apply managed settings"
    );
    let ack_request = server
        .sync_requests()
        .into_iter()
        .find(|request| request.command_acks.iter().any(|ack| ack.id == id))
        .expect("sync acknowledgement");
    assert_eq!(ack_request.command_acks.len(), 1);
    assert_eq!(
        ack_request.command_acks[0].outcome,
        CommandOutcome::Completed
    );
    assert!(
        ack_request.statuses.is_some(),
        "sync completion must carry full statuses"
    );
    engine.stop().expect("stop");
}

#[test]
fn server_sync_is_completed_before_device_actions() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_single(serde_json::json!({}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000N",
        ManagementMode::DeviceOwner,
    );
    let sync_id = CommandId::from_label("cmd-sync-2");
    let restart_id = CommandId::from_label("cmd-restart-2");
    server.queue_command(Command::Sync {
        id: sync_id.clone(),
    });
    server.queue_command(Command::Restart {
        id: restart_id.clone(),
    });
    engine.submit_intent(Intent::SyncNow);
    assert!(
        command_acks(&server, sync_id.as_str())
            .iter()
            .any(|ack| ack.outcome == CommandOutcome::Completed)
    );
    assert!(platform.operations().contains(&"device_reboot".to_owned()));
    engine.stop().expect("stop");
}

#[test]
fn server_restart_acknowledges_before_reboot_and_completes() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_single(serde_json::json!({}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000J",
        ManagementMode::DeviceOwner,
    );
    let id = CommandId::from_label("cmd-restart-1");
    let observed = observe_received_ack_before_action(&platform, &server, id.clone(), "reboot");

    server.queue_command(Command::Restart { id: id.clone() });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error().is_none(),
        "error: {:?}",
        snapshot.last_error()
    );
    assert!(snapshot.enrolled());
    assert!(
        observed.load(Ordering::SeqCst),
        "Received ack must reach the server before reboot"
    );
    assert!(platform.operations().contains(&"device_reboot".to_owned()));
    let acks = command_acks(&server, id.as_str());
    assert!(
        acks.iter()
            .any(|ack| ack.outcome == CommandOutcome::Received)
    );
    assert!(
        acks.iter()
            .any(|ack| ack.outcome == CommandOutcome::Completed)
    );
    engine.stop().expect("stop");
}

#[test]
fn server_lock_acknowledges_before_lock_and_completes() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_single(serde_json::json!({}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000D",
        ManagementMode::DeviceOwner,
    );
    let id = CommandId::from_label("cmd-lock-1");
    let observed = observe_received_ack_before_action(&platform, &server, id.clone(), "lock");

    server.queue_command(Command::Lock { id: id.clone() });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error().is_none(),
        "error: {:?}",
        snapshot.last_error()
    );
    assert!(observed.load(Ordering::SeqCst));
    assert!(platform.operations().contains(&"device_lock".to_owned()));
    let acks = command_acks(&server, id.as_str());
    assert!(
        acks.iter()
            .any(|ack| ack.outcome == CommandOutcome::Received)
    );
    assert!(
        acks.iter()
            .any(|ack| ack.outcome == CommandOutcome::Completed)
    );
    engine.stop().expect("stop");
}

#[test]
fn work_profile_restart_is_unsupported_and_lock_works() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_single(serde_json::json!({}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    platform.set_role(ManagementRole::WorkProfile);
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000T",
        ManagementMode::WorkProfile,
    );

    let restart_id = CommandId::from_label("cmd-wp-restart");
    server.queue_command(Command::Restart {
        id: restart_id.clone(),
    });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error().is_none(),
        "error: {:?}",
        snapshot.last_error()
    );
    assert!(snapshot.enrolled());
    assert!(!platform.operations().iter().any(|op| op == "device_reboot"));
    let acks = command_acks(&server, restart_id.as_str());
    assert_eq!(acks.len(), 1);
    assert_eq!(acks[0].outcome, CommandOutcome::Unsupported);
    assert_eq!(
        acks[0].detail.as_deref(),
        Some("restart_requires_device_owner")
    );

    let lock_id = CommandId::from_label("cmd-wp-lock");
    server.queue_command(Command::Lock {
        id: lock_id.clone(),
    });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error().is_none(),
        "error: {:?}",
        snapshot.last_error()
    );
    assert!(platform.operations().contains(&"device_lock".to_owned()));
    let acks = command_acks(&server, lock_id.as_str());
    assert!(
        acks.iter()
            .any(|ack| ack.outcome == CommandOutcome::Completed)
    );
    engine.stop().expect("stop");
}

#[test]
fn server_wipe_acknowledges_before_wipe_and_reports_unenroll() {
    let server = TestServer::new();
    let (manifest, declarations) =
        compile_single(serde_json::json!({"cameraDisabled": true}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000S",
        ManagementMode::DeviceOwner,
    );
    assert_eq!(platform.applied_settings().len(), 1);
    let id = CommandId::from_label("cmd-wipe-1");
    let observed = observe_received_ack_before_action(&platform, &server, id.clone(), "wipe");

    server.queue_command(Command::Wipe { id: id.clone() });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(!snapshot.enrolled());
    assert!(platform.applied_settings().is_empty());
    assert_eq!(platform.key_count(), 0);
    assert!(
        observed.load(Ordering::SeqCst),
        "Received ack must reach the server before wipe"
    );
    assert_eq!(server.state().unenroll_report_count, 1);
    assert!(
        command_acks(&server, id.as_str())
            .iter()
            .any(|ack| ack.outcome == CommandOutcome::Received)
    );
    let operations = platform.operations();
    let wipe_pos = operations
        .iter()
        .position(|op| op == "device_wipe")
        .expect("wipe");
    let release_pos = operations
        .iter()
        .position(|op| op.starts_with("release:"))
        .expect("release");
    let delete_pos = operations
        .iter()
        .position(|op| op.starts_with("key_delete:"))
        .expect("delete");
    assert!(
        release_pos < wipe_pos,
        "release before wipe: {operations:?}"
    );
    assert!(delete_pos < wipe_pos, "delete before wipe: {operations:?}");
    engine.stop().expect("stop");
}

#[test]
fn work_profile_wipe_removes_profile_and_unenrolls() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_single(serde_json::json!({}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    platform.set_role(ManagementRole::WorkProfile);
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000V",
        ManagementMode::WorkProfile,
    );
    server.queue_command(Command::Wipe {
        id: CommandId::from_label("cmd-wp-wipe"),
    });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(!snapshot.enrolled());
    assert!(platform.operations().contains(&"device_wipe".to_owned()));
    assert_eq!(server.state().unenroll_report_count, 1);
    engine.stop().expect("stop");
}

#[test]
fn device_action_failure_is_acknowledged_failed() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_single(serde_json::json!({}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J00000000000000000000009",
        ManagementMode::DeviceOwner,
    );
    platform.fail_device_action("lock", "lock_rejected");
    let id = CommandId::from_label("cmd-lock-failure");
    server.queue_command(Command::Lock { id: id.clone() });
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(snapshot.enrolled());
    assert!(
        snapshot.last_error().is_none(),
        "error: {:?}",
        snapshot.last_error()
    );
    let acks = command_acks(&server, id.as_str());
    assert!(
        acks.iter()
            .any(|ack| ack.outcome == CommandOutcome::Received)
    );
    let failed = acks
        .iter()
        .find(|ack| ack.outcome == CommandOutcome::Failed)
        .expect("failed ack");
    assert_eq!(failed.detail.as_deref(), Some("lock_rejected"));
    engine.stop().expect("stop");
}

#[test]
fn user_unenroll_is_policy_controlled_and_notifies_before_key_delete() {
    let server = TestServer::new();
    let (manifest, declarations) =
        compile_single(serde_json::json!({"cameraDisabled": true}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000R",
        ManagementMode::DeviceOwner,
    );

    let snapshot = engine.snapshot();
    assert!(snapshot.user_unenroll_allowed());

    let (manifest, declarations) = compile_single(
        serde_json::json!({
            "cameraDisabled": true,
            "management.userUnenrollDisabled": true,
        }),
        None,
    );
    server.set_manifest(manifest, declarations);
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(!snapshot.user_unenroll_allowed());
    let snapshot = engine.submit_intent(Intent::Unenroll);
    assert!(snapshot.enrolled());
    assert_eq!(
        snapshot.last_error().as_deref(),
        Some("user_unenroll_disabled")
    );
    assert_eq!(platform.applied_settings().len(), 1);
    assert_eq!(platform.key_count(), 1);
    assert_eq!(server.state().unenroll_request_count, 0);

    let (manifest, declarations) =
        compile_single(serde_json::json!({"cameraDisabled": true}), None);
    server.set_manifest(manifest, declarations);
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(snapshot.user_unenroll_allowed());
    let snapshot = engine.submit_intent(Intent::Unenroll);
    assert!(!snapshot.enrolled());
    assert!(platform.applied_settings().is_empty());
    assert_eq!(platform.key_count(), 0);
    assert_eq!(server.state().unenroll_request_count, 1);
    let requests = server.requests();
    let request = requests
        .iter()
        .find(|request| request.path == "/mdm/v1/unenroll/request")
        .expect("user unenroll notice");
    let parsed: UnenrollNotice =
        serde_json::from_slice(request.plaintext.as_deref().unwrap_or(&request.body))
            .expect("request json");
    assert_eq!(parsed.reason.as_deref(), Some("user"));
    let operations = platform.operations();
    let release_pos = operations
        .iter()
        .position(|op| op.starts_with("release:"))
        .expect("release");
    let delete_pos = operations
        .iter()
        .position(|op| op.starts_with("key_delete:"))
        .expect("delete");
    assert!(release_pos < delete_pos);
    engine.stop().expect("stop");
}
