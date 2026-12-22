//! Apple device management fixtures: a tenant with APNs credentials and an
//! active deployment, enrollment links, SCEP messages and a simulated device
//! that signs its check-ins with an identity certificate.

use crate::util::test_rng;
use std::sync::OnceLock;

use base64::Engine as _;
use http::StatusCode;
use mttx_config_schema::ResolvedConfig;
use mttx_depot::{AppleApnsImport, AppleDeviceRecord, NewAppleApnsRequest, NewAppleEnrollment};
use mttx_domain::{Actor, TenantId};
use ruse::test::TestResponse;

use crate::auth::Credential;
use crate::server::{PUBLIC_URL, TestServer, TestTenant};
use crate::util::minimal_config;

/// The APNs topic of the certificate [`TestServer::apple_tenant`] installs.
pub const APPLE_TOPIC: &str = "com.apple.mgmt.test";

/// The content type of MDM check-in messages.
pub const CHECKIN_CONTENT_TYPE: &str = "application/x-apple-aspen-mdm-checkin";

/// The content type devices use for command results and `Idle`.
pub const RESULT_CONTENT_TYPE: &str = "application/xml";

/// The MDM check-in and command endpoint.
pub const MDM_PATH: &str = "/mdm/apple/mdm";

/// A tenant whose active deployment enables Apple management, plus a fresh
/// enrollment link.
#[derive(Clone, Debug)]
pub struct AppleTenant {
    pub tenant: TestTenant,
    /// The token in the enrollment link `/enroll/apple/{token}`.
    pub enrollment_token: String,
    /// The configuration of the active deployment.
    pub config: ResolvedConfig,
}

impl AppleTenant {
    pub fn id(&self) -> &TenantId {
        &self.tenant.id
    }

    pub fn token(&self) -> &Credential {
        &self.tenant.token
    }

    pub fn enroll_page_path(&self) -> String {
        format!("/enroll/apple/{}", self.enrollment_token)
    }

    pub fn profile_path(&self) -> String {
        format!("/enroll/apple/{}/profile", self.enrollment_token)
    }

    pub fn scep_path(&self) -> String {
        format!("/mdm/apple/scep/{}", self.enrollment_token)
    }

    /// `/api/v1/tenants/{tenant}/devices/{device}`.
    pub fn device_path(&self, device_id: &str) -> String {
        format!("/api/v1/tenants/{}/devices/{device_id}", self.tenant.id)
    }

    /// `/api/v1/tenants/{tenant}/devices/{device}/actions`.
    pub fn actions_path(&self, device_id: &str) -> String {
        format!("{}/actions", self.device_path(device_id))
    }
}

/// An APNs push certificate and key with the topic in the certificate's UID.
pub struct ApnsIdentity {
    pub certificate: apple_certs::Certificate,
    pub certificate_pem: String,
    pub private_key_pem: String,
}

impl ApnsIdentity {
    pub fn generate(topic: &str) -> Self {
        let now = crate::now().unix_timestamp();
        let key = apple_certs::PrivateKey::generate_rsa_2048(&mut test_rng()).expect("APNs key");
        let cert = apple_certs::Certificate::self_signed_with_uid(
            &mut test_rng(),
            &key,
            "Fake APNs",
            topic,
            now - 60,
            now + 3600,
        )
        .expect("APNs certificate");
        Self {
            certificate_pem: cert.to_pem(),
            private_key_pem: key.to_pkcs8_pem().expect("APNs key PEM"),
            certificate: cert,
        }
    }
}

impl TestServer {
    /// A tenant with APNs secrets, an active deployment that enables Apple
    /// enrollment, and an enrollment link.
    pub async fn apple_tenant(&self) -> AppleTenant {
        self.apple_tenant_with(|_| {}).await
    }

    /// Like [`TestServer::apple_tenant`], but `edit` can change the
    /// configuration before it is deployed. `tenant.apple.enrollment` is
    /// already filled in.
    pub async fn apple_tenant_with(&self, edit: impl FnOnce(&mut ResolvedConfig)) -> AppleTenant {
        let tenant = self.tenant().await;
        self.install_apns(&tenant, APPLE_TOPIC).await;
        let mut config = minimal_config(&tenant.id, &tenant.owner);
        config.tenant.apple = Some(
            serde_json::from_value(serde_json::json!({ "enrollment": {} })).expect("apple config"),
        );
        edit(&mut config);
        self.deploy(
            &tenant,
            &serde_json::to_value(&config).expect("encode config"),
        )
        .await;
        let enrollment_token = self.apple_enrollment_link(&tenant).await;
        AppleTenant {
            tenant,
            enrollment_token,
            config,
        }
    }

    /// Make a fresh APNs certificate for `topic` the tenant's active one. This
    /// writes to the depot because the import API checks the certificate
    /// against Apple's real roots, which a test certificate cannot satisfy.
    pub async fn install_apns(&self, tenant: &TestTenant, topic: &str) -> ApnsIdentity {
        let identity = ApnsIdentity::generate(topic);
        let id = format!("aar_{}", crate::new_ulid());
        let now = crate::now();
        let actor = Actor {
            provider: "server".to_owned(),
            subject: tenant.owner.as_str().to_owned(),
            email: Some(tenant.owner.clone()),
        };
        let encrypted_key = self
            .state
            .crypto
            .encrypt_bytes(
                &mttx_api_backend::apple_push::key_purpose(&tenant.id, &id),
                identity.private_key_pem.as_bytes(),
            )
            .expect("encrypt APNs key");
        self.depot()
            .apple_apns_request_create(NewAppleApnsRequest {
                id: id.clone(),
                tenant_id: tenant.id.clone(),
                apple_id: "it@example.test".to_owned(),
                encrypted_key,
                csr_der: None,
                created_by: actor.clone(),
                created_at: now,
            })
            .await
            .expect("create APNs request");
        self.depot()
            .apple_apns_request_complete(
                &tenant.id,
                &id,
                AppleApnsImport {
                    certificate_pem: identity.certificate_pem.clone(),
                    topic: topic.to_owned(),
                    fingerprint: identity.certificate.fingerprint_sha256(),
                    not_before: now.add_seconds(-60),
                    not_after: now.add_seconds(3600),
                    imported_by: actor,
                    imported_at: now,
                },
            )
            .await
            .expect("import APNs certificate");
        identity
    }

    /// Create an Apple enrollment link and return its token.
    pub async fn apple_enrollment_link(&self, tenant: &TestTenant) -> String {
        let created = self
            .post_as(
                format!("/api/v1/tenants/{}/enrollments", tenant.id),
                &tenant.token,
            )
            .json(serde_json::json!({ "platform": "apple" }))
            .send()
            .await
            .assert_status(StatusCode::CREATED)
            .json_value();
        created["token"]
            .as_str()
            .expect("enrollment token")
            .to_owned()
    }

    /// The tenant's current Apple CA certificate, creating the CA if needed.
    pub async fn apple_ca(&self, tenant: &TenantId) -> apple_certs::Certificate {
        self.state
            .apple_pki
            .current_ca(tenant)
            .await
            .expect("tenant Apple CA")
            .1
    }

    /// Download the Profile Service profile for `token`.
    pub async fn apple_profile_service(&self, token: &str) -> ProfileService {
        let response = self
            .get(format!("/enroll/apple/{token}/profile"))
            .send()
            .await
            .assert_status(StatusCode::OK);
        ProfileService::parse(&response.body)
    }

    /// Post signed device attributes to a Profile Service URL.
    pub async fn apple_post_attributes(&self, path: &str, signed: Vec<u8>) -> TestResponse {
        self.post(path)
            .header("content-type", "application/pkcs7-signature")
            .body(signed)
            .send()
            .await
    }

    /// Enroll `identity` through the link `token` up to the enrollment
    /// profile: download the Profile Service profile and answer it with
    /// attributes signed by the device's Apple identity.
    pub async fn apple_enrollment_profile_for(
        &self,
        token: &str,
        identity: &AppleDeviceIdentity,
    ) -> EnrollmentProfile {
        let service = self.apple_profile_service(token).await;
        let response = self
            .apple_post_attributes(
                &service.path(),
                identity.sign_attributes(Some(&service.challenge)),
            )
            .await
            .assert_status(StatusCode::OK);
        EnrollmentProfile::parse(&response.body)
    }

    /// The enrollment profile a new device gets from the link `token`.
    pub async fn apple_enrollment_profile(&self, token: &str) -> EnrollmentProfile {
        let udid = format!("UDID-{}", crate::new_ulid());
        self.apple_enrollment_profile_for(token, &AppleDeviceIdentity::new(&udid))
            .await
    }

    /// Ask the SCEP server in `profile` for a certificate with `challenge`.
    pub async fn apple_scep_request(
        &self,
        tenant: &TenantId,
        profile: &EnrollmentProfile,
        client: &ScepClient,
        challenge: &str,
    ) -> ScepReply {
        let ca = self.apple_ca(tenant).await;
        let response = self
            .post(format!("{}?operation=PKIOperation", profile.scep_path()))
            .header("content-type", "application/x-pki-message")
            .body(client.pkcs_req(&ca, Some(challenge)))
            .send()
            .await
            .assert_status(StatusCode::OK);
        client.read_reply(&response.body)
    }

    /// A device enrolled through the link `token` as far as its identity
    /// certificate. It has not checked in yet.
    pub async fn apple_device_through(
        &self,
        tenant: &TenantId,
        token: &str,
        identity: &AppleDeviceIdentity,
    ) -> AppleDevice<'_> {
        let profile = self.apple_enrollment_profile_for(token, identity).await;
        let client = ScepClient::new();
        let reply = self
            .apple_scep_request(tenant, &profile, &client, &profile.scep_challenge)
            .await;
        AppleDevice {
            server: self,
            tenant: tenant.clone(),
            udid: identity.udid.clone(),
            serial: identity.serial.clone(),
            certificate: reply.certificate.expect("issued certificate"),
            key: client.key,
        }
    }

    /// A device enrolled through a new enrollment link as far as its identity
    /// certificate. It has not checked in yet.
    pub async fn apple_device(&self, tenant: &TenantId, udid: &str) -> AppleDevice<'_> {
        let token = format!("aple_test_{}", crate::new_ulid());
        let now = crate::now();
        self.depot()
            .apple_enrollment_create(NewAppleEnrollment {
                id: format!("aen_{}", crate::new_ulid()),
                tenant_id: tenant.clone(),
                token_sha256: mttx_api_backend::crypto::hash_secret(&token),
                expires_at: now.add_days(1),
                max_devices: None,
                created_at: now,
            })
            .await
            .expect("create enrollment link");
        self.apple_device_through(tenant, &token, &AppleDeviceIdentity::new(udid))
            .await
    }

    /// An enrolled device: Authenticate and TokenUpdate are done, and the
    /// DeviceInformation command queued at enrollment has been answered with
    /// `supervised`. `product_name` is reported in Authenticate, for example
    /// `"iPhone"` or `"macOS"`.
    pub async fn apple_enrolled_device(
        &self,
        tenant: &TenantId,
        udid: &str,
        product_name: &str,
        supervised: bool,
    ) -> AppleDevice<'_> {
        let device = self.apple_device(tenant, udid).await;
        device
            .authenticate(product_name)
            .await
            .assert_status(StatusCode::OK);
        device.token_update(&[]).await.assert_status(StatusCode::OK);
        device.answer_device_information(supervised).await;
        device
    }
}

/// The parts of an enrollment profile a device uses.
#[derive(Clone, Debug)]
pub struct EnrollmentProfile {
    /// The certificate that signed the profile.
    pub signer: apple_certs::Certificate,
    pub plist: plist::Dictionary,
    pub scep_url: String,
    pub scep_challenge: String,
    pub server_url: String,
    pub topic: String,
}

impl EnrollmentProfile {
    pub fn parse(signed: &[u8]) -> Self {
        let parsed = apple_certs::cms_parse_signed_data(signed).expect("signed profile");
        let content = parsed.content.expect("profile content");
        let value: plist::Value = plist::from_bytes(&content).expect("profile plist");
        let plist = value.into_dictionary().expect("profile dictionary");
        let payloads = plist
            .get("PayloadContent")
            .and_then(plist::Value::as_array)
            .expect("PayloadContent");
        let payload = |kind: &str| {
            payloads
                .iter()
                .filter_map(plist::Value::as_dictionary)
                .find(|payload| {
                    payload.get("PayloadType").and_then(plist::Value::as_string) == Some(kind)
                })
                .unwrap_or_else(|| panic!("profile has no {kind} payload"))
        };
        let string = |dict: &plist::Dictionary, key: &str| {
            dict.get(key)
                .and_then(plist::Value::as_string)
                .unwrap_or_else(|| panic!("profile payload has no {key}"))
                .to_owned()
        };
        let scep = payload("com.apple.security.scep");
        let mdm = payload("com.apple.mdm");
        Self {
            signer: parsed.signer_certificate.expect("profile signer"),
            scep_url: string(scep, "URL"),
            scep_challenge: string(scep, "Challenge"),
            server_url: string(mdm, "ServerURL"),
            topic: string(mdm, "Topic"),
            plist: plist.clone(),
        }
    }

    /// The SCEP URL without the server origin.
    pub fn scep_path(&self) -> String {
        self.scep_url
            .strip_prefix(PUBLIC_URL)
            .unwrap_or(&self.scep_url)
            .to_owned()
    }
}

/// The Profile Service profile an enrollment link serves.
#[derive(Clone, Debug)]
pub struct ProfileService {
    pub signer: apple_certs::Certificate,
    pub url: String,
    pub challenge: String,
    pub attributes: Vec<String>,
}

impl ProfileService {
    pub fn parse(signed: &[u8]) -> Self {
        let parsed = apple_certs::cms_parse_signed_data(signed).expect("signed profile");
        let value: plist::Value =
            plist::from_bytes(&parsed.content.expect("profile content")).expect("profile plist");
        let plist = value.into_dictionary().expect("profile dictionary");
        assert_eq!(
            plist.get("PayloadType").and_then(plist::Value::as_string),
            Some("Profile Service")
        );
        let content = plist
            .get("PayloadContent")
            .and_then(plist::Value::as_dictionary)
            .expect("PayloadContent");
        let string = |key: &str| {
            content
                .get(key)
                .and_then(plist::Value::as_string)
                .unwrap_or_else(|| panic!("profile service has no {key}"))
                .to_owned()
        };
        Self {
            signer: parsed.signer_certificate.expect("profile signer"),
            url: string("URL"),
            challenge: string("Challenge"),
            attributes: content
                .get("DeviceAttributes")
                .and_then(plist::Value::as_array)
                .expect("DeviceAttributes")
                .iter()
                .filter_map(plist::Value::as_string)
                .map(str::to_owned)
                .collect(),
        }
    }

    /// The URL without the server origin.
    pub fn path(&self) -> String {
        self.url
            .strip_prefix(PUBLIC_URL)
            .unwrap_or(&self.url)
            .to_owned()
    }
}

/// A CA standing in for Apple's iPhone Device CA. Every [`TestServer`] trusts
/// it.
pub fn fake_apple_device_ca() -> &'static (apple_certs::Certificate, apple_certs::PrivateKey) {
    static CA: OnceLock<(apple_certs::Certificate, apple_certs::PrivateKey)> = OnceLock::new();
    CA.get_or_init(|| {
        let key =
            apple_certs::PrivateKey::generate_rsa_2048(&mut test_rng()).expect("fake Apple CA key");
        let now = crate::now().unix_timestamp();
        let cert = apple_certs::Certificate::self_signed_ca(
            &mut test_rng(),
            &key,
            "Fake Apple iPhone Device CA",
            now - 60,
            now + 86_400,
        )
        .expect("fake Apple CA certificate");
        (cert, key)
    })
}

fn device_identity_key() -> &'static apple_certs::PrivateKey {
    static KEY: OnceLock<apple_certs::PrivateKey> = OnceLock::new();
    KEY.get_or_init(|| {
        apple_certs::PrivateKey::generate_rsa_2048(&mut test_rng()).expect("device identity key")
    })
}

/// The identity a device's maker builds into it, which it signs Profile
/// Service attributes with. Issued by [`fake_apple_device_ca`] unless made
/// with [`AppleDeviceIdentity::issued_by`].
pub struct AppleDeviceIdentity {
    pub udid: String,
    /// `SER-{udid}` by default.
    pub serial: String,
    pub certificate: apple_certs::Certificate,
    pub key: &'static apple_certs::PrivateKey,
}

impl AppleDeviceIdentity {
    pub fn new(udid: &str) -> Self {
        let (ca, ca_key) = fake_apple_device_ca();
        Self::issued_by(udid, ca, ca_key)
    }

    pub fn issued_by(
        udid: &str,
        ca: &apple_certs::Certificate,
        ca_key: &apple_certs::PrivateKey,
    ) -> Self {
        let key = device_identity_key();
        let csr = apple_certs::generate_csr(key, Some(udid), Some("iPhone")).expect("csr");
        let now = crate::now().unix_timestamp();
        let certificate = apple_certs::Certificate::sign_csr(
            &mut test_rng(),
            &csr,
            ca,
            ca_key,
            None,
            None,
            now - 60,
            now + 86_400,
        )
        .expect("device identity certificate");
        Self {
            udid: udid.to_owned(),
            serial: format!("SER-{udid}"),
            certificate,
            key,
        }
    }

    /// Report a different serial number.
    pub fn with_serial(mut self, serial: &str) -> Self {
        self.serial = serial.to_owned();
        self
    }

    /// Profile Service attributes for this device, answering `challenge`.
    pub fn attributes(&self, challenge: Option<&str>) -> Vec<u8> {
        let mut entries = vec![
            ("UDID", pstr(&self.udid)),
            ("SERIAL", pstr(&self.serial)),
            ("PRODUCT", pstr("iPhone17,1")),
            ("VERSION", pstr("22A3354")),
        ];
        if let Some(challenge) = challenge {
            entries.push(("CHALLENGE", pstr(challenge)));
        }
        plist_xml(entries)
    }

    /// [`AppleDeviceIdentity::attributes`] signed with this identity.
    pub fn sign_attributes(&self, challenge: Option<&str>) -> Vec<u8> {
        self.sign(&self.attributes(challenge))
    }

    /// `content` in attached CMS SignedData signed with this identity.
    pub fn sign(&self, content: &[u8]) -> Vec<u8> {
        apple_certs::cms_sign_with_attributes(content, &self.certificate, self.key, &[], true)
            .expect("sign device attributes")
    }
}

/// A SCEP client key and the temporary self-signed certificate it signs
/// requests with.
pub struct ScepClient {
    pub key: apple_certs::PrivateKey,
    pub temporary_certificate: apple_certs::Certificate,
}

/// A decoded SCEP CertRep.
#[derive(Debug)]
pub struct ScepReply {
    /// `pkiStatus`: `"0"` success, `"2"` failure.
    pub status: Option<String>,
    /// The issued certificate on success.
    pub certificate: Option<apple_certs::Certificate>,
}

impl Default for ScepClient {
    fn default() -> Self {
        Self::new()
    }
}

impl ScepClient {
    pub fn new() -> Self {
        let now = crate::now().unix_timestamp();
        let key = apple_certs::PrivateKey::generate_rsa_2048(&mut test_rng()).expect("SCEP key");
        let temporary_certificate = apple_certs::Certificate::self_signed_ca(
            &mut test_rng(),
            &key,
            "scep-device",
            now - 60,
            now + 3600,
        )
        .expect("SCEP temporary certificate");
        Self {
            key,
            temporary_certificate,
        }
    }

    /// A PKCSReq PKIOperation body for a CSR carrying `challenge`, encrypted to
    /// `ca`.
    pub fn pkcs_req(&self, ca: &apple_certs::Certificate, challenge: Option<&str>) -> Vec<u8> {
        let csr = apple_certs::generate_csr_with_challenge(
            &self.key,
            Some("Acme Device"),
            Some("Device"),
            challenge,
        )
        .expect("CSR");
        self.pki_message(ca, &csr, "19")
    }

    /// A PKIOperation body of `message_type` (`"19"` PKCSReq, `"17"`
    /// RenewalReq) wrapping `csr`, signed with the temporary certificate.
    pub fn pki_message(
        &self,
        ca: &apple_certs::Certificate,
        csr: &[u8],
        message_type: &str,
    ) -> Vec<u8> {
        self.pki_message_signed_by(ca, csr, message_type, &self.temporary_certificate)
    }

    /// Like [`ScepClient::pki_message`] but signed with `signer`, which must
    /// match this client's key.
    pub fn pki_message_signed_by(
        &self,
        ca: &apple_certs::Certificate,
        csr: &[u8],
        message_type: &str,
        signer: &apple_certs::Certificate,
    ) -> Vec<u8> {
        let encrypted =
            apple_certs::cms_enveloped_encrypt(&mut test_rng(), csr, ca).expect("encrypt CSR");
        let attributes = vec![
            (scep::OID_SCEP_TRANSACTION_ID.to_vec(), der(0x0c, b"tx-1")),
            (
                scep::OID_SCEP_MESSAGE_TYPE.to_vec(),
                der(0x13, message_type.as_bytes()),
            ),
            (scep::OID_SCEP_SENDER_NONCE.to_vec(), der(0x04, &[7u8; 16])),
        ];
        apple_certs::cms_sign_with_attributes(&encrypted, signer, &self.key, &attributes, true)
            .expect("sign SCEP request")
    }

    /// Decode a CertRep, decrypting the issued certificate on success.
    pub fn read_reply(&self, body: &[u8]) -> ScepReply {
        let parsed = apple_certs::cms_parse_signed_data(body).expect("CertRep");
        let status = parsed
            .attributes
            .iter()
            .find(|(oid, _)| oid.as_slice() == scep::OID_SCEP_PKI_STATUS)
            .and_then(|(_, value)| der_content(value))
            .map(|content| String::from_utf8_lossy(content).into_owned());
        let certificate = if status.as_deref() == Some("0") {
            let inner = apple_certs::cms_enveloped_decrypt(
                &parsed.content.expect("CertRep content"),
                &self.temporary_certificate,
                &self.key,
            )
            .expect("decrypt CertRep");
            apple_certs::cms_parse_signed_data(&inner)
                .expect("degenerate certificates")
                .certificates
                .first()
                .cloned()
        } else {
            None
        };
        ScepReply {
            status,
            certificate,
        }
    }
}

fn der(tag: u8, content: &[u8]) -> Vec<u8> {
    assert!(content.len() < 0x80, "short DER values only");
    let mut out = vec![tag, content.len() as u8];
    out.extend_from_slice(content);
    out
}

fn der_content(value: &[u8]) -> Option<&[u8]> {
    let len = *value.get(1)? as usize;
    if len & 0x80 != 0 {
        return None;
    }
    value.get(2..2 + len)
}

/// Base64 of a detached CMS signature over `body`, as sent in `Mdm-Signature`.
pub fn mdm_signature(
    body: &[u8],
    certificate: &apple_certs::Certificate,
    key: &apple_certs::PrivateKey,
) -> String {
    let signature = apple_certs::cms_sign_with_attributes(body, certificate, key, &[], false)
        .expect("sign MDM request");
    base64::engine::general_purpose::STANDARD.encode(signature)
}

/// Encode a plist dictionary built from `entries` as XML.
pub fn plist_xml(entries: Vec<(&str, plist::Value)>) -> Vec<u8> {
    let mut dict = plist::Dictionary::new();
    for (key, value) in entries {
        dict.insert(key.to_owned(), value);
    }
    let mut out = Vec::new();
    plist::to_writer_xml(&mut out, &plist::Value::Dictionary(dict)).expect("encode plist");
    out
}

pub fn pstr(value: &str) -> plist::Value {
    plist::Value::String(value.to_owned())
}

/// A command the server sent in reply to a device's `Idle` or result.
#[derive(Clone, Debug)]
pub struct AppleCommand {
    pub uuid: String,
    pub request_type: String,
    /// The `Command` dictionary.
    pub command: plist::Dictionary,
}

impl AppleCommand {
    pub fn parse(body: &[u8]) -> Self {
        let value: plist::Value = plist::from_bytes(body).expect("command plist");
        let dict = value.into_dictionary().expect("command dictionary");
        let uuid = dict
            .get("CommandUUID")
            .and_then(plist::Value::as_string)
            .expect("CommandUUID")
            .to_owned();
        let command = dict
            .get("Command")
            .and_then(plist::Value::as_dictionary)
            .expect("Command")
            .clone();
        let request_type = command
            .get("RequestType")
            .and_then(plist::Value::as_string)
            .expect("RequestType")
            .to_owned();
        Self {
            uuid,
            request_type,
            command,
        }
    }

    pub fn string(&self, key: &str) -> Option<&str> {
        self.command.get(key).and_then(plist::Value::as_string)
    }
}

/// A simulated Apple device with an identity certificate. Every request is
/// signed with `Mdm-Signature` unless sent with [`AppleDevice::send_with`].
pub struct AppleDevice<'s> {
    server: &'s TestServer,
    pub tenant: TenantId,
    pub udid: String,
    /// The serial number reported in Authenticate.
    pub serial: String,
    pub certificate: apple_certs::Certificate,
    pub key: apple_certs::PrivateKey,
}

impl<'s> AppleDevice<'s> {
    /// A device reporting `udid` and serial number `SER-{udid}`, signing
    /// with an existing identity.
    pub fn with_identity(
        server: &'s TestServer,
        tenant: &TenantId,
        udid: &str,
        certificate: apple_certs::Certificate,
        key: apple_certs::PrivateKey,
    ) -> Self {
        Self {
            server,
            tenant: tenant.clone(),
            udid: udid.to_owned(),
            serial: format!("SER-{udid}"),
            certificate,
            key,
        }
    }

    /// This device's identity, claiming to be `udid` and `serial`.
    pub fn impersonating(&self, udid: &str, serial: &str) -> AppleDevice<'s> {
        AppleDevice {
            server: self.server,
            tenant: self.tenant.clone(),
            udid: udid.to_owned(),
            serial: serial.to_owned(),
            certificate: self.certificate.clone(),
            key: self.key.clone(),
        }
    }

    /// POST `body` to the MDM endpoint, signed by this device.
    pub async fn send(&self, content_type: &str, body: Vec<u8>) -> TestResponse {
        let signature = mdm_signature(&body, &self.certificate, &self.key);
        self.send_with(content_type, body, Some(&signature)).await
    }

    /// POST `body` with an explicit `Mdm-Signature` header value, or none.
    pub async fn send_with(
        &self,
        content_type: &str,
        body: Vec<u8>,
        signature: Option<&str>,
    ) -> TestResponse {
        let mut request = self
            .server
            .post(MDM_PATH)
            .header("content-type", content_type)
            .body(body);
        if let Some(signature) = signature {
            request = request.header("mdm-signature", signature);
        }
        request.send().await
    }

    /// Send a check-in message of `message_type` with this device's UDID and
    /// the extra `fields`.
    pub async fn checkin(
        &self,
        message_type: &str,
        fields: Vec<(&str, plist::Value)>,
    ) -> TestResponse {
        let mut entries = vec![
            ("MessageType", pstr(message_type)),
            ("UDID", pstr(&self.udid)),
        ];
        entries.extend(fields);
        self.send(CHECKIN_CONTENT_TYPE, plist_xml(entries)).await
    }

    /// Authenticate as a device reporting `product_name`.
    pub async fn authenticate(&self, product_name: &str) -> TestResponse {
        self.checkin(
            "Authenticate",
            vec![
                ("DeviceName", pstr("Test Device")),
                ("Model", pstr("TestModel1,1")),
                ("ModelName", pstr("Test Model")),
                ("OSVersion", pstr("18.0")),
                ("BuildVersion", pstr("22A")),
                ("ProductName", pstr(product_name)),
                ("SerialNumber", pstr(&self.serial)),
                ("Topic", pstr(APPLE_TOPIC)),
            ],
        )
        .await
    }

    /// TokenUpdate with push token `01020304`, push magic `magic-{udid}` and,
    /// when not empty, `unlock_token`.
    pub async fn token_update(&self, unlock_token: &[u8]) -> TestResponse {
        let mut fields = vec![
            ("Topic", pstr(APPLE_TOPIC)),
            ("Token", plist::Value::Data(vec![1, 2, 3, 4])),
            ("PushMagic", pstr(&format!("magic-{}", self.udid))),
        ];
        if !unlock_token.is_empty() {
            fields.push(("UnlockToken", plist::Value::Data(unlock_token.to_vec())));
        }
        self.checkin("TokenUpdate", fields).await
    }

    /// Send `Status: Idle`.
    pub async fn idle(&self) -> TestResponse {
        self.send(
            RESULT_CONTENT_TYPE,
            plist_xml(vec![("Status", pstr("Idle")), ("UDID", pstr(&self.udid))]),
        )
        .await
    }

    /// Send `Idle` and return the command the server replies with.
    pub async fn next_command(&self) -> AppleCommand {
        let response = self.idle().await.assert_status(StatusCode::OK);
        AppleCommand::parse(&response.body)
    }

    /// Report `status` for `command_uuid`, with extra `fields`.
    pub async fn report_with(
        &self,
        command_uuid: &str,
        status: &str,
        fields: Vec<(&str, plist::Value)>,
    ) -> TestResponse {
        let mut entries = vec![
            ("UDID", pstr(&self.udid)),
            ("CommandUUID", pstr(command_uuid)),
            ("Status", pstr(status)),
        ];
        entries.extend(fields);
        self.send(RESULT_CONTENT_TYPE, plist_xml(entries)).await
    }

    /// Report `status` (`Acknowledged`, `Error`, `NotNow`) for `command_uuid`.
    pub async fn report(&self, command_uuid: &str, status: &str) -> TestResponse {
        self.report_with(command_uuid, status, Vec::new()).await
    }

    /// Fetch the next command, which must be DeviceInformation, and answer it
    /// with `IsSupervised = supervised`.
    pub async fn answer_device_information(&self, supervised: bool) {
        let command = self.next_command().await;
        assert_eq!(command.request_type, "DeviceInformation");
        let mut queries = plist::Dictionary::new();
        queries.insert("IsSupervised".to_owned(), plist::Value::Boolean(supervised));
        self.report_with(
            &command.uuid,
            "Acknowledged",
            vec![("QueryResponses", plist::Value::Dictionary(queries))],
        )
        .await
        .assert_status(StatusCode::OK);
    }

    pub async fn record(&self) -> AppleDeviceRecord {
        self.server
            .depot()
            .apple_device_get_by_udid(&self.tenant, &self.udid)
            .await
            .expect("load device")
            .expect("device exists")
    }

    /// The device's ID, once it has authenticated.
    pub async fn id(&self) -> String {
        self.record().await.id
    }
}
