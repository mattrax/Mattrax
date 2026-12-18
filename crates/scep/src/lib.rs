use apple_certs::{Certificate, PrivateKey};
use base64::Engine as _;
use der::Decode as _;
use der::Encode as _;
use der::Tag;
use der::asn1::Any;
use std::fmt;
use x509_parser::cri_attributes::ParsedCriAttribute;
use x509_parser::prelude::FromDer;
pub const OID_SCEP_MESSAGE_TYPE: [u64; 8] = [2, 16, 840, 1, 113733, 1, 9, 2];
pub const OID_SCEP_PKI_STATUS: [u64; 8] = [2, 16, 840, 1, 113733, 1, 9, 3];
pub const OID_SCEP_FAIL_INFO: [u64; 8] = [2, 16, 840, 1, 113733, 1, 9, 4];
pub const OID_SCEP_SENDER_NONCE: [u64; 8] = [2, 16, 840, 1, 113733, 1, 9, 5];
pub const OID_SCEP_RECIPIENT_NONCE: [u64; 8] = [2, 16, 840, 1, 113733, 1, 9, 6];
pub const OID_SCEP_TRANSACTION_ID: [u64; 8] = [2, 16, 840, 1, 113733, 1, 9, 7];
#[derive(Debug)]
pub struct ScepError(String);
impl ScepError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}
impl fmt::Display for ScepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ScepError {}
pub type Result<T> = std::result::Result<T, ScepError>;
fn err<T>(message: impl Into<String>) -> Result<T> {
    Err(ScepError::new(message))
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageType {
    CertRep = 3,
    RenewalReq = 17,
    UpdateReq = 18,
    PKCSReq = 19,
    CertPoll = 20,
    GetCert = 21,
    GetCRL = 22,
}
impl MessageType {
    fn from_str(value: &str) -> Option<Self> {
        Some(match value.trim().parse::<u8>().ok()? {
            3 => Self::CertRep,
            17 => Self::RenewalReq,
            18 => Self::UpdateReq,
            19 => Self::PKCSReq,
            20 => Self::CertPoll,
            21 => Self::GetCert,
            22 => Self::GetCRL,
            _ => return None,
        })
    }
}
#[derive(Clone, Debug)]
pub enum Operation {
    GetCACert,
    GetCACaps,
    GetNextCACert,
    PkiOperation { body: Vec<u8> },
}
pub fn parse_operation(query: &str, body: &[u8]) -> Result<Operation> {
    let param = |name: &str| {
        query.rsplit('&').find_map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (key == name).then_some(value)
        })
    };
    let operation =
        param("operation").ok_or_else(|| ScepError::new("missing operation parameter"))?;
    match operation {
        "GetCACert" => Ok(Operation::GetCACert),
        "GetCACaps" => Ok(Operation::GetCACaps),
        "GetNextCACert" => Ok(Operation::GetNextCACert),
        "PKIOperation" => {
            let body = if body.is_empty() {
                let message = param("message")
                    .ok_or_else(|| ScepError::new("missing PKIOperation message"))?;
                let decoded = mttx_domain::percent_decode(message).map_err(ScepError::new)?;
                let decoded = base64::engine::general_purpose::STANDARD.decode(decoded.as_bytes());
                decoded.map_err(|error| ScepError::new(format!("invalid SCEP message: {error}")))?
            } else {
                body.to_vec()
            };
            Ok(Operation::PkiOperation { body })
        }
        other => err(format!("unknown SCEP operation '{other}'")),
    }
}
pub fn cacaps() -> &'static [u8] {
    b"Renewal\nSHA-1\nSHA-256\nAES\nDES3\nSCEPStandard\nPOSTPKIOperation\n"
}
pub fn cacert_response(ca_cert: &Certificate) -> (&'static str, Vec<u8>) {
    ("application/x-x509-ca-cert", ca_cert.to_der().to_vec())
}
pub fn next_cacert_response(ca_cert: &Certificate) -> (&'static str, Vec<u8>) {
    cacert_response(ca_cert)
}
#[derive(Clone, Debug)]
pub struct ScepRequest {
    pub message_type: MessageType,
    pub transaction_id: String,
    pub sender_nonce: Vec<u8>,
    pub signer_certificate: Certificate,
    pub encrypted_content: Vec<u8>,
}
fn attribute_content(attributes: &[(Vec<u64>, Vec<u8>)], oid: &[u64]) -> Option<Vec<u8>> {
    let (_, value) = attributes
        .iter()
        .find(|(found, _)| found.as_slice() == oid)?;
    let any = Any::from_der(value).ok()?;
    Some(any.value().to_vec())
}
fn attribute_string(attributes: &[(Vec<u64>, Vec<u8>)], oid: &[u64]) -> Option<String> {
    let content = attribute_content(attributes, oid)?;
    Some(String::from_utf8_lossy(&content).into_owned())
}
use attribute_content as attribute_bytes;
pub fn parse_request(body: &[u8]) -> Result<ScepRequest> {
    let parsed = apple_certs::cms_parse_signed_data(body)
        .map_err(|error| ScepError::new(format!("invalid SCEP message: {error}")))?;
    let message_type_raw = attribute_string(&parsed.attributes, &OID_SCEP_MESSAGE_TYPE)
        .ok_or_else(|| ScepError::new("SCEP message is missing messageType"))?;
    let message_type = MessageType::from_str(&message_type_raw)
        .ok_or_else(|| ScepError::new(format!("unknown SCEP messageType '{message_type_raw}'")))?;
    Ok(ScepRequest {
        message_type,
        transaction_id: attribute_string(&parsed.attributes, &OID_SCEP_TRANSACTION_ID)
            .ok_or_else(|| ScepError::new("SCEP message is missing transactionID"))?,
        sender_nonce: attribute_bytes(&parsed.attributes, &OID_SCEP_SENDER_NONCE)
            .ok_or_else(|| ScepError::new("SCEP message is missing senderNonce"))?,
        signer_certificate: parsed
            .signer_certificate
            .ok_or_else(|| ScepError::new("SCEP message has no signer certificate"))?,
        encrypted_content: parsed
            .content
            .ok_or_else(|| ScepError::new("SCEP message has no encrypted content"))?,
    })
}
pub fn decrypt_csr(
    request: &ScepRequest,
    ca_cert: &Certificate,
    ca_key: &PrivateKey,
) -> Result<Vec<u8>> {
    let csr = apple_certs::cms_enveloped_decrypt(&request.encrypted_content, ca_cert, ca_key)
        .map_err(|error| ScepError::new(format!("could not decrypt SCEP request: {error}")))?;
    if x509_parser::certification_request::X509CertificationRequest::from_der(&csr).is_ok() {
        return Ok(csr);
    }
    match apple_certs::cms_parse_signed_data(&csr) {
        Ok(parsed) => Ok(parsed.content.unwrap_or(csr)),
        Err(_) => Ok(csr),
    }
}
pub fn csr_challenge_password(csr_der: &[u8]) -> Option<String> {
    let (_, csr) =
        x509_parser::certification_request::X509CertificationRequest::from_der(csr_der).ok()?;
    csr.certification_request_info
        .iter_attributes()
        .find_map(|attribute| match attribute.parsed_attribute() {
            ParsedCriAttribute::ChallengePassword(password) => Some(password.0.clone()),
            _ => None,
        })
}
fn der_any(tag: Tag, content: &[u8]) -> Vec<u8> {
    let value = Any::new(tag, content).and_then(|value| value.to_der());
    value.unwrap_or_default()
}
fn der_utf8(value: &str) -> Vec<u8> {
    der_any(Tag::Utf8String, value.as_bytes())
}
fn der_printable(value: &str) -> Vec<u8> {
    der_any(Tag::PrintableString, value.as_bytes())
}
fn der_octet(value: &[u8]) -> Vec<u8> {
    der_any(Tag::OctetString, value)
}
struct CertRep<'a> {
    ca: &'a Certificate,
    key: &'a PrivateKey,
    recipient: &'a Certificate,
    tx_id: &'a str,
    nonce: &'a [u8],
}
fn cert_rep(
    rep: CertRep<'_>,
    pki_status: &str,
    fail_info: Option<&str>,
    inner_content: &[u8],
) -> Result<Vec<u8>> {
    let server_nonce: [u8; 16] = rand::random();
    let encrypted = apple_certs::cms_enveloped_encrypt(inner_content, rep.recipient)
        .map_err(|error| ScepError::new(format!("could not encrypt SCEP response: {error}")))?;
    let mut attributes = vec![
        (OID_SCEP_TRANSACTION_ID.to_vec(), der_utf8(rep.tx_id)),
        (OID_SCEP_PKI_STATUS.to_vec(), der_printable(pki_status)),
        (OID_SCEP_MESSAGE_TYPE.to_vec(), der_printable("3")),
        (OID_SCEP_SENDER_NONCE.to_vec(), der_octet(&server_nonce)),
        (OID_SCEP_RECIPIENT_NONCE.to_vec(), der_octet(rep.nonce)),
    ];
    if let Some(fail_info) = fail_info {
        attributes.push((OID_SCEP_FAIL_INFO.to_vec(), der_printable(fail_info)));
    }
    apple_certs::cms_sign_with_attributes(&encrypted, rep.ca, rep.key, &attributes, true)
        .map_err(|error| ScepError::new(format!("could not sign SCEP response: {error}")))
}
pub fn build_cert_rep_success(
    ca: &Certificate,
    key: &PrivateKey,
    issued: &Certificate,
    recipient: &Certificate,
    tx_id: &str,
    nonce: &[u8],
) -> Result<Vec<u8>> {
    let degenerate = apple_certs::cms_degenerate_certificates(std::slice::from_ref(issued))
        .map_err(|error| ScepError::new(format!("could not build SCEP response: {error}")))?;
    let rep = CertRep {
        ca,
        key,
        recipient,
        tx_id,
        nonce,
    };
    cert_rep(rep, "0", None, &degenerate)
}
pub fn build_cert_rep_failure(
    ca: &Certificate,
    key: &PrivateKey,
    recipient: &Certificate,
    tx_id: &str,
    nonce: &[u8],
    fail_info: &str,
) -> Result<Vec<u8>> {
    let rep = CertRep {
        ca,
        key,
        recipient,
        tx_id,
        nonce,
    };
    cert_rep(rep, "2", Some(fail_info), &[])
}
#[cfg(test)]
mod tests {
    use super::*;
    #[rustfmt::skip]
    #[test]
    fn operations_and_caps() {
        assert!(matches!(parse_operation("operation=GetCACert", &[]).expect("parse"), Operation::GetCACert)); assert!(matches!(parse_operation("operation=GetCACaps", &[]).expect("parse"), Operation::GetCACaps)); assert!(matches!(parse_operation("operation=GetNextCACert", &[]).expect("parse"), Operation::GetNextCACert)); assert!(matches!(parse_operation("operation=PKIOperation", &[1, 2, 3]).expect("parse"), Operation::PkiOperation { .. })); assert!(parse_operation("operation=Nope", &[]).is_err()); assert!(parse_operation("", &[]).is_err()); let caps = String::from_utf8_lossy(cacaps()); assert!(caps.contains("POSTPKIOperation") && caps.contains("Renewal"));
    }
    #[rustfmt::skip]
    #[test]
    fn pkcs_req_and_cert_rep_roundtrip() {
        let ca_key = PrivateKey::generate_rsa_2048().expect("ca key"); let ca_cert = Certificate::self_signed_ca(&ca_key, "Test Apple CA", 1_700_000_000, 2_000_000_000).expect("ca cert"); let device_key = PrivateKey::generate_rsa_2048().expect("device key"); let csr = apple_certs::generate_csr(&device_key, Some("Acme"), Some("tenant")).expect("csr"); let device_cert = Certificate::sign_csr(&csr, &ca_cert, &ca_key, None, Some("tenant"), 1_700_000_000, 2_000_000_000).expect("device cert"); assert!(csr_challenge_password(&csr).is_none()); let encrypted = apple_certs::cms_enveloped_encrypt(&csr, &ca_cert).expect("encrypt request"); let nonce = vec![1u8; 16]; let attributes = vec![(OID_SCEP_TRANSACTION_ID.to_vec(), der_utf8("tx-1")), (OID_SCEP_MESSAGE_TYPE.to_vec(), der_printable("19")), (OID_SCEP_SENDER_NONCE.to_vec(), der_octet(&nonce))]; let body = apple_certs::cms_sign_with_attributes(&encrypted, &device_cert, &device_key, &attributes, true).expect("sign request"); let request = parse_request(&body).expect("parse request"); assert_eq!(request.message_type, MessageType::PKCSReq); assert_eq!(request.transaction_id, "tx-1"); assert_eq!(request.sender_nonce, nonce); assert_eq!(request.signer_certificate.to_der(), device_cert.to_der()); let decrypted = decrypt_csr(&request, &ca_cert, &ca_key).expect("decrypt csr"); assert_eq!(decrypted, csr); let issued = Certificate::sign_csr(&csr, &ca_cert, &ca_key, None, Some("tenant"), 1_700_000_000, 2_000_000_000).expect("issue"); let response = build_cert_rep_success(&ca_cert, &ca_key, &issued, &device_cert, "tx-1", &nonce).expect("cert rep"); let parsed = apple_certs::cms_parse_signed_data(&response).expect("parse rep"); for (oid, expected) in [(&OID_SCEP_PKI_STATUS, "0"), (&OID_SCEP_MESSAGE_TYPE, "3"), (&OID_SCEP_TRANSACTION_ID, "tx-1")] { assert_eq!(attribute_string(&parsed.attributes, oid).as_deref(), Some(expected)); } assert_eq!(attribute_bytes(&parsed.attributes, &OID_SCEP_RECIPIENT_NONCE), Some(nonce.clone())); let envelope = parsed.content.expect("enveloped content"); let inner = apple_certs::cms_enveloped_decrypt(&envelope, &device_cert, &device_key).expect("decrypt response"); assert!(apple_certs::cms_parse_signed_data(&inner).is_ok()); let failure = build_cert_rep_failure(&ca_cert, &ca_key, &device_cert, "tx-1", &nonce, "2").expect("failure"); let parsed = apple_certs::cms_parse_signed_data(&failure).expect("parse failure"); for (oid, expected) in [(&OID_SCEP_PKI_STATUS, "2"), (&OID_SCEP_FAIL_INFO, "2")] { assert_eq!(attribute_string(&parsed.attributes, oid).as_deref(), Some(expected)); }
    }
}
