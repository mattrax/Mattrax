use super::*;

#[test]
fn offline_fact_change_reconciles_activation_without_server() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_single(
        serde_json::json!({"cameraDisabled": true}),
        Some(serde_json::json!({"os_version": ">= 14"})),
    );
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000E",
        ManagementMode::DeviceOwner,
    );
    assert_eq!(
        platform.applied_settings().get("cameraDisabled"),
        Some(&Value::Bool(true))
    );
    let sync_count = server.requests().len();

    let mut info = futures_executor::block_on(platform.device_info()).expect("device info");
    info.os_version = "13".to_owned();
    info.sdk_int = 33;
    platform.set_device_info(info.clone());
    platform.set_network_online(false);
    let snapshot = engine.on_event(OsEvent::ProfileChanged);
    assert!(
        snapshot
            .declarations()
            .iter()
            .any(|entry| { entry.state == "inactive" || entry.state == "released" })
    );
    assert!(platform.applied_settings().is_empty());
    assert!(
        platform
            .release_log()
            .iter()
            .any(|(_, setting)| setting == "cameraDisabled")
    );
    assert_eq!(server.requests().len(), sync_count);
    platform.set_network_online(true);
    info.os_version = "14".to_owned();
    info.sdk_int = 34;
    platform.set_device_info(info);
    let _ = engine.on_event(OsEvent::ProfileChanged);
    assert_eq!(
        platform.applied_settings().get("cameraDisabled"),
        Some(&Value::Bool(true))
    );
    engine.stop().expect("stop");
}

#[test]
fn removing_policy_releases_unmanaged_settings() {
    let server = TestServer::new();
    let (manifest, declarations) =
        compile_single(serde_json::json!({"cameraDisabled": true}), None);
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000H",
        ManagementMode::DeviceOwner,
    );
    assert_eq!(platform.applied_settings().len(), 1);

    let (empty_manifest, empty_decls) = compile_single(serde_json::json!({}), None);
    server.set_manifest(empty_manifest, empty_decls);
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error().is_none(),
        "error: {:?}",
        snapshot.last_error()
    );
    assert!(platform.applied_settings().is_empty());
    assert!(
        platform
            .release_log()
            .iter()
            .any(|(scope, setting)| *scope == DpmScope::Device && setting == "cameraDisabled")
    );
    engine.stop().expect("stop");
}

#[test]
fn unsupported_declaration_leaves_previous_state_intact() {
    let server = TestServer::new();
    let id = android_dm_declarations::PolicyId::parse("pol_01ARZ3NDEKTSV4RRFFQ69G5FAV").unwrap();
    let validated = PolicyDocument {
        platform: PolicyPlatform::Android,
        id: None,
        conditions: None,
        payload: PolicyPayload {
            settings: BTreeMap::from([("cameraDisabled".to_owned(), Value::Bool(true))]),
        },
    }
    .validate()
    .expect("valid");
    let compiled = android_dm_declarations::compile_policy(id.clone(), "p", &validated);
    let manifest = Manifest::from_declarations(&compiled.declarations);
    let declarations = compiled
        .declarations
        .iter()
        .map(|d| ((d.id().clone(), d.token().clone()), d.clone()))
        .collect();
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000Q",
        ManagementMode::DeviceOwner,
    );
    assert_eq!(
        platform.applied_settings().get("cameraDisabled"),
        Some(&Value::Bool(true))
    );

    let config_id = DeclarationId::new("pol_01ARZ3NDEKTSV4RRFFQ69G5FAV:configuration").unwrap();
    let activation_id = DeclarationId::new("pol_01ARZ3NDEKTSV4RRFFQ69G5FAV:activation").unwrap();
    let new_config = Declaration::configuration(
        config_id.clone(),
        BTreeMap::from([
            ("cameraDisabled".to_owned(), SettingValue::Bool(true)),
            ("launchMissiles".to_owned(), SettingValue::Bool(true)),
        ]),
    );
    let activation = Declaration::activation(activation_id, None, vec![config_id.clone()]);
    let new_manifest = Manifest::from_declarations(&[new_config.clone(), activation.clone()]);
    let new_decls = BTreeMap::from([
        (
            (new_config.id().clone(), new_config.token().clone()),
            new_config,
        ),
        (
            (activation.id().clone(), activation.token().clone()),
            activation,
        ),
    ]);
    server.set_manifest(new_manifest, new_decls);
    let snapshot = engine.submit_intent(Intent::SyncNow);
    assert!(
        snapshot.last_error().is_none(),
        "sync error: {:?}",
        snapshot.last_error()
    );
    assert_eq!(
        platform.applied_settings().get("cameraDisabled"),
        Some(&Value::Bool(true))
    );
    assert!(!platform.applied_settings().contains_key("launchMissiles"));
    assert!(
        platform
            .apply_log()
            .iter()
            .all(|(_, setting, _)| setting != "launchMissiles")
    );
    assert!(platform.release_log().is_empty());
    let status = declaration_state(&snapshot, &config_id.to_string()).expect("config status");
    assert_eq!(status.state, "unsupported");
    assert!(
        status
            .error
            .as_deref()
            .unwrap_or("")
            .contains("unknown_setting")
    );
    engine.stop().expect("stop");
}

#[test]
fn unsupported_predicate_does_not_apply_declaration() {
    let server = TestServer::new();
    let (manifest, declarations) = compile_single(
        serde_json::json!({"cameraDisabled": true}),
        Some(serde_json::json!({"magic_fact": true})),
    );
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000G",
        ManagementMode::DeviceOwner,
    );
    let snapshot = engine.snapshot();
    assert!(platform.applied_settings().is_empty());
    assert!(platform.apply_log().is_empty());
    assert!(snapshot.declarations().iter().any(|entry| {
        entry.state == "unsupported" && entry.error.as_deref().unwrap_or("").contains("magic_fact")
    }));
    engine.stop().expect("stop");
}

#[test]
fn conflicting_settings_are_reported_not_applied() {
    let server = TestServer::new();
    let config_a = Declaration::configuration(
        DeclarationId::new("pol_01ARZ3NDEKTSV4RRFFQ69G5FAV:configuration").unwrap(),
        BTreeMap::from([(
            "updates.freezePeriods".to_owned(),
            SettingValue::Json(serde_json::json!({"start": "01:00"})),
        )]),
    );
    let config_b = Declaration::configuration(
        DeclarationId::new("pol_01ARZ3NDEKTSV4RRFFQ69G5FAW:configuration").unwrap(),
        BTreeMap::from([(
            "updates.freezePeriods".to_owned(),
            SettingValue::Json(serde_json::json!({"start": "02:00"})),
        )]),
    );
    let activation = Declaration::activation(
        DeclarationId::new("pol_01ARZ3NDEKTSV4RRFFQ69G5FAZ:activation").unwrap(),
        None,
        vec![config_a.id().clone(), config_b.id().clone()],
    );
    let declarations_list = vec![config_a, config_b, activation];
    let manifest = Manifest::from_declarations(&declarations_list);
    let declarations = declarations_list
        .into_iter()
        .map(|declaration| {
            (
                (declaration.id().clone(), declaration.token().clone()),
                declaration,
            )
        })
        .collect();
    server.set_manifest(manifest, declarations);
    let platform = Arc::new(FakePlatform::new());
    let engine = enroll_with_url(
        &server,
        Arc::clone(&platform),
        "tnt_01J0000000000000000000000C",
        ManagementMode::DeviceOwner,
    );
    let snapshot = engine.snapshot();
    assert!(platform.applied_settings().is_empty());
    assert!(
        snapshot.declarations().iter().any(|entry| {
            entry.state == "failed" && entry.error.as_deref() == Some("conflicting-settings")
        }),
        "snapshot declarations: {:?}",
        snapshot.declarations()
    );
    engine.stop().expect("stop");
}
