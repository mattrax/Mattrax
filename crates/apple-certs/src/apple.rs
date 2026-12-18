use crate::{Certificate, Error, PrivateKey, Result};
use plist::Value;
pub static APPLE_APPLICATION_INTEGRATION_2_CERTIFICATION_AUTHORITY: &str =
    include_str!("../assets/apple-application-integration-2-certification-authority.pem");
pub static APPLE_WORLDWIDE_DEVELOPER_RELATIONS_CERTIFICATION_AUTHORITY: &str =
    include_str!("../assets/apple-worldwide-developer-relations-certification-authority.pem");
pub static APPLE_ROOT_CA: &str = include_str!("../assets/apple-root-ca.pem");
pub fn sign_apple_push_csr(
    csr_der: &[u8],
    vendor_cert_pem: &str,
    vendor_key_pem: &str,
) -> Result<Vec<u8>> {
    let cert = Certificate::from_pem(vendor_cert_pem)?;
    let key = PrivateKey::from_pem(vendor_key_pem)?;
    if !cert.matches_private_key(&key) {
        let message = "vendor private key does not match vendor certificate";
        return Err(Error::Key(message.into()));
    }
    key.sign_pkcs1v15_sha256(csr_der)
}
pub fn apple_push_certificate_chain(vendor_cert_pem: &str) -> Result<String> {
    let vendor = Certificate::from_pem(vendor_cert_pem)?;
    let vendor = vendor.to_pem();
    let vendor = vendor.trim_end_matches('\n');
    let wwdr = APPLE_WORLDWIDE_DEVELOPER_RELATIONS_CERTIFICATION_AUTHORITY.trim();
    let root = APPLE_ROOT_CA.trim();
    Ok(format!("{vendor}\n{wwdr}\n{root}"))
}
pub fn apple_push_csr_plist(chain_pem: &str, csr_der: &[u8], signature: &[u8]) -> Result<Vec<u8>> {
    let value = plist::plist!({
        "PushCertCertificateChain": chain_pem, "PushCertRequestCSR": Value::Data(csr_der.to_vec()),
        "PushCertSignature": Value::Data(signature.to_vec()),
    });
    let mut out = Vec::new();
    value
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
pub fn parse_apns_certificate_pem(pem: &str) -> Result<Vec<u8>> {
    let cert = Certificate::from_pem(pem)?;
    Ok(cert.to_der().to_vec())
}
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
        let message = format!("APNs certificate is not valid before {not_before}");
        return Err(Error::Certificate(message));
    }
    if now_unix >= not_after {
        let message = format!("APNs certificate expired at {not_after}");
        return Err(Error::Certificate(message));
    }
    if !leaf.matches_private_key(key) {
        let message = "APNs private key does not match certificate";
        return Err(Error::Key(message.into()));
    }
    let aia = Certificate::from_pem(APPLE_APPLICATION_INTEGRATION_2_CERTIFICATION_AUTHORITY)?;
    let wwdr = Certificate::from_pem(APPLE_WORLDWIDE_DEVELOPER_RELATIONS_CERTIFICATION_AUTHORITY)?;
    let root = Certificate::from_pem(APPLE_ROOT_CA)?;
    if leaf == aia || leaf == wwdr || leaf == root {
        let message = "certificate is a CA certificate, not an APNs leaf certificate";
        return Err(Error::Certificate(message.into()));
    }
    let context = "APNs certificate chain verification failed";
    let chain = leaf.verify_chain(&[aia, wwdr], &[root], now_unix);
    chain.map_err(|err| Error::Certificate(format!("{context}: {err}")))?;
    let subject = leaf.subject();
    let topic = subject
        .user_id
        .ok_or_else(|| Error::Certificate("APNs certificate has no subject UID (topic)".into()))?;
    if !topic.starts_with("com.apple.mgmt.") {
        let message = format!("APNs topic {topic:?} does not start with com.apple.mgmt.");
        return Err(Error::Certificate(message));
    }
    Ok(ApnsCertificateInfo {
        topic,
        not_before,
        not_after,
        fingerprint_sha256: leaf.fingerprint_sha256(),
    })
}
