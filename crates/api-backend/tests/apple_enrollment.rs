#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! Apple enrollment (part 05): the signed-in profile download, the Profile
//! Service, and SCEP issuance from single-use challenges.

#![allow(clippy::unwrap_used)]

use mttx_testkit::{
    AppleDevice, AppleDeviceIdentity, ScepClient, StatusCode, TestResponseExt, TestServer,
};

#[tokio::test]
async fn the_profile_download_needs_a_signed_in_person() {
    let server = TestServer::builder().fake_oidc().build().await;
    let apple = server.apple_tenant().await;
    server
        .get(apple.profile_path())
        .send()
        .await
        .assert_error(StatusCode::UNAUTHORIZED, "sign-in-required");
}

#[tokio::test]
async fn unknown_enrollment_tenants_are_not_found() {
    let server = TestServer::builder().fake_oidc().build().await;
    let apple = server.apple_tenant().await;
    server
        .get_as("/enroll/mtenr_unknown/apple/profile", &apple.tenant.token)
        .send()
        .await
        .assert_error(StatusCode::NOT_FOUND, "enrollment-not-found");
}

#[tokio::test]
async fn the_profile_service_refuses_attributes_without_its_sealed_challenge() {
    let server = TestServer::builder().fake_oidc().build().await;
    let apple = server.apple_tenant().await;
    let identity = AppleDeviceIdentity::new("UDID-NO-CHALLENGE");
    server
        .apple_post_attributes(
            &format!("/mdm/apple/enroll/{}", apple.id()),
            identity.sign_attributes(None),
        )
        .await
        .assert_error(StatusCode::FORBIDDEN, "invalid-device-attributes");
}

#[tokio::test]
async fn the_enrollment_profile_names_the_tenants_scep_endpoint() {
    let server = TestServer::builder().fake_oidc().build().await;
    let apple = server.apple_tenant().await;
    let profile = server
        .apple_enrollment_profile_for(&apple, &AppleDeviceIdentity::new("UDID-1"))
        .await;
    assert_eq!(profile.scep_path(), apple.scep_path());
}

#[tokio::test]
async fn an_owner_can_download_a_shared_device_profile() {
    let server = TestServer::builder().fake_oidc().build().await;
    let apple = server.apple_tenant().await;
    server
        .get_as(
            format!("{}?user=shared", apple.profile_path()),
            &apple.tenant.token,
        )
        .send()
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn scep_issues_a_certificate_the_device_can_check_in_with() {
    let server = TestServer::builder().fake_oidc().build().await;
    let apple = server.apple_tenant().await;
    let profile = server
        .apple_enrollment_profile_for(&apple, &AppleDeviceIdentity::new("UDID-1"))
        .await;
    let ca = server.apple_ca(apple.id()).await;
    let client = ScepClient::new();
    let reply = server
        .apple_scep_request(apple.id(), &profile, &client, &profile.scep_challenge)
        .await;

    assert_eq!(reply.status.as_deref(), Some("0"));
    let certificate = reply.certificate.expect("issued certificate");
    certificate.verify_signed_by(&ca).unwrap();
    assert!(certificate.matches_private_key(&client.key));
    let device = AppleDevice::with_identity(&server, apple.id(), "UDID-1", certificate, client.key);
    device
        .authenticate("iPhone")
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn a_scep_challenge_can_only_be_used_once() {
    let server = TestServer::builder().fake_oidc().build().await;
    let apple = server.apple_tenant().await;
    let profile = server
        .apple_enrollment_profile_for(&apple, &AppleDeviceIdentity::new("UDID-ONCE"))
        .await;
    let first = server
        .apple_scep_request(
            apple.id(),
            &profile,
            &ScepClient::new(),
            &profile.scep_challenge,
        )
        .await;
    assert_eq!(first.status.as_deref(), Some("0"));
    let second = server
        .apple_scep_request(
            apple.id(),
            &profile,
            &ScepClient::new(),
            &profile.scep_challenge,
        )
        .await;
    assert_ne!(second.status.as_deref(), Some("0"));
}

#[tokio::test]
async fn scep_refuses_unknown_challenges() {
    let server = TestServer::builder().fake_oidc().build().await;
    let apple = server.apple_tenant().await;
    let profile = server
        .apple_enrollment_profile_for(&apple, &AppleDeviceIdentity::new("UDID-UNKNOWN"))
        .await;
    let reply = server
        .apple_scep_request(apple.id(), &profile, &ScepClient::new(), "not-issued")
        .await;
    assert_ne!(reply.status.as_deref(), Some("0"));
}

#[tokio::test]
async fn scep_serves_the_tenant_ca_and_capabilities() {
    let server = TestServer::builder().fake_oidc().build().await;
    let apple = server.apple_tenant().await;
    server
        .get(format!("{}?operation=GetCACaps", apple.scep_path()))
        .send()
        .await
        .assert_status(StatusCode::OK);
    server
        .get(format!("{}?operation=GetCACert", apple.scep_path()))
        .send()
        .await
        .assert_status(StatusCode::OK);
}
