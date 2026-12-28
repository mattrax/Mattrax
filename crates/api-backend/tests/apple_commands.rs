#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! Apple MDM command queue: delivery on `Idle`, command results and the
//! device actions administrators queue through the API.

#![allow(clippy::unwrap_used)]

use mttx_api::{
    DeviceAction, DeviceActionKind, DeviceActionList, DeviceActionState, DeviceDetail,
    DevicePlatformDetails,
};
use mttx_depot::DeviceState;
use mttx_domain::audit::{AuditActor, AuditData, AuditEvent, AuditFilter, AuditKind, DeviceError};
use mttx_testkit::pstr;
use mttx_testkit::{
    AppleCommand, AppleDevice, AppleTenant, FakeHttp, StatusCode, TestResponseExt, TestServer,
    eventually,
};

async fn server() -> (TestServer, FakeHttp) {
    let apns = FakeHttp::start().await;
    let server = TestServer::builder().apns_url(apns.url()).build().await;
    (server, apns)
}

async fn queue_action(
    server: &TestServer,
    apple: &AppleTenant,
    device: &AppleDevice<'_>,
    body: serde_json::Value,
) -> DeviceAction {
    server
        .post_as(apple.actions_path(&device.id().await), apple.token())
        .json(&body)
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json()
}

async fn get_action(
    server: &TestServer,
    apple: &AppleTenant,
    device: &AppleDevice<'_>,
    action_id: &str,
) -> DeviceAction {
    server
        .get_as(
            format!("{}/{action_id}", apple.actions_path(&device.id().await)),
            apple.token(),
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json()
}

async fn list_actions(
    server: &TestServer,
    apple: &AppleTenant,
    device: &AppleDevice<'_>,
    query: &str,
) -> DeviceActionList {
    server
        .get_as(
            format!("{}{query}", apple.actions_path(&device.id().await)),
            apple.token(),
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json()
}

async fn detail(
    server: &TestServer,
    apple: &AppleTenant,
    device: &AppleDevice<'_>,
) -> DeviceDetail {
    server
        .get_as(apple.device_path(&device.id().await), apple.token())
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json()
}

#[tokio::test]
async fn token_update_queues_device_information_which_records_supervision() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server.apple_device(&apple, "UDID-1").await;
    device
        .authenticate("iPhone")
        .await
        .assert_status(StatusCode::OK);
    device.token_update(&[]).await.assert_status(StatusCode::OK);
    assert_eq!(
        device
            .record()
            .await
            .apple()
            .and_then(|apple| apple.facts.supervised),
        None
    );

    let command = device.next_command().await;
    assert_eq!(command.request_type, "DeviceInformation");
    let queries: Vec<_> = command.command["Queries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|query| query.as_string())
        .collect();
    assert!(queries.contains(&"IsSupervised"), "{queries:?}");

    let mut responses = plist::Dictionary::new();
    responses.insert("IsSupervised".to_owned(), plist::Value::Boolean(true));
    device
        .report_with(
            &command.uuid,
            "Acknowledged",
            vec![("QueryResponses", plist::Value::Dictionary(responses))],
        )
        .await
        .assert_status(StatusCode::OK);
    assert_eq!(
        device
            .record()
            .await
            .apple()
            .and_then(|apple| apple.facts.supervised),
        Some(true)
    );
}

#[tokio::test]
async fn idle_without_queued_commands_asks_the_device_to_sync_declarations() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "macOS", false)
        .await;

    let command = device.next_command().await;
    assert_eq!(command.request_type, "DeclarativeManagement");
    let data = command.command["Data"].as_data().unwrap();
    let payload: serde_json::Value = serde_json::from_slice(data).unwrap();
    assert!(payload["SyncTokens"]["DeclarationsToken"].is_string());
}

#[tokio::test]
async fn a_result_is_answered_with_the_next_queued_command() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "macOS", false)
        .await;
    let restart = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "restart"}),
    )
    .await;
    let lock = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "lock"}),
    )
    .await;
    assert_eq!(device.next_command().await.uuid, restart.id.as_str());

    let response = device
        .report(restart.id.as_str(), "Acknowledged")
        .await
        .assert_status(StatusCode::OK);
    let next = AppleCommand::parse(&response.body);
    assert_eq!(next.uuid, lock.id.as_str());
    assert_eq!(next.request_type, "DeviceLock");

    // With the queue empty, a result ends the session instead of starting a
    // declaration sync the device would have to acknowledge again.
    let response = device
        .report(lock.id.as_str(), "Acknowledged")
        .await
        .assert_status(StatusCode::OK);
    assert!(response.body.is_empty(), "{}", response.text());
}

#[tokio::test]
async fn a_device_cannot_report_results_for_another_devices_command() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let victim = server
        .apple_enrolled_device(&apple, "UDID-VICTIM", "macOS", false)
        .await;
    let attacker = server
        .apple_enrolled_device(&apple, "UDID-ATTACKER", "macOS", false)
        .await;
    let wipe = queue_action(
        &server,
        &apple,
        &victim,
        serde_json::json!({"type": "wipe"}),
    )
    .await;

    // The attacker guesses or learns the victim's command UUID and reports it
    // as failed before the victim ever sees it.
    attacker
        .report(wipe.id.as_str(), "Error")
        .await
        .assert_status(StatusCode::OK);

    let action = get_action(&server, &apple, &victim, wipe.id.as_str()).await;
    assert!(action.failed_at.is_none(), "{action:?}");
    assert_eq!(victim.next_command().await.uuid, wipe.id.as_str());
}

#[tokio::test]
async fn a_result_for_a_command_that_was_never_delivered_is_ignored() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "macOS", false)
        .await;
    let lock = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "lock"}),
    )
    .await;

    let response = device
        .report(lock.id.as_str(), "Acknowledged")
        .await
        .assert_status(StatusCode::OK);

    let action = get_action(&server, &apple, &device, lock.id.as_str()).await;
    assert!(action.completed_at.is_none(), "{action:?}");
    // The lock is still sent, as the reply to that result.
    assert_eq!(AppleCommand::parse(&response.body).uuid, lock.id.as_str());
}

#[tokio::test]
async fn a_result_for_an_unknown_command_is_accepted_and_changes_nothing() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "macOS", false)
        .await;
    let before = device.record().await;

    device
        .report("cmd_does_not_exist", "Acknowledged")
        .await
        .assert_status(StatusCode::OK);

    assert_eq!(device.record().await.state, before.state);
}

#[tokio::test]
async fn not_now_requeues_the_command_for_the_next_idle() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "macOS", false)
        .await;
    let restart = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "restart"}),
    )
    .await;
    assert_eq!(device.next_command().await.uuid, restart.id.as_str());

    let response = device
        .report(restart.id.as_str(), "NotNow")
        .await
        .assert_status(StatusCode::OK);
    assert!(
        response.body.is_empty(),
        "NotNow must not get another command"
    );
    let action = get_action(&server, &apple, &device, restart.id.as_str()).await;
    assert!(action.completed_at.is_none() && action.failed_at.is_none());

    let again = device.next_command().await;
    assert_eq!(again.uuid, restart.id.as_str());
    assert_eq!(again.request_type, "RestartDevice");
    device
        .report(restart.id.as_str(), "Acknowledged")
        .await
        .assert_status(StatusCode::OK);
    assert!(
        get_action(&server, &apple, &device, restart.id.as_str())
            .await
            .completed_at
            .is_some()
    );
}

#[tokio::test]
async fn the_first_result_for_a_command_wins() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "macOS", false)
        .await;
    let restart = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "restart"}),
    )
    .await;
    device.next_command().await;

    device
        .report(restart.id.as_str(), "Acknowledged")
        .await
        .assert_status(StatusCode::OK);
    device
        .report(restart.id.as_str(), "Error")
        .await
        .assert_status(StatusCode::OK);

    let action = get_action(&server, &apple, &device, restart.id.as_str()).await;
    assert!(action.completed_at.is_some());
    assert!(action.failed_at.is_none(), "{action:?}");
}

#[tokio::test]
async fn acknowledged_unenroll_marks_the_device_unenrolled() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "iPhone", false)
        .await;
    let unenroll = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "unenroll"}),
    )
    .await;
    assert_eq!(device.record().await.state, DeviceState::Unenrolling);

    let command = device.next_command().await;
    assert_eq!(command.uuid, unenroll.id.as_str());
    assert_eq!(command.request_type, "RemoveProfile");
    device
        .report(unenroll.id.as_str(), "Acknowledged")
        .await
        .assert_status(StatusCode::OK);

    assert_eq!(device.record().await.state, DeviceState::Unenrolled);
}

#[tokio::test]
async fn a_failed_unenroll_returns_the_device_to_enrolled() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "iPhone", false)
        .await;
    let unenroll = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "unenroll"}),
    )
    .await;
    device.next_command().await;

    device
        .report(unenroll.id.as_str(), "Error")
        .await
        .assert_status(StatusCode::OK);

    assert_eq!(device.record().await.state, DeviceState::Enrolled);
    let action = get_action(&server, &apple, &device, unenroll.id.as_str()).await;
    assert!(action.failed_at.is_some());
}

#[tokio::test]
async fn cancelling_an_unenroll_before_delivery_keeps_the_device_and_drops_the_command() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "iPhone", false)
        .await;
    let unenroll = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "unenroll"}),
    )
    .await;

    server
        .delete_as(
            format!("{}/{}", apple.actions_path(&device.id().await), unenroll.id),
            apple.token(),
        )
        .send()
        .await
        .assert_status(StatusCode::OK);

    assert_eq!(device.record().await.state, DeviceState::Enrolled);
    assert_eq!(
        device.next_command().await.request_type,
        "DeclarativeManagement"
    );
}

#[tokio::test]
async fn a_delivered_action_can_be_cancelled() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "macOS", false)
        .await;
    let lock = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "lock"}),
    )
    .await;
    device.next_command().await;

    let cancelled = server
        .delete_as(
            format!("{}/{}", apple.actions_path(&device.id().await), lock.id),
            apple.token(),
        )
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json_value();
    assert_eq!(cancelled["state"], "cancelled");
}

#[tokio::test]
async fn a_second_pending_action_of_the_same_type_is_rejected() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "macOS", false)
        .await;
    queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "restart"}),
    )
    .await;

    server
        .post_as(apple.actions_path(&device.id().await), apple.token())
        .json(serde_json::json!({"type": "restart"}))
        .send()
        .await
        .assert_error(StatusCode::CONFLICT, "action-pending");
}

#[tokio::test]
async fn macos_lock_sends_a_pin_that_only_the_action_endpoint_reveals() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "macOS", false)
        .await;
    let lock = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "lock", "message": "Lost", "phone_number": "123"}),
    )
    .await;
    let pin = lock.pin.clone().expect("macOS lock returns a PIN");
    assert_eq!(pin.len(), 6);
    assert!(pin.chars().all(|c| c.is_ascii_digit()));

    assert_eq!(
        get_action(&server, &apple, &device, lock.id.as_str())
            .await
            .pin,
        Some(pin.clone())
    );
    let summary = detail(&server, &apple, &device).await.summary;
    assert_eq!(summary.pending_actions, 1);
    let listed = list_actions(&server, &apple, &device, "").await;
    assert_eq!(listed.items.len(), 1);
    assert!(listed.items.iter().all(|action| action.pin.is_none()));

    let command = device.next_command().await;
    assert_eq!(command.request_type, "DeviceLock");
    assert_eq!(command.string("PIN"), Some(pin.as_str()));
    assert_eq!(command.string("Message"), Some("Lost"));
    assert_eq!(command.string("PhoneNumber"), Some("123"));
}

#[tokio::test]
async fn macos_wipe_gets_its_own_pin() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "macOS", false)
        .await;
    let wipe = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "wipe"}),
    )
    .await;

    let command = device.next_command().await;
    assert_eq!(command.request_type, "EraseDevice");
    assert_eq!(command.string("PIN"), wipe.pin.as_deref());
    assert!(wipe.pin.is_some());
}

#[tokio::test]
async fn ios_lock_and_wipe_have_no_pin() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "iPhone", false)
        .await;
    let lock = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "lock"}),
    )
    .await;
    assert_eq!(lock.pin, None);

    let command = device.next_command().await;
    assert_eq!(command.request_type, "DeviceLock");
    assert_eq!(command.string("PIN"), None);
}

#[tokio::test]
async fn clear_passcode_sends_the_stored_unlock_token() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server.apple_device(&apple, "UDID-1").await;
    device
        .authenticate("iPhone")
        .await
        .assert_status(StatusCode::OK);
    device
        .token_update(&[9, 8, 7])
        .await
        .assert_status(StatusCode::OK);
    device.answer_device_information(false).await;
    // A later TokenUpdate without an unlock token keeps the stored one.
    device.token_update(&[]).await.assert_status(StatusCode::OK);
    device.answer_device_information(false).await;

    let clear = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "clear_passcode"}),
    )
    .await;

    let command = device.next_command().await;
    assert_eq!(command.uuid, clear.id.as_str());
    assert_eq!(command.request_type, "ClearPasscode");
    assert_eq!(
        command.command["UnlockToken"].as_data(),
        Some([9u8, 8, 7].as_slice())
    );
}

#[tokio::test]
async fn clear_passcode_is_unavailable_without_an_unlock_token() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "iPhone", true)
        .await;

    let problem = server
        .post_as(apple.actions_path(&device.id().await), apple.token())
        .json(serde_json::json!({"type": "clear_passcode"}))
        .send()
        .await
        .assert_error(StatusCode::CONFLICT, "action-unsupported")
        .json_value();
    assert!(problem["detail"].as_str().unwrap().contains("unlock token"));
}

#[tokio::test]
async fn supervised_iphone_gets_lost_mode_with_its_parameters() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "iPhone", true)
        .await;
    let lost = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({
            "type": "enable_lost_mode", "message": "Lost", "phone_number": "555", "footnote": "Call"
        }),
    )
    .await;
    assert_eq!(lost.pin, None);

    let command = device.next_command().await;
    assert_eq!(command.request_type, "EnableLostMode");
    assert_eq!(command.string("Message"), Some("Lost"));
    assert_eq!(command.string("PhoneNumber"), Some("555"));
    assert_eq!(command.string("Footnote"), Some("Call"));
}

#[tokio::test]
async fn iphone_actions_follow_reported_supervision() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server.apple_device(&apple, "UDID-1").await;
    device
        .authenticate("iPhone")
        .await
        .assert_status(StatusCode::OK);
    device.token_update(&[]).await.assert_status(StatusCode::OK);

    // Supervision not reported yet.
    let actions = detail(&server, &apple, &device).await.available_actions;
    assert!(actions.contains(&DeviceActionKind::Sync));
    assert!(!actions.contains(&DeviceActionKind::Restart));
    let problem = server
        .post_as(apple.actions_path(&device.id().await), apple.token())
        .json(serde_json::json!({"type": "restart"}))
        .send()
        .await
        .assert_error(StatusCode::CONFLICT, "action-unsupported")
        .json_value();
    assert!(
        problem["detail"]
            .as_str()
            .unwrap()
            .contains("not been reported"),
        "{problem}"
    );

    device.answer_device_information(true).await;
    let actions = detail(&server, &apple, &device).await.available_actions;
    assert!(actions.contains(&DeviceActionKind::Restart));
    assert!(actions.contains(&DeviceActionKind::EnableLostMode));

    queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "sync"}),
    )
    .await;
    device.answer_device_information(false).await;
    let facts = detail(&server, &apple, &device).await;
    assert!(matches!(
        facts.platform_details,
        DevicePlatformDetails::Apple {
            supervised: Some(false),
            ..
        }
    ));
    assert!(!facts.available_actions.contains(&DeviceActionKind::Restart));
    assert!(
        !facts
            .available_actions
            .contains(&DeviceActionKind::EnableLostMode)
    );
}

#[tokio::test]
async fn macos_actions_do_not_depend_on_supervision() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "macOS", false)
        .await;

    assert_eq!(
        detail(&server, &apple, &device).await.available_actions,
        vec![
            DeviceActionKind::Sync,
            DeviceActionKind::Restart,
            DeviceActionKind::Shutdown,
            DeviceActionKind::Lock,
            DeviceActionKind::Wipe,
            DeviceActionKind::Unenroll,
        ]
    );
}

#[tokio::test]
async fn an_enrolling_device_can_only_be_unenrolled() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server.apple_device(&apple, "UDID-1").await;
    device
        .authenticate("iPhone")
        .await
        .assert_status(StatusCode::OK);

    assert_eq!(
        detail(&server, &apple, &device).await.available_actions,
        vec![DeviceActionKind::Unenroll]
    );
    server
        .post_as(apple.actions_path(&device.id().await), apple.token())
        .json(serde_json::json!({"type": "wipe"}))
        .send()
        .await
        .assert_error(StatusCode::CONFLICT, "action-unsupported");
}

#[tokio::test]
async fn sync_is_delivered_by_push_and_completes_at_the_next_check_in() {
    let (server, apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "macOS", false)
        .await;
    let pushes_before = apns.requests().len();

    let sync = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "sync"}),
    )
    .await;
    let delivered = eventually("sync delivered", || async {
        let action = get_action(&server, &apple, &device, sync.id.as_str()).await;
        action.delivered_at.is_some().then_some(action)
    })
    .await;
    assert!(delivered.completed_at.is_none());
    assert!(apns.requests().len() > pushes_before);

    device.idle().await.assert_status(StatusCode::OK);
    let action = get_action(&server, &apple, &device, sync.id.as_str()).await;
    assert!(action.completed_at.is_some(), "{action:?}");
}

#[tokio::test]
async fn sync_fails_when_the_device_has_no_push_token() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "macOS", false)
        .await;
    server
        .depot()
        .device_change(
            apple.id(),
            &android_dm_protocol::DeviceId::parse(device.id().await).expect("device ID"),
            mttx_depot::DeviceChange::ClearPush,
            mttx_domain::Timestamp::now(),
        )
        .await
        .unwrap();

    let sync = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "sync"}),
    )
    .await;

    let failed = eventually("sync failed", || async {
        let action = get_action(&server, &apple, &device, sync.id.as_str()).await;
        action.failed_at.is_some().then_some(action)
    })
    .await;
    assert!(failed.error.unwrap().contains("push token"));
}

#[tokio::test]
async fn a_still_managed_device_cannot_be_deleted_until_it_unenrolls() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "iPhone", false)
        .await;
    let path = apple.device_path(&device.id().await);
    server
        .delete_as(&path, apple.token())
        .send()
        .await
        .assert_error(StatusCode::CONFLICT, "device-still-managed");

    let unenroll = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "unenroll"}),
    )
    .await;
    device.next_command().await;
    device
        .report(unenroll.id.as_str(), "Acknowledged")
        .await
        .assert_status(StatusCode::OK);

    server
        .delete_as(&path, apple.token())
        .send()
        .await
        .assert_status(StatusCode::NO_CONTENT);
    server
        .get_as(&path, apple.token())
        .send()
        .await
        .assert_status(StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_device_that_never_finished_enrolling_can_be_deleted() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server.apple_device(&apple, "UDID-1").await;
    device
        .authenticate("iPhone")
        .await
        .assert_status(StatusCode::OK);

    server
        .delete_as(apple.device_path(&device.id().await), apple.token())
        .send()
        .await
        .assert_status(StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn actions_on_another_tenants_device_are_not_found() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let other = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&other, "UDID-1", "macOS", false)
        .await;
    let foreign_path = format!(
        "/api/v1/tenants/{}/devices/{}",
        apple.id(),
        device.id().await
    );

    server
        .get_as(&foreign_path, apple.token())
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "device-not-found");
    server
        .post_as(format!("{foreign_path}/actions"), apple.token())
        .json(serde_json::json!({"type": "wipe"}))
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "device-not-found");
}

#[tokio::test]
async fn device_action_list_filters_by_state_and_pages() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-1", "macOS", false)
        .await;
    let restart = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "restart"}),
    )
    .await;
    let shutdown = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "shutdown"}),
    )
    .await;
    server
        .delete_as(
            format!("{}/{}", apple.actions_path(&device.id().await), restart.id),
            apple.token(),
        )
        .send()
        .await
        .assert_status(StatusCode::OK);

    let cancelled = list_actions(&server, &apple, &device, "?state=cancelled").await;
    assert_eq!(
        cancelled
            .items
            .iter()
            .map(|action| action.id.as_str())
            .collect::<Vec<_>>(),
        [restart.id.as_str()]
    );
    assert_eq!(cancelled.items[0].state, DeviceActionState::Cancelled);
    let queued = list_actions(&server, &apple, &device, "?state=queued").await;
    assert_eq!(
        queued
            .items
            .iter()
            .map(|action| action.id.as_str())
            .collect::<Vec<_>>(),
        [shutdown.id.as_str()]
    );
    assert_eq!(
        detail(&server, &apple, &device)
            .await
            .summary
            .pending_actions,
        1
    );

    let first = list_actions(&server, &apple, &device, "?limit=1").await;
    let cursor = first.next_cursor.clone().expect("first page has a cursor");
    let second = list_actions(
        &server,
        &apple,
        &device,
        &format!("?limit=1&cursor={cursor}"),
    )
    .await;
    assert_eq!(second.next_cursor, None);
    let mut seen: Vec<String> = first
        .items
        .iter()
        .chain(&second.items)
        .map(|action| action.id.as_str().to_owned())
        .collect();
    seen.sort();
    let mut expected = vec![
        restart.id.as_str().to_owned(),
        shutdown.id.as_str().to_owned(),
    ];
    expected.sort();
    assert_eq!(seen, expected);
}

async fn pin_reads(server: &TestServer, apple: &AppleTenant) -> Vec<AuditEvent> {
    server
        .depot()
        .audit_list(apple.id(), &AuditFilter::All, None, 500)
        .await
        .expect("audit list")
        .items
        .into_iter()
        .filter(|event| event.data.kind() == AuditKind::DeviceActionPinRead)
        .collect()
}

#[tokio::test]
async fn revealing_a_lock_pin_is_recorded_and_an_action_without_one_is_not() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let mac = server
        .apple_enrolled_device(&apple, "UDID-1", "macOS", false)
        .await;
    let phone = server
        .apple_enrolled_device(&apple, "UDID-2", "iPhone", false)
        .await;
    let mac_lock = queue_action(&server, &apple, &mac, serde_json::json!({"type": "lock"})).await;
    let phone_lock =
        queue_action(&server, &apple, &phone, serde_json::json!({"type": "lock"})).await;

    assert!(
        get_action(&server, &apple, &mac, mac_lock.id.as_str())
            .await
            .pin
            .is_some()
    );
    let reads = pin_reads(&server, &apple).await;
    assert_eq!(reads.len(), 1);
    let mac_id = mac.id().await;
    assert!(matches!(
        &reads[0].data,
        AuditData::DeviceActionPinRead { device, action }
            if device.to_string() == mac_id && action.to_string() == mac_lock.id.as_str()
    ));
    assert!(matches!(
        &reads[0].actor,
        AuditActor::Identity { subject, .. } if subject == apple.tenant.owner.as_str()
    ));

    assert_eq!(
        get_action(&server, &apple, &phone, phone_lock.id.as_str())
            .await
            .pin,
        None
    );
    assert_eq!(pin_reads(&server, &apple).await.len(), 1);
}

#[tokio::test]
async fn a_failed_result_records_its_error_chain_in_the_audit_log() {
    let (server, _apns) = server().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(&apple, "UDID-CHAIN", "macOS", false)
        .await;
    let wipe = queue_action(
        &server,
        &apple,
        &device,
        serde_json::json!({"type": "wipe"}),
    )
    .await;
    let chain = plist::Value::Dictionary(plist::Dictionary::from_iter([
        ("ErrorDomain".to_owned(), pstr("MCMDMErrorDomain")),
        ("ErrorCode".to_owned(), plist::Value::Integer(12.into())),
        (
            "USEnglishDescription".to_owned(),
            pstr("the wipe was refused"),
        ),
        ("LocalizedDescription".to_owned(), pstr("wipe refused")),
    ]));
    device
        .report_with(
            wipe.id.as_str(),
            "Error",
            vec![("ErrorChain", plist::Value::Array(vec![chain]))],
        )
        .await
        .assert_status(StatusCode::OK);

    let events = server
        .depot()
        .audit_list(&apple.tenant.id, &AuditFilter::All, None, 500)
        .await
        .unwrap()
        .items;
    let results: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.data {
            AuditData::DeviceCommandResult {
                command,
                request_type,
                errors,
                ..
            } => Some((command.clone(), request_type.clone(), errors.clone())),
            _ => None,
        })
        .collect();
    let wipes: Vec<_> = results
        .iter()
        .filter(|(command, _, _)| command.as_str() == wipe.id.as_str())
        .collect();
    assert_eq!(wipes.len(), 1, "{results:?}");
    let (_, request_type, errors) = wipes[0];
    assert!(request_type.is_some());
    assert_eq!(
        errors,
        &vec![DeviceError {
            domain: Some("MCMDMErrorDomain".to_owned()),
            code: Some("12".to_owned()),
            message: "the wipe was refused".to_owned(),
        }]
    );
}
