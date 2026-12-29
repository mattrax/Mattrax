use std::collections::BTreeSet;

use apple_certs::{Certificate, PrivateKey};
use http::Method;
use mttx_domain::EntropyRng;
use mttx_testkit::{Credential, TestRequest};
use serde_json::Value;

use super::profiles::*;
use super::*;
use crate::access::PUBLIC_URL;
use crate::reply::Failure;
use crate::state::Env;
use crate::tenant::model::DeviceModel;

impl AppleWorld {
    pub(super) fn apple_rng<'a>(&self, env: &'a Env) -> EntropyRng<'a> {
        EntropyRng::new(&*env.shared.entropy)
    }

    pub(super) fn apple_random(&self, env: &Env) -> u64 {
        let mut bytes = [0_u8; 8];
        env.shared.entropy.fill_bytes(&mut bytes);
        u64::from_le_bytes(bytes)
    }

    /// Sends a device-facing request and judges it: no 5xx, and no secret the
    /// world issued echoed back.
    pub(super) async fn apple_send(
        &self,
        env: &Env,
        replica: usize,
        method: Method,
        path: &str,
        headers: Vec<(&'static str, String)>,
        body: Option<Vec<u8>>,
    ) -> Result<Raw, Failure> {
        let replica = env.replicas.slot(replica);
        let label = format!("{method} {path} on replica {replica}");
        let mut request: TestRequest<'_> =
            TestRequest::new(&*env.replicas.at(replica).router, method, path);
        for (name, value) in headers {
            request = request.header(name, value);
        }
        if let Some(body) = body {
            request = request.body(body);
        }
        let response = request.send().await;
        let status = response.status.as_u16();
        let lossy = String::from_utf8_lossy(&response.body).into_owned();
        if status >= 500 {
            return Err(Failure::new(
                "no-5xx",
                format!("{label} returned {status}: {lossy}"),
            ));
        }
        for secret in env.secrets.iter() {
            if lossy.contains(secret.as_str()) {
                return Err(Failure::new(
                    "no-secret-echo",
                    format!("{label} echoed a secret"),
                ));
            }
        }
        Ok(Raw {
            status,
            body: response.body,
        })
    }

    /// A signed-in GET, with the DPoP proof the server checks.
    pub(super) async fn apple_get_as(
        &self,
        env: &Env,
        replica: usize,
        path: &str,
        credential: &Credential,
    ) -> Result<Raw, Failure> {
        let url = format!("{PUBLIC_URL}{path}");
        let proof = credential.key.proof_at(
            "GET",
            &url,
            Some(&credential.secret),
            env.shared.now_unix(),
            &env.shared.jti(),
        );
        self.apple_send(
            env,
            replica,
            Method::GET,
            path,
            vec![
                ("authorization", format!("DPoP {}", credential.secret)),
                ("dpop", proof),
            ],
            None,
        )
        .await
    }

    /// Posts `body` to the MDM endpoint, signed by the device's certificate.
    pub(super) async fn apple_mdm(
        &self,
        env: &Env,
        replica: usize,
        device: &DeviceModel,
        content_type: &str,
        body: Vec<u8>,
    ) -> Result<Raw, Failure> {
        let apple = device.platform.apple();
        let signature = apple_certs::cms_sign_with_attributes(
            &body,
            &apple.certificate,
            &apple.scep_key,
            &[],
            false,
        )
        .map_err(|error| Failure::new("setup", format!("signing an MDM request: {error}")))?;
        self.apple_send(
            env,
            replica,
            Method::POST,
            MDM_PATH,
            vec![
                ("content-type", content_type.to_owned()),
                (
                    "mdm-signature",
                    base64::engine::general_purpose::STANDARD.encode(signature),
                ),
            ],
            Some(body),
        )
        .await
    }

    /// Sends a check-in message from the device.
    pub(super) async fn apple_checkin(
        &self,
        env: &Env,
        replica: usize,
        device: &DeviceModel,
        message_type: &str,
        fields: Vec<(&str, plist::Value)>,
    ) -> Result<Raw, Failure> {
        let mut entries = vec![
            ("MessageType", text(message_type)),
            ("UDID", text(&device.platform.apple().udid)),
        ];
        entries.extend(fields);
        let reply = self
            .apple_mdm(
                env,
                replica,
                device,
                CHECKIN_CONTENT_TYPE,
                plist_xml(entries),
            )
            .await?;
        judge_unrecorded_checkin(device, message_type, &reply)?;
        Ok(reply)
    }

    /// The declarations a device is sent: every identifier is listed once, and
    /// the declaration fetched under each listed identifier is that identifier,
    /// with the server token the list gave.
    pub(crate) async fn declarations_agree(
        &self,
        env: &Env,
        replica: usize,
        device: &DeviceModel,
    ) -> Result<(), Failure> {
        let items = self
            .apple_checkin(
                env,
                replica,
                device,
                "DeclarativeManagement",
                vec![("Endpoint", text("declaration-items"))],
            )
            .await?;
        expect_raw(&items, "declarations-agree")?;
        let items: Value = serde_json::from_slice(&items.body).map_err(|error| {
            Failure::new(
                "declarations-agree",
                format!("declaration items are not JSON: {error}"),
            )
        })?;
        let lists = [
            ("Activations", "activation"),
            ("Assets", "asset"),
            ("Configurations", "configuration"),
            ("Management", "management"),
        ];
        let mut listed = BTreeSet::new();
        for (list, kind) in lists {
            for entry in items["Declarations"][list].as_array().into_iter().flatten() {
                let (Some(identifier), Some(token)) =
                    (entry["Identifier"].as_str(), entry["ServerToken"].as_str())
                else {
                    return Err(Failure::new(
                        "declarations-agree",
                        format!(
                            "a {kind} in the declaration items has no identifier or token: {entry}"
                        ),
                    ));
                };
                if !listed.insert(identifier.to_owned()) {
                    return Err(Failure::new(
                        "declarations-agree",
                        format!(
                            "the declaration items for {} list {identifier} twice",
                            device.platform.apple().udid
                        ),
                    ));
                }
                let reply = self
                    .apple_checkin(
                        env,
                        replica,
                        device,
                        "DeclarativeManagement",
                        vec![(
                            "Endpoint",
                            text(&format!("declaration/{kind}/{identifier}")),
                        )],
                    )
                    .await?;
                expect_raw(&reply, "declarations-agree")?;
                let declaration: Value = serde_json::from_slice(&reply.body).map_err(|error| {
                    Failure::new(
                        "declarations-agree",
                        format!("{identifier} is not JSON: {error}"),
                    )
                })?;
                if declaration["Identifier"].as_str() != Some(identifier)
                    || declaration["ServerToken"].as_str() != Some(token)
                {
                    return Err(Failure::new(
                        "declarations-agree",
                        format!(
                            "{identifier} is listed with token {token} but fetched as {declaration}"
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Sends a SCEP PKCSReq for a CSR carrying `challenge`, and returns the
    /// certificate it was issued, or `None` when the server refused it.
    pub(super) async fn apple_scep(
        &self,
        env: &Env,
        replica: usize,
        profile: &EnrollmentProfile,
        key: &PrivateKey,
        temporary: &Certificate,
        challenge: &str,
    ) -> Result<Option<Certificate>, Failure> {
        let csr = apple_certs::generate_csr_with_challenge(
            key,
            Some("Acme Device"),
            Some("Device"),
            Some(challenge),
        )
        .map_err(|error| Failure::new("setup", format!("building a CSR: {error}")))?;
        let encrypted =
            apple_certs::cms_enveloped_encrypt(&mut self.apple_rng(env), &csr, &profile.ca)
                .map_err(|error| Failure::new("setup", format!("encrypting a CSR: {error}")))?;
        let mut nonce = [0_u8; 16];
        env.shared.entropy.fill_bytes(&mut nonce);
        let transaction = format!("tx-{:016x}", self.apple_random(env));
        let attributes = vec![
            (
                scep::OID_SCEP_TRANSACTION_ID.to_vec(),
                der(0x13, transaction.as_bytes()),
            ),
            (scep::OID_SCEP_MESSAGE_TYPE.to_vec(), der(0x13, b"19")),
            (scep::OID_SCEP_SENDER_NONCE.to_vec(), der(0x04, &nonce)),
        ];
        let message =
            apple_certs::cms_sign_with_attributes(&encrypted, temporary, key, &attributes, true)
                .map_err(|error| {
                    Failure::new("setup", format!("signing a SCEP request: {error}"))
                })?;
        let reply = self
            .apple_send(
                env,
                replica,
                Method::POST,
                &format!("{}?operation=PKIOperation", profile.scep_path),
                vec![("content-type", "application/x-pki-message".to_owned())],
                Some(message),
            )
            .await?;
        if reply.status != 200 {
            return Err(Failure::new(
                "apple-scep",
                format!("a PKIOperation returned {}", reply.describe()),
            ));
        }
        let parsed = apple_certs::cms_parse_signed_data(&reply.body)
            .map_err(|error| Failure::new("apple-scep", format!("CertRep: {error}")))?;
        let status = parsed
            .attributes
            .iter()
            .find(|(oid, _)| oid.as_slice() == scep::OID_SCEP_PKI_STATUS)
            .and_then(|(_, value)| der_content(value))
            .map(|content| String::from_utf8_lossy(content).into_owned());
        match status.as_deref() {
            Some("0") => {
                let content = parsed.content.ok_or_else(|| {
                    Failure::new("apple-scep", "a successful CertRep has no content")
                })?;
                let inner = apple_certs::cms_enveloped_decrypt(&content, temporary, key)
                    .map_err(|error| Failure::new("apple-scep", format!("CertRep: {error}")))?;
                let certificate = apple_certs::cms_parse_signed_data(&inner)
                    .map_err(|error| Failure::new("apple-scep", format!("CertRep: {error}")))?
                    .certificates
                    .first()
                    .cloned()
                    .ok_or_else(|| {
                        Failure::new("apple-scep", "a successful CertRep has no certificate")
                    })?;
                Ok(Some(certificate))
            }
            Some("2") => Ok(None),
            other => Err(Failure::new(
                "apple-scep",
                format!("a CertRep has pkiStatus {other:?}"),
            )),
        }
    }
}

/// A check-in from a device the server holds no record for is answered only
/// for Authenticate: any other message is refused as an unknown device.
pub(crate) fn judge_unrecorded_checkin(
    device: &DeviceModel,
    message_type: &str,
    reply: &Raw,
) -> Result<(), Failure> {
    if device.server.as_ref().is_some() || message_type == "Authenticate" {
        return Ok(());
    }
    if reply.status != 400 || reply.code().as_deref() != Some("unknown-device") {
        return Err(Failure::new(
            "unknown-device",
            format!(
                "a device with no record sent {message_type}, answered {}",
                reply.describe()
            ),
        ));
    }
    Ok(())
}
