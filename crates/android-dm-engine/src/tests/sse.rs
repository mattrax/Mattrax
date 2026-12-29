use super::*;

#[test]
fn sse_stream_syncs_on_connect_and_on_wake_event() {
    let server = TestServer::new();
    server.state().sse_enabled = true;
    let platform = Arc::new(FakePlatform::new());
    let engine =
        Engine::new(temp_data_dir(), Arc::clone(&platform) as Arc<dyn Platform>).expect("engine");
    engine.start().expect("start");
    server.enroll_by_url(
        "tnt_01J0000000000000000000000K",
        vec![ManagementMode::DeviceOwner],
    );
    let snapshot = engine.submit_intent(Intent::EnrollUri {
        uri: server.enrollment_link(
            "tnt_01J0000000000000000000000K",
            ManagementMode::DeviceOwner,
        ),
    });
    let snapshot = complete_handoff(&server, &engine, &snapshot);
    assert!(snapshot.enrolled(), "error: {:?}", snapshot.last_error());
    let changed = Arc::clone(&server.state().changed);
    let mut state = server.state();
    let mut waits = 0;
    while !state.synced_after_wake() {
        assert!(waits < 100, "no sync was requested after the wake event");
        waits += 1;
        state = changed
            .wait_timeout(state, std::time::Duration::from_millis(100))
            .expect("server state")
            .0;
    }
    drop(state);
    engine.stop().expect("stop");
}
