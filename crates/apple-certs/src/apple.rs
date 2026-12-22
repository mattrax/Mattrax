//! Apple root and intermediate certificates, Apple Push CSRs, and APNs certificate checks.

use plist::{Dictionary, Value};

use crate::{Certificate, Error, PrivateKey, Result};

pub static APPLE_APPLICATION_INTEGRATION_2_CERTIFICATION_AUTHORITY: &str =
    include_str!("../assets/apple-application-integration-2-ca.crt");

pub static APPLE_WORLDWIDE_DEVELOPER_RELATIONS_CERTIFICATION_AUTHORITY: &str =
    include_str!("../assets/apple-wwdr-g3-ca.crt");

pub static APPLE_ROOT_CA: &str = include_str!("../assets/apple-root-ca.crt");

/// The CA that issues the identity certificate built into every iPhone, iPad
/// and Mac. Devices sign Profile Service responses with that identity. It
/// expired in 2014 but still issues device certificates, so only signatures
/// are checked against it.
pub static APPLE_IPHONE_DEVICE_CA: &str = include_str!("../assets/apple-iphone-device-ca.crt");

/// Sign an Apple Push CSR with a vendor certificate key (PKCS#1 v1.5 SHA-256).
pub fn sign_apple_push_csr(
    csr_der: &[u8],
    vendor_cert_pem: &str,
    vendor_key_pem: &str,
) -> Result<Vec<u8>> {
    let cert = Certificate::from_pem(vendor_cert_pem)?;
    let key = PrivateKey::from_pem(vendor_key_pem)?;
    if !cert.matches_private_key(&key) {
        return Err(Error::Key(
            "vendor private key does not match vendor certificate".into(),
        ));
    }
    key.sign_pkcs1v15_sha256(csr_der)
}

/// Build the vendor certificate + WWDR intermediate + Apple root chain PEM.
pub fn apple_push_certificate_chain(vendor_cert_pem: &str) -> Result<String> {
    let vendor = Certificate::from_pem(vendor_cert_pem)?;
    let vendor_pem = vendor.to_pem();
    let vendor_pem = vendor_pem.trim_end_matches('\n');
    let wwdr = APPLE_WORLDWIDE_DEVELOPER_RELATIONS_CERTIFICATION_AUTHORITY.trim();
    let root = APPLE_ROOT_CA.trim();
    Ok(format!("{vendor_pem}\n{wwdr}\n{root}"))
}

/// Build the XML plist submitted for Apple Push certificate issuance.
pub fn apple_push_csr_plist(chain_pem: &str, csr_der: &[u8], signature: &[u8]) -> Result<Vec<u8>> {
    let mut dict = Dictionary::new();
    dict.insert(
        "PushCertCertificateChain".to_string(),
        Value::String(chain_pem.to_string()),
    );
    dict.insert(
        "PushCertRequestCSR".to_string(),
        Value::Data(csr_der.to_vec()),
    );
    dict.insert(
        "PushCertSignature".to_string(),
        Value::Data(signature.to_vec()),
    );
    let mut out = Vec::new();
    Value::Dictionary(dict)
        .to_writer_xml(&mut out)
        .map_err(|err| Error::Apple(format!("failed to encode plist: {err}")))?;
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ApnsCertificateInfo {
    pub topic: String,
    pub not_before: i64,
    pub not_after: i64,
    pub fingerprint_sha256: String,
}

/// Parse a PEM-encoded APNs certificate into DER bytes.
pub fn parse_apns_certificate_pem(pem: &str) -> Result<Vec<u8>> {
    let cert = Certificate::from_pem(pem)?;
    Ok(cert.to_der().to_vec())
}

/// Validate an APNs leaf certificate and private key and extract its topic.
pub fn validate_apns_certificate(
    cert_der: &[u8],
    key: &PrivateKey,
    now_unix: i64,
) -> Result<ApnsCertificateInfo> {
    let leaf = Certificate::from_der(cert_der)
        .map_err(|err| Error::Certificate(format!("invalid APNs certificate: {err}")))?;
    let not_before = leaf.not_before();
    let not_after = leaf.not_after();
    if now_unix < not_before {
        return Err(Error::Certificate(format!(
            "APNs certificate is not valid before {not_before}"
        )));
    }
    if now_unix >= not_after {
        return Err(Error::Certificate(format!(
            "APNs certificate expired at {not_after}"
        )));
    }
    if !leaf.matches_private_key(key) {
        return Err(Error::Key(
            "APNs private key does not match certificate".into(),
        ));
    }
    let aia = Certificate::from_pem(APPLE_APPLICATION_INTEGRATION_2_CERTIFICATION_AUTHORITY)?;
    let wwdr = Certificate::from_pem(APPLE_WORLDWIDE_DEVELOPER_RELATIONS_CERTIFICATION_AUTHORITY)?;
    let root = Certificate::from_pem(APPLE_ROOT_CA)?;
    if leaf == aia || leaf == wwdr || leaf == root {
        return Err(Error::Certificate(
            "certificate is a CA certificate, not an APNs leaf certificate".into(),
        ));
    }
    leaf.verify_chain(&[aia, wwdr], &[root], now_unix)
        .map_err(|err| {
            Error::Certificate(format!("APNs certificate chain verification failed: {err}"))
        })?;
    let subject = leaf.subject();
    let topic = subject
        .user_id
        .ok_or_else(|| Error::Certificate("APNs certificate has no subject UID (topic)".into()))?;
    if !topic.starts_with("com.apple.mgmt.") {
        return Err(Error::Certificate(format!(
            "APNs topic {topic:?} does not start with com.apple.mgmt."
        )));
    }
    Ok(ApnsCertificateInfo {
        topic,
        not_before,
        not_after,
        fingerprint_sha256: leaf.fingerprint_sha256(),
    })
}
