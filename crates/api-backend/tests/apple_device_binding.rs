#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! Apple device binding and the tenant-wide device limit (part 05).

#![allow(clippy::unwrap_used)]

use futures_util::future::join_all;
use mttx_config_schema::ResolvedConfig;
use mttx_testkit::{AppleDeviceIdentity, StatusCode, TestResponseExt, TestServer};

fn with_max_devices(max: u32) -> impl FnOnce(&mut ResolvedConfig) {
    move |config| config.tenant.max_devices = Some(max)
}

#[tokio::test]
async fn a_device_cannot_take_over_another_devices_record_by_claiming_its_udid() {
    let server = TestServer::builder().fake_oidc().build().await;
    let apple = server.apple_tenant().await;
    let victim = server
        .apple_enrolled_device(&apple, "UDID-VICTIM", "iPhone", false)
        .await;
    let before = victim.record().await;
    let attacker = server.apple_device(&apple, "UDID-ATTACKER").await;

    attacker
        .impersonating("UDID-VICTIM", "SER-UDID-VICTIM")
        .authenticate("iPhone")
        .await
        .assert_error(StatusCode::FORBIDDEN, "certificate-mismatch");

    assert_eq!(victim.record().await, before);
}

#[tokio::test]
async fn devices_that_downloaded_profiles_together_cannot_enroll_past_the_tenant_limit() {
    let server = TestServer::builder().fake_oidc().build().await;
    let apple = server.apple_tenant_with(with_max_devices(2)).await;
    let identities: Vec<_> = (1..=4)
        .map(|n| AppleDeviceIdentity::new(&format!("UDID-{n}")))
        .collect();
    let devices = join_all(
        identities
            .iter()
            .map(|identity| server.apple_device_through(&apple, identity)),
    )
    .await;

    let responses = join_all(devices.iter().map(|device| device.authenticate("iPhone"))).await;

    let enrolled = responses
        .iter()
        .filter(|response| response.status == StatusCode::OK)
        .count();
    assert_eq!(enrolled, 2);
    for response in responses
        .into_iter()
        .filter(|response| response.status != StatusCode::OK)
    {
        response.assert_error(StatusCode::FORBIDDEN, "device-limit-reached");
    }
    assert_eq!(
        server
            .depot()
            .tenant_enrolled_device_count(apple.id())
            .await
            .unwrap(),
        2
    );
}

#[tokio::test]
async fn a_full_tenant_still_lets_its_devices_reenroll() {
    let server = TestServer::builder().fake_oidc().build().await;
    let apple = server.apple_tenant_with(with_max_devices(1)).await;
    server
        .apple_enrolled_device(&apple, "UDID-FULL", "iPhone", false)
        .await;
    let again = server.apple_device(&apple, "UDID-FULL").await;
    again
        .authenticate("iPhone")
        .await
        .assert_status(StatusCode::OK);
}
