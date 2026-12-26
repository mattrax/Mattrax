#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
#![allow(clippy::unwrap_used)]
//! Device-facing URLs use the tenant's management origin: its default host from
//! `MATTRAX_MANAGEMENT_URL`, or the `management_host` it configures.

use android_dm_policy::ManagementMode;
use android_dm_protocol::{DiscoveryDocument, WELL_KNOWN_ENROLLMENT};
use mttx_config_schema::Text;
use mttx_testkit::{
    AppleDeviceIdentity, StatusCode, TestServer, TestTenant, android_config, camera_policy,
};
use serde_json::json;

const TEMPLATE: &str = "https://{tenant}.manage.mattrax.test";

/// The default management origin the template gives a tenant.
fn default_origin(tenant: &TestTenant) -> String {
    let label = tenant
        .id
        .as_str()
        .trim_start_matches("tnt_")
        .to_ascii_lowercase();
    format!("https://{label}.manage.mattrax.test")
}

#[tokio::test]
async fn enrollment_hands_devices_the_tenants_management_origin() {
    let server = TestServer::builder()
        .fake_oidc()
        .management_url(TEMPLATE)
        .trusted_domains(&["acme.example", "globex.example"])
        .build()
        .await;

    let apple = server.apple_tenant().await;
    let profile = server
        .apple_enrollment_profile_for(&apple, &AppleDeviceIdentity::new("UDID-DEFAULT"))
        .await;
    let origin = default_origin(&apple.tenant);
    assert_eq!(profile.server_url, format!("{origin}/mdm/apple/mdm"));
    assert_eq!(profile.scep_url, format!("{origin}{}", apple.scep_path()));

    let android = server.tenant().await;
    let config = android_config(&android, ManagementMode::DeviceOwner, vec![camera_policy()]);
    server.deploy(&android, &config).await;
    let token = server.enrollment_token(&android.id).await;
    let document: DiscoveryDocument = server
        .mdm_get(format!("{WELL_KNOWN_ENROLLMENT}?token={token}"))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json();
    assert_eq!(document.server_url, default_origin(&android));

    let apple = server
        .apple_tenant_with(|config| {
            config.tenant.domain = Some(Text::Plain("acme.example".to_owned()));
            config.tenant.management_host = Some(Text::Plain("mdm.acme.example".to_owned()));
        })
        .await;
    let profile = server
        .apple_enrollment_profile_for(&apple, &AppleDeviceIdentity::new("UDID-CUSTOM"))
        .await;
    assert_eq!(profile.server_url, "https://mdm.acme.example/mdm/apple/mdm");
    assert_eq!(
        profile.scep_url,
        format!("https://mdm.acme.example{}", apple.scep_path())
    );

    let android = server.tenant().await;
    let mut config = android_config(&android, ManagementMode::DeviceOwner, vec![camera_policy()]);
    config["tenant"]["domain"] = json!("globex.example");
    config["tenant"]["management_host"] = json!("mdm.globex.example");
    server.deploy(&android, &config).await;
    let token = server.enrollment_token(&android.id).await;
    let document: DiscoveryDocument = server
        .mdm_get(format!("{WELL_KNOWN_ENROLLMENT}?token={token}"))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .json();
    assert_eq!(document.server_url, "https://mdm.globex.example");
}
