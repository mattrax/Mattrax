#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::disallowed_macros,
    reason = "test code reads the wall clock and OS randomness"
)]
//! Apple enrollment: the enrollment page, the signed enrollment profile and
//! SCEP certificate issuance.

#![allow(clippy::unwrap_used)]

use mttx_api_backend::crypto::hash_secret;
use mttx_depot::{NewAppleEnrollment, NewAppleScepChallenge};
use mttx_domain::Timestamp;
use mttx_testkit::{
    APPLE_TOPIC, AppleDevice, AppleDeviceIdentity, AppleTenant, ProfileService, ScepClient,
    StatusCode, TestResponseExt, TestServer,
};

const LOGIN_CLAIM: &str = "groups=mattrax-users";

async fn tenant_ca(server: &TestServer, apple: &AppleTenant) -> apple_certs::Certificate {
    server.apple_ca(apple.id()).await
}

async fn scep(server: &TestServer, apple: &AppleTenant, body: Vec<u8>) -> Vec<u8> {
    server
        .post(format!("{}?operation=PKIOperation", apple.scep_path()))
        .header("content-type", "application/x-pki-message")
        .body(body)
        .send()
        .await
        .assert_status(StatusCode::OK)
        .body
        .to_vec()
}

/// Insert an enrollment link for `apple`'s tenant that expires at `expires_at`.
async fn enrollment_link(
    server: &TestServer,
    apple: &AppleTenant,
    expires_at: Timestamp,
) -> String {
    let token = format!("aple_test_{}", mttx_testkit::new_ulid());
    server
        .depot()
        .apple_enrollment_create(NewAppleEnrollment {
            id: format!("aen_{}", mttx_testkit::new_ulid()),
            tenant_id: apple.id().clone(),
            token_sha256: hash_secret(&token),
            expires_at,
            max_devices: None,
            created_at: mttx_testkit::now(),
        })
        .await
        .unwrap();
    token
}

#[tokio::test]
async fn enrollment_links_report_the_configured_settings() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server
        .apple_tenant_with(|config| {
            let enrollment = config
                .tenant
                .apple
                .as_mut()
                .unwrap()
                .enrollment
                .as_mut()
                .unwrap();
            enrollment.code = Some(mttx_config_schema::Text::Plain("1234".to_owned()));
            enrollment.max_devices = Some(5);
        })
        .await;
    let created: mttx_api::EnrollmentCreated = server
        .post_as(
            format!("/api/v1/tenants/{}/enrollments", apple.id()),
            apple.token(),
        )
        .json(serde_json::json!({"platform": "apple", "expires_in_seconds": 600}))
        .send()
        .await
        .assert_status(StatusCode::CREATED)
        .json();

    assert!(created.token.starts_with("aple_"));
    assert_eq!(
        created.url,
        format!("http://mattrax.test/enroll/apple/{}", created.token)
    );
    let details = created.apple.expect("apple details");
    assert_eq!(
        details.profile_url,
        format!("http://mattrax.test/enroll/apple/{}/profile", created.token)
    );
    assert!(details.code_required);
    assert_eq!(details.max_devices, Some(5));
    server
        .get(format!("/enroll/apple/{}", created.token))
        .send()
        .await
        .assert_status(StatusCode::OK);
}

#[tokio::test]
async fn enroll_page_links_to_the_profile() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;

    let page = server
        .get(apple.enroll_page_path())
        .send()
        .await
        .assert_status(StatusCode::OK)
        .text();

    assert!(page.contains("Download enrollment profile"));
    assert!(page.contains(&format!("href=\"{}\"", apple.profile_path())));
}

#[tokio::test]
async fn unknown_enrollment_links_are_not_found() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    server.apple_tenant().await;

    for path in [
        "/enroll/apple/aple_unknown",
        "/enroll/apple/aple_unknown/profile",
        "/mdm/apple/scep/aple_unknown?operation=GetCACert",
    ] {
        server
            .get(path)
            .send()
            .await
            .assert_error(StatusCode::NOT_FOUND, "enrollment-not-found");
    }
}

#[tokio::test]
async fn expired_enrollment_links_are_gone() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let token = enrollment_link(&server, &apple, mttx_testkit::now().add_seconds(-1)).await;

    for path in [
        format!("/enroll/apple/{token}"),
        format!("/enroll/apple/{token}/profile"),
    ] {
        server
            .get(path)
            .send()
            .await
            .assert_error(StatusCode::GONE, "enrollment-expired");
    }
}

#[tokio::test]
async fn the_link_serves_a_profile_service_that_asks_for_the_device_identity() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;

    let response = server
        .get(apple.profile_path())
        .send()
        .await
        .assert_status(StatusCode::OK);
    assert_eq!(
        response.header("content-type"),
        Some("application/x-apple-aspen-config")
    );
    let service = ProfileService::parse(&response.body);

    service
        .signer
        .verify_signed_by(&tenant_ca(&server, &apple).await)
        .unwrap();
    assert_eq!(service.path(), apple.profile_path());
    assert!(service.attributes.contains(&"UDID".to_owned()));
    assert!(service.attributes.contains(&"SERIAL".to_owned()));
}

#[tokio::test]
async fn signed_device_attributes_get_an_enrollment_profile_for_this_server() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;

    let profile = server
        .apple_enrollment_profile_for(&apple.enrollment_token, &AppleDeviceIdentity::new("UDID-1"))
        .await;

    profile
        .signer
        .verify_signed_by(&tenant_ca(&server, &apple).await)
        .unwrap();
    assert_eq!(profile.topic, APPLE_TOPIC);
    assert_eq!(profile.server_url, "http://mattrax.test/mdm/apple/mdm");
    assert_eq!(profile.scep_path(), apple.scep_path());
}

#[tokio::test]
async fn each_profile_download_gets_a_new_scep_challenge() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;

    let first = server
        .apple_enrollment_profile(&apple.enrollment_token)
        .await;
    let second = server
        .apple_enrollment_profile(&apple.enrollment_token)
        .await;

    assert_ne!(first.scep_challenge, second.scep_challenge);
}

#[tokio::test]
async fn unenroll_removes_the_profile_the_device_installed() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let profile = server
        .apple_enrollment_profile(&apple.enrollment_token)
        .await;
    let device = server
        .apple_enrolled_device(apple.id(), "UDID-1", "iPhone", false)
        .await;
    server
        .post_as(apple.actions_path(&device.id().await), apple.token())
        .json(serde_json::json!({"type": "unenroll"}))
        .send()
        .await
        .assert_status(StatusCode::CREATED);

    let command = device.next_command().await;

    assert_eq!(command.request_type, "RemoveProfile");
    assert_eq!(
        command.string("Identifier"),
        profile.plist["PayloadIdentifier"].as_string()
    );
}

#[tokio::test]
async fn enrollment_code_gates_the_profile() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let code = "p@ss w+rd&x";
    let apple = server
        .apple_tenant_with(|config| {
            let enrollment = config
                .tenant
                .apple
                .as_mut()
                .unwrap()
                .enrollment
                .as_mut()
                .unwrap();
            enrollment.code = Some(mttx_config_schema::Text::Plain(code.to_owned()));
        })
        .await;
    let encoded = "p%40ss%20w%2Brd%26x";

    let page = server.get(apple.enroll_page_path()).send().await.text();
    assert!(page.contains("Enter the enrollment code"), "{page}");
    assert!(!page.contains("/profile"));

    server
        .get(apple.profile_path())
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "invalid-enrollment-code");
    server
        .get(format!("{}?code=wrong", apple.profile_path()))
        .send()
        .await
        .assert_error(StatusCode::FORBIDDEN, "invalid-enrollment-code");

    let page = server
        .get(format!("{}?code={encoded}", apple.enroll_page_path()))
        .send()
        .await
        .text();
    let link = format!("{}?code={encoded}", apple.profile_path());
    assert!(page.contains(&link), "{page}");
    server.get(link).send().await.assert_status(StatusCode::OK);
}

#[tokio::test]
async fn new_devices_are_refused_a_profile_once_the_device_limit_is_reached() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server
        .apple_tenant_with(|config| {
            config
                .tenant
                .apple
                .as_mut()
                .unwrap()
                .enrollment
                .as_mut()
                .unwrap()
                .max_devices = Some(1);
        })
        .await;
    let device = server.apple_device(apple.id(), "UDID-1").await;
    device
        .authenticate("iPhone")
        .await
        .assert_status(StatusCode::OK);
    let new_device = AppleDeviceIdentity::new("UDID-2");

    let service = server.apple_profile_service(&apple.enrollment_token).await;
    server
        .apple_post_attributes(
            &service.path(),
            new_device.sign_attributes(Some(&service.challenge)),
        )
        .await
        .assert_error(StatusCode::FORBIDDEN, "device-limit-reached");
    server
        .apple_enrollment_profile_for(&apple.enrollment_token, &AppleDeviceIdentity::new("UDID-1"))
        .await;

    device
        .checkin("CheckOut", Vec::new())
        .await
        .assert_status(StatusCode::OK);
    server
        .apple_enrollment_profile_for(&apple.enrollment_token, &new_device)
        .await;
}

#[tokio::test]
async fn scep_serves_the_tenant_ca_and_capabilities() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;

    let ca = server
        .get(format!("{}?operation=GetCACert", apple.scep_path()))
        .send()
        .await
        .assert_status(StatusCode::OK);
    assert_eq!(ca.body.as_ref(), tenant_ca(&server, &apple).await.to_der());

    let caps = server
        .get(format!("{}?operation=GetCACaps", apple.scep_path()))
        .send()
        .await
        .assert_status(StatusCode::OK)
        .text();
    assert!(caps.contains("POSTPKIOperation"), "{caps}");

    server
        .get(format!("{}?operation=Nonsense", apple.scep_path()))
        .send()
        .await
        .assert_error(StatusCode::BAD_REQUEST, "invalid-scep");
}

#[tokio::test]
async fn scep_issues_a_certificate_the_device_can_check_in_with() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let profile = server
        .apple_enrollment_profile_for(&apple.enrollment_token, &AppleDeviceIdentity::new("UDID-1"))
        .await;
    let ca = tenant_ca(&server, &apple).await;
    let client = ScepClient::new();

    let reply = client.read_reply(
        &scep(
            &server,
            &apple,
            client.pkcs_req(&ca, Some(&profile.scep_challenge)),
        )
        .await,
    );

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
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let profile = server
        .apple_enrollment_profile(&apple.enrollment_token)
        .await;
    let ca = tenant_ca(&server, &apple).await;
    let client = ScepClient::new();
    let request = client.pkcs_req(&ca, Some(&profile.scep_challenge));
    let first = client.read_reply(&scep(&server, &apple, request.clone()).await);
    assert_eq!(first.status.as_deref(), Some("0"));

    let replay = client.read_reply(&scep(&server, &apple, request).await);

    assert_eq!(replay.status.as_deref(), Some("2"));
    assert!(replay.certificate.is_none());
}

#[tokio::test]
async fn scep_refuses_missing_or_unknown_challenges() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let ca = tenant_ca(&server, &apple).await;
    let client = ScepClient::new();

    for challenge in [None, Some(""), Some("not-a-challenge")] {
        let reply =
            client.read_reply(&scep(&server, &apple, client.pkcs_req(&ca, challenge)).await);
        assert_eq!(
            reply.status.as_deref(),
            Some("2"),
            "challenge {challenge:?}"
        );
    }
}

#[tokio::test]
async fn scep_refuses_an_expired_challenge() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let ca = tenant_ca(&server, &apple).await;
    let enrollment = server
        .depot()
        .apple_enrollment_get_by_token(&hash_secret(&apple.enrollment_token))
        .await
        .unwrap()
        .unwrap();
    let challenge = "expired-challenge";
    let now = mttx_testkit::now();
    server
        .depot()
        .apple_scep_challenge_create(NewAppleScepChallenge {
            challenge_sha256: hash_secret(challenge),
            tenant_id: apple.id().clone(),
            enrollment_id: enrollment.id,
            udid: "UDID-1".to_owned(),
            serial_number: "SER-UDID-1".to_owned(),
            expires_at: now.add_seconds(-1),
            created_at: now.add_minutes(-16),
        })
        .await
        .unwrap();
    let client = ScepClient::new();

    let reply =
        client.read_reply(&scep(&server, &apple, client.pkcs_req(&ca, Some(challenge))).await);

    assert_eq!(reply.status.as_deref(), Some("2"));
}

#[tokio::test]
async fn a_challenge_only_works_at_the_enrollment_link_that_issued_it() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let other = server.apple_tenant().await;
    let other_profile = server
        .apple_enrollment_profile(&other.enrollment_token)
        .await;
    let ca = tenant_ca(&server, &apple).await;
    let client = ScepClient::new();

    let reply = client.read_reply(
        &scep(
            &server,
            &apple,
            client.pkcs_req(&ca, Some(&other_profile.scep_challenge)),
        )
        .await,
    );

    assert_eq!(reply.status.as_deref(), Some("2"));
}

#[tokio::test]
async fn a_scep_challenge_still_works_after_the_link_expires() {
    // The enrollment link only gates downloading the profile. A device that
    // downloaded it in time can finish SCEP within the challenge's lifetime.
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let token = enrollment_link(&server, &apple, mttx_testkit::now().add_seconds(2)).await;
    let profile = server.apple_enrollment_profile(&token).await;
    let ca = tenant_ca(&server, &apple).await;
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    server
        .get(format!("/enroll/apple/{token}/profile"))
        .send()
        .await
        .assert_error(StatusCode::GONE, "enrollment-expired");
    let client = ScepClient::new();

    let reply = client.read_reply(
        &server
            .post(format!("/mdm/apple/scep/{token}?operation=PKIOperation"))
            .body(client.pkcs_req(&ca, Some(&profile.scep_challenge)))
            .send()
            .await
            .assert_status(StatusCode::OK)
            .body,
    );

    assert_eq!(reply.status.as_deref(), Some("0"));
}

#[tokio::test]
async fn renewal_requires_a_live_certificate_from_this_tenant() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let ca = tenant_ca(&server, &apple).await;
    let device = server.apple_device(apple.id(), "UDID-1").await;
    device
        .authenticate("iPhone")
        .await
        .assert_status(StatusCode::OK);
    let client = ScepClient {
        key: device.key.clone(),
        temporary_certificate: device.certificate.clone(),
    };
    let csr = apple_certs::generate_csr(&device.key, Some("Acme"), Some("Device")).unwrap();

    // Signed with the issued identity: renewed.
    let renewed =
        client.read_reply(&scep(&server, &apple, client.pki_message(&ca, &csr, "17")).await);
    assert_eq!(renewed.status.as_deref(), Some("0"));

    // Signed with a self-signed certificate: refused.
    let stranger = ScepClient::new();
    let csr = apple_certs::generate_csr(&stranger.key, Some("Acme"), Some("Device")).unwrap();
    let refused =
        stranger.read_reply(&scep(&server, &apple, stranger.pki_message(&ca, &csr, "17")).await);
    assert_eq!(refused.status.as_deref(), Some("2"));

    device
        .checkin("CheckOut", Vec::new())
        .await
        .assert_status(StatusCode::OK);
    let csr = apple_certs::generate_csr(&device.key, Some("Acme"), Some("Device")).unwrap();
    let revoked =
        client.read_reply(&scep(&server, &apple, client.pki_message(&ca, &csr, "17")).await);
    assert_eq!(revoked.status.as_deref(), Some("2"));
}

#[tokio::test]
async fn renewal_with_another_tenants_certificate_is_refused() {
    let server = TestServer::builder().login_claim(LOGIN_CLAIM).build().await;
    let apple = server.apple_tenant().await;
    let other = server.apple_tenant().await;
    let ca = tenant_ca(&server, &apple).await;
    let foreign = server.apple_device(other.id(), "UDID-1").await;
    let client = ScepClient {
        key: foreign.key.clone(),
        temporary_certificate: foreign.certificate.clone(),
    };
    let csr = apple_certs::generate_csr(&foreign.key, Some("Acme"), Some("Device")).unwrap();

    let reply =
        client.read_reply(&scep(&server, &apple, client.pki_message(&ca, &csr, "17")).await);

    assert_eq!(reply.status.as_deref(), Some("2"));
}
