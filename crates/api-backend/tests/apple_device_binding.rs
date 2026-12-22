#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! Apple devices are bound to the certificates issued to them: a device proves
//! its UDID and serial number with its Apple device identity before it gets a
//! SCEP challenge, and every check-in must come from the certificate bound to
//! the device it names.

#![allow(clippy::unwrap_used)]

use futures_util::future::join_all;
use mttx_api_backend::crypto::hash_secret;
use mttx_depot::{AppleDeviceState, NewAppleEnrollment};
use mttx_testkit::{
    AppleDevice, AppleDeviceIdentity, AppleTenant, ScepClient, StatusCode, TestResponseExt,
    TestServer, plist_xml, pstr,
};

const LOGIN_CLAIM: &str = "groups=mattrax-users";

fn with_max_devices(max: u32) -> impl FnOnce(&mut mttx_config_schema::ResolvedConfig) {
    move |config| {
        config
            .tenant
            .apple
            .as_mut()
            .unwrap()
            .enrollment
            .as_mut()
            .unwrap()
            .max_devices = Some(max);
    }
}

async fn enrollment_link(server: &TestServer, apple: &AppleTenant, max_devices: u32) -> String {
    let token = format!("aple_test_{}", mttx_testkit::new_ulid());
    let now = mttx_testkit::now();
    server
        .depot()
        .apple_enrollment_create(NewAppleEnrollment {
            id: format!("aen_{}", mttx_testkit::new_ulid()),
            tenant_id: apple.id().clone(),
            token_sha256: hash_secret(&token),
            expires_at: now.add_days(1),
            max_devices: Some(max_devices),
            created_at: now,
        })
        .await
        .unwrap();
    token
}

#[tokio::test]
async fn a_device_cannot_take_over_another_devices_record_by_claiming_its_udid() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let victim = server
        .apple_enrolled_device(apple.id(), "UDID-VICTIM", "iPhone", false)
        .await;
    let before = victim.record().await;
    let attacker = server.apple_device(apple.id(), "UDID-ATTACKER").await;

    attacker
        .impersonating("UDID-VICTIM", "SER-UDID-VICTIM")
        .authenticate("iPhone")
        .await
        .assert_error(StatusCode::FORBIDDEN, "certificate-mismatch");

    assert_eq!(victim.record().await, before);
}

#[tokio::test]
async fn a_certificate_cannot_act_as_another_device_on_any_message() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let victim = server
        .apple_enrolled_device(apple.id(), "UDID-VICTIM", "iPhone", false)
        .await;
    let attacker = server
        .apple_enrolled_device(apple.id(), "UDID-ATTACKER", "iPhone", false)
        .await;
    let victim_before = victim.record().await;
    let attacker_before = attacker.record().await;
    let imposter = attacker.impersonating("UDID-VICTIM", "SER-UDID-VICTIM");

    for response in [
        imposter.authenticate("iPhone").await,
        imposter.token_update(&[]).await,
        imposter.checkin("CheckOut", Vec::new()).await,
        imposter
            .checkin("UserAuthenticate", vec![("UserID", pstr("user-1"))])
            .await,
        imposter
            .checkin("DeclarativeManagement", vec![("Endpoint", pstr("tokens"))])
            .await,
        imposter.checkin("GetBootstrapToken", Vec::new()).await,
        imposter
            .checkin(
                "SetBootstrapToken",
                vec![("BootstrapToken", plist::Value::Data(vec![1]))],
            )
            .await,
        imposter
            .checkin(
                "GetToken",
                vec![("TokenServiceType", pstr("com.apple.maid"))],
            )
            .await,
        imposter.checkin("Teleport", Vec::new()).await,
        imposter.idle().await,
        imposter.report("cmd_1", "Acknowledged").await,
    ] {
        response.assert_error(StatusCode::FORBIDDEN, "certificate-mismatch");
    }

    assert_eq!(victim.record().await, victim_before);
    assert_eq!(attacker.record().await, attacker_before);
}

#[tokio::test]
async fn messages_without_a_udid_are_refused_once_a_device_is_enrolled() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(apple.id(), "UDID-1", "iPhone", false)
        .await;

    device
        .send("application/xml", plist_xml(vec![("Status", pstr("Idle"))]))
        .await
        .assert_error(StatusCode::FORBIDDEN, "certificate-mismatch");
}

#[tokio::test]
async fn authenticate_must_report_the_serial_number_the_device_proved() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let device = server.apple_device(apple.id(), "UDID-1").await;

    device
        .impersonating("UDID-1", "SER-OTHER")
        .authenticate("iPhone")
        .await
        .assert_error(StatusCode::FORBIDDEN, "certificate-mismatch");
    assert!(
        server
            .depot()
            .apple_device_get_by_udid(apple.id(), "UDID-1")
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn a_known_device_must_keep_its_serial_number() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(apple.id(), "UDID-1", "iPhone", false)
        .await;
    let before = device.record().await;
    let other = server
        .apple_device_through(
            apple.id(),
            &apple.enrollment_token,
            &AppleDeviceIdentity::new("UDID-1").with_serial("SER-OTHER"),
        )
        .await;

    other
        .authenticate("iPhone")
        .await
        .assert_error(StatusCode::FORBIDDEN, "serial-number-mismatch");
    assert_eq!(device.record().await, before);
}

#[tokio::test]
async fn device_attributes_must_be_signed_by_an_apple_device_identity() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let service = server.apple_profile_service(&apple.enrollment_token).await;
    let genuine = AppleDeviceIdentity::new("UDID-1");
    let now = mttx_testkit::now().unix_timestamp();
    let not_apple_key =
        apple_certs::PrivateKey::generate_rsa_2048(&mut mttx_testkit::test_rng()).unwrap();
    let not_apple = apple_certs::Certificate::self_signed_ca(
        &mut mttx_testkit::test_rng(),
        &not_apple_key,
        "Not Apple",
        now - 60,
        now + 3600,
    )
    .unwrap();
    let forged = AppleDeviceIdentity::issued_by("UDID-1", &not_apple, &not_apple_key);
    let tenant_identity = server.apple_device(apple.id(), "UDID-2").await;
    let signed_by_tenant_identity = apple_certs::cms_sign_with_attributes(
        &genuine.attributes(Some(&service.challenge)),
        &tenant_identity.certificate,
        &tenant_identity.key,
        &[],
        true,
    )
    .unwrap();

    for body in [
        genuine.attributes(Some(&service.challenge)),
        forged.sign_attributes(Some(&service.challenge)),
        signed_by_tenant_identity,
    ] {
        server
            .apple_post_attributes(&service.path(), body)
            .await
            .assert_error(StatusCode::FORBIDDEN, "invalid-device-attributes");
    }
}

#[tokio::test]
async fn device_attributes_must_answer_this_links_challenge() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let other_link = server.apple_enrollment_link(&apple.tenant).await;
    let service = server.apple_profile_service(&apple.enrollment_token).await;
    let other_service = server.apple_profile_service(&other_link).await;
    let identity = AppleDeviceIdentity::new("UDID-1");

    for challenge in [
        None,
        Some(other_service.challenge.as_str()),
        Some("4102444800.forged"),
    ] {
        server
            .apple_post_attributes(&service.path(), identity.sign_attributes(challenge))
            .await
            .assert_error(StatusCode::FORBIDDEN, "invalid-device-attributes");
    }
}

#[tokio::test]
async fn device_attributes_need_a_udid_and_serial_number() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let service = server.apple_profile_service(&apple.enrollment_token).await;
    let identity = AppleDeviceIdentity::new("UDID-1");

    for attributes in [
        plist_xml(vec![
            ("SERIAL", pstr("SER-1")),
            ("CHALLENGE", pstr(&service.challenge)),
        ]),
        plist_xml(vec![
            ("UDID", pstr("UDID-1")),
            ("SERIAL", pstr("")),
            ("CHALLENGE", pstr(&service.challenge)),
        ]),
    ] {
        server
            .apple_post_attributes(&service.path(), identity.sign(&attributes))
            .await
            .assert_error(StatusCode::BAD_REQUEST, "invalid-device-attributes");
    }
}

#[tokio::test]
async fn a_device_enrollment_challenge_issues_only_one_certificate() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let profile = server
        .apple_enrollment_profile_for(&apple.enrollment_token, &AppleDeviceIdentity::new("UDID-1"))
        .await;
    let device = ScepClient::new();
    let replayer = ScepClient::new();
    let issued = server
        .apple_scep_request(apple.id(), &profile, &device, &profile.scep_challenge)
        .await;
    assert_eq!(issued.status.as_deref(), Some("0"));

    let replayed = server
        .apple_scep_request(apple.id(), &profile, &replayer, &profile.scep_challenge)
        .await;

    assert_eq!(replayed.status.as_deref(), Some("2"));
    assert!(replayed.certificate.is_none());
}

#[tokio::test]
async fn reenrolling_moves_the_device_to_its_new_certificate() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let first = server
        .apple_enrolled_device(apple.id(), "UDID-1", "iPhone", false)
        .await;
    let id = first.id().await;

    let second = server
        .apple_device_through(
            apple.id(),
            &apple.enrollment_token,
            &AppleDeviceIdentity::new("UDID-1"),
        )
        .await;
    second
        .authenticate("iPhone")
        .await
        .assert_status(StatusCode::OK);
    second.token_update(&[]).await.assert_status(StatusCode::OK);

    let record = second.record().await;
    assert_eq!(record.id, id);
    assert_eq!(record.state, AppleDeviceState::Enrolled);
    first
        .token_update(&[])
        .await
        .assert_error(StatusCode::BAD_REQUEST, "unknown-device");
}

#[tokio::test]
async fn a_renewed_certificate_stays_bound_to_its_device() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let device = server
        .apple_enrolled_device(apple.id(), "UDID-1", "iPhone", false)
        .await;
    let other = server
        .apple_enrolled_device(apple.id(), "UDID-2", "iPhone", false)
        .await;
    let ca = server.apple_ca(apple.id()).await;
    let client = ScepClient {
        key: device.key.clone(),
        temporary_certificate: device.certificate.clone(),
    };
    let csr = apple_certs::generate_csr(&device.key, Some("Acme"), Some("Device")).unwrap();
    let reply = client.read_reply(
        &server
            .post(format!("{}?operation=PKIOperation", apple.scep_path()))
            .body(client.pki_message(&ca, &csr, "17"))
            .send()
            .await
            .assert_status(StatusCode::OK)
            .body,
    );
    let renewed = AppleDevice::with_identity(
        &server,
        apple.id(),
        "UDID-1",
        reply.certificate.expect("renewed certificate"),
        device.key.clone(),
    );

    renewed
        .impersonating("UDID-2", "SER-UDID-2")
        .authenticate("iPhone")
        .await
        .assert_error(StatusCode::FORBIDDEN, "certificate-mismatch");
    renewed
        .authenticate("iPhone")
        .await
        .assert_status(StatusCode::OK);
    renewed
        .token_update(&[])
        .await
        .assert_status(StatusCode::OK);
    assert_eq!(renewed.id().await, device.id().await);
    assert_ne!(renewed.id().await, other.id().await);
}

#[tokio::test]
async fn devices_that_downloaded_profiles_together_cannot_enroll_past_the_tenant_limit() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant_with(with_max_devices(2)).await;
    let identities: Vec<_> = (1..=4)
        .map(|n| AppleDeviceIdentity::new(&format!("UDID-{n}")))
        .collect();
    let devices = join_all(identities.iter().map(|identity| {
        server.apple_device_through(apple.id(), &apple.enrollment_token, identity)
    }))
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
        server.depot().apple_device_count(apple.id()).await.unwrap(),
        2
    );
}

#[tokio::test]
async fn a_full_tenant_still_lets_its_devices_reenroll() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant_with(with_max_devices(1)).await;
    let device = server
        .apple_enrolled_device(apple.id(), "UDID-1", "iPhone", false)
        .await;

    let reenrolled = server
        .apple_device_through(
            apple.id(),
            &apple.enrollment_token,
            &AppleDeviceIdentity::new("UDID-1"),
        )
        .await;

    reenrolled
        .authenticate("iPhone")
        .await
        .assert_status(StatusCode::OK);
    assert_eq!(reenrolled.id().await, device.id().await);
}

#[tokio::test]
async fn a_link_limit_counts_only_devices_enrolled_through_that_link() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let link = enrollment_link(&server, &apple, 1).await;
    let first = server
        .apple_device_through(apple.id(), &link, &AppleDeviceIdentity::new("UDID-1"))
        .await;
    let second = server
        .apple_device_through(apple.id(), &link, &AppleDeviceIdentity::new("UDID-2"))
        .await;
    let elsewhere = server
        .apple_device_through(
            apple.id(),
            &apple.enrollment_token,
            &AppleDeviceIdentity::new("UDID-3"),
        )
        .await;
    elsewhere
        .authenticate("iPhone")
        .await
        .assert_status(StatusCode::OK);

    first
        .authenticate("iPhone")
        .await
        .assert_status(StatusCode::OK);
    second
        .authenticate("iPhone")
        .await
        .assert_error(StatusCode::FORBIDDEN, "device-limit-reached");
}

#[tokio::test]
async fn concurrent_first_use_creates_one_tenant_ca() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;

    let cas = join_all((0..8).map(|_| server.apple_ca(apple.id()))).await;

    assert!(cas.windows(2).all(|pair| pair[0] == pair[1]));
}
