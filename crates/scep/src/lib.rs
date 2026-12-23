//! SCEP (RFC 8894) server protocol: GetCACert, GetCACaps, PKIOperation and
//! renewal, implemented in pure Rust on top of `apple-certs`.

use std::fmt;

use apple_certs::{Certificate, PrivateKey};
use der::asn1::{ObjectIdentifier, PrintableStringRef};
use der::{Any, Decode as _, SliceReader, Tag, Tagged as _};
use rand::CryptoRng;
use x509_cert::ext::Extensions;
use x509_cert::request::CertReq;

pub const OID_SCEP_MESSAGE_TYPE: [u64; 8] = [2, 16, 840, 1, 113733, 1, 9, 2];
pub const OID_SCEP_PKI_STATUS: [u64; 8] = [2, 16, 840, 1, 113733, 1, 9, 3];
pub const OID_SCEP_FAIL_INFO: [u64; 8] = [2, 16, 840, 1, 113733, 1, 9, 4];
pub const OID_SCEP_SENDER_NONCE: [u64; 8] = [2, 16, 840, 1, 113733, 1, 9, 5];
pub const OID_SCEP_RECIPIENT_NONCE: [u64; 8] = [2, 16, 840, 1, 113733, 1, 9, 6];
pub const OID_SCEP_TRANSACTION_ID: [u64; 8] = [2, 16, 840, 1, 113733, 1, 9, 7];

const CHALLENGE_PASSWORD: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.7");
const EXTENSION_REQUEST: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.14");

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
        match value.trim() {
            "3" => Some(Self::CertRep),
            "17" => Some(Self::RenewalReq),
            "18" => Some(Self::UpdateReq),
            "19" => Some(Self::PKCSReq),
            "20" => Some(Self::CertPoll),
            "21" => Some(Self::GetCert),
            "22" => Some(Self::GetCRL),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Operation {
    GetCACert,
    GetCACaps,
    GetNextCACert,
    PkiOperation { body: Vec<u8> },
}

/// Parse a SCEP HTTP request from its query string and body.
pub fn parse_operation(query: &str, body: &[u8]) -> Result<Operation> {
    let mut operation = None;
    let mut message = None;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        match key {
            "operation" => operation = Some(value.to_owned()),
            "message" => message = Some(value.to_owned()),
            _ => {}
        }
    }
    let Some(operation) = operation else {
        return Err(ScepError::new("missing operation parameter"));
    };
    match operation.as_str() {
        "GetCACert" => Ok(Operation::GetCACert),
        "GetCACaps" => Ok(Operation::GetCACaps),
        "GetNextCACert" => Ok(Operation::GetNextCACert),
        "PKIOperation" => {
            let body = if !body.is_empty() {
                body.to_vec()
            } else if let Some(message) = message {
                let decoded = percent_decode(&message)?;
                base64::Engine::decode(
                    &base64::engine::general_purpose::STANDARD,
                    decoded.as_bytes(),
                )
                .map_err(|error| ScepError::new(format!("invalid SCEP message: {error}")))?
            } else {
                return Err(ScepError::new("missing PKIOperation message"));
            };
            Ok(Operation::PkiOperation { body })
        }
        other => Err(ScepError::new(format!("unknown SCEP operation '{other}'"))),
    }
}

fn percent_decode(input: &str) -> Result<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                if index + 2 >= bytes.len() {
                    return Err(ScepError::new("bad percent encoding"));
                }
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3])
                    .map_err(|_| ScepError::new("bad percent encoding"))?;
                out.push(
                    u8::from_str_radix(hex, 16)
                        .map_err(|_| ScepError::new("bad percent encoding"))?,
                );
                index += 3;
            }
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| ScepError::new("bad percent encoding"))
}

pub fn cacaps() -> &'static [u8] {
    b"Renewal\nSHA-1\nSHA-256\nAES\nDES3\nSCEPStandard\nPOSTPKIOperation\n"
}

/// The response for GetCACert. The tenant CA is a single self-signed cert.
pub fn cacert_response(ca_cert: &Certificate) -> (&'static str, Vec<u8>) {
    ("application/x-x509-ca-cert", ca_cert.to_der().to_vec())
}

pub fn next_cacert_response(ca_cert: &Certificate) -> (&'static str, Vec<u8>) {
    ("application/x-x509-ca-cert", ca_cert.to_der().to_vec())
}

/// A parsed SCEP PKI message request.
#[derive(Clone, Debug)]
pub struct ScepRequest {
    pub message_type: MessageType,
    pub transaction_id: String,
    pub sender_nonce: Vec<u8>,
    pub signer_certificate: Certificate,
    /// The encrypted content from the outer SignedData (EnvelopedData DER).
    pub encrypted_content: Vec<u8>,
}

fn der_tlv(input: &[u8]) -> Result<(u8, &[u8])> {
    if input.len() < 2 {
        return Err(ScepError::new("truncated DER value"));
    }
    let tag = input[0];
    let mut length = input[1] as usize;
    let mut offset = 2;
    if length & 0x80 != 0 {
        let count = length & 0x7f;
        if count == 0 || count > 4 || input.len() < 2 + count {
            return Err(ScepError::new("invalid DER length"));
        }
        length = 0;
        for byte in &input[2..2 + count] {
            length = (length << 8) | (*byte as usize);
        }
        offset = 2 + count;
    }
    if input.len() < offset + length {
        return Err(ScepError::new("truncated DER value"));
    }
    Ok((tag, &input[offset..offset + length]))
}

fn attribute_string(attributes: &[(Vec<u64>, Vec<u8>)], oid: &[u64]) -> Option<String> {
    let (_, value) = attributes
        .iter()
        .find(|(found, _)| found.as_slice() == oid)?;
    let (tag, content) = der_tlv(value).ok()?;
    if tag == 0x04 {
        return Some(String::from_utf8_lossy(content).into_owned());
    }
    Some(String::from_utf8_lossy(content).into_owned())
}

fn attribute_bytes(attributes: &[(Vec<u64>, Vec<u8>)], oid: &[u64]) -> Option<Vec<u8>> {
    let (_, value) = attributes
        .iter()
        .find(|(found, _)| found.as_slice() == oid)?;
    let (_, content) = der_tlv(value).ok()?;
    Some(content.to_vec())
}

/// Parse the outer CMS SignedData of a PKIOperation request.
pub fn parse_request(body: &[u8]) -> Result<ScepRequest> {
    let parsed = apple_certs::cms_parse_signed_data(body)
        .map_err(|error| ScepError::new(format!("invalid SCEP message: {error}")))?;
    let message_type_raw = attribute_string(&parsed.attributes, &OID_SCEP_MESSAGE_TYPE)
        .ok_or_else(|| ScepError::new("SCEP message is missing messageType"))?;
    let message_type = MessageType::from_str(&message_type_raw)
        .ok_or_else(|| ScepError::new(format!("unknown SCEP messageType '{message_type_raw}'")))?;
    let transaction_id = attribute_string(&parsed.attributes, &OID_SCEP_TRANSACTION_ID)
        .ok_or_else(|| ScepError::new("SCEP message is missing transactionID"))?;
    let sender_nonce = attribute_bytes(&parsed.attributes, &OID_SCEP_SENDER_NONCE)
        .ok_or_else(|| ScepError::new("SCEP message is missing senderNonce"))?;
    let signer_certificate = parsed
        .signer_certificate
        .ok_or_else(|| ScepError::new("SCEP message has no signer certificate"))?;
    let encrypted_content = parsed
        .content
        .ok_or_else(|| ScepError::new("SCEP message has no encrypted content"))?;
    Ok(ScepRequest {
        message_type,
        transaction_id,
        sender_nonce,
        signer_certificate,
        encrypted_content,
    })
}

/// Decrypt a SCEP request's CSR with the CA certificate and key.
pub fn decrypt_csr(
    request: &ScepRequest,
    ca_cert: &Certificate,
    ca_key: &PrivateKey,
) -> Result<Vec<u8>> {
    let csr = apple_certs::cms_enveloped_decrypt(&request.encrypted_content, ca_cert, ca_key)
        .map_err(|error| ScepError::new(format!("could not decrypt SCEP request: {error}")))?;
    // Some clients wrap the CSR in a degenerate PKCS#7 SignedData. Try to
    // unwrap that when the plaintext is not directly a CSR.
    if parse_csr(&csr).is_some() {
        return Ok(csr);
    }
    if let Ok(parsed) = apple_certs::cms_parse_signed_data(&csr)
        && let Some(content) = parsed.content
    {
        return Ok(content);
    }
    Ok(csr)
}

/// Extract the challengePassword attribute from a PKCS#10 CSR.
pub fn csr_challenge_password(csr_der: &[u8]) -> Option<String> {
    parse_csr(csr_der).flatten()
}

/// Parse a PKCS#10 CSR and return its first challengePassword. Bytes after the
/// CSR are ignored. A challengePassword or extensionRequest attribute whose
/// first value is malformed makes the whole CSR invalid.
fn parse_csr(csr_der: &[u8]) -> Option<Option<String>> {
    let mut reader = SliceReader::new(csr_der).ok()?;
    let csr = CertReq::decode(&mut reader).ok()?;
    let mut challenge = None;
    for attribute in csr.info.attributes.iter() {
        if attribute.oid == CHALLENGE_PASSWORD {
            let password = challenge_password(attribute.values.iter().next()?)?;
            challenge.get_or_insert(password);
        } else if attribute.oid == EXTENSION_REQUEST {
            attribute
                .values
                .iter()
                .next()?
                .decode_as::<Extensions>()
                .ok()?;
        }
    }
    Some(challenge)
}

/// A challengePassword must be a UTF8String, PrintableString or TeletexString
/// (printable ASCII); BMPString and UniversalString are rejected.
fn challenge_password(value: &Any) -> Option<String> {
    let bytes = value.value();
    let valid = match value.tag() {
        Tag::Utf8String => true,
        Tag::PrintableString => PrintableStringRef::new(bytes).is_ok(),
        Tag::TeletexString => bytes.iter().all(|byte| (0x20..=0x7f).contains(byte)),
        _ => false,
    };
    if !valid {
        return None;
    }
    String::from_utf8(bytes.to_vec()).ok()
}

fn der_utf8(value: &str) -> Vec<u8> {
    der_tlv_encode(0x0c, value.as_bytes())
}

fn der_printable(value: &str) -> Vec<u8> {
    der_tlv_encode(0x13, value.as_bytes())
}

fn der_octet(value: &[u8]) -> Vec<u8> {
    der_tlv_encode(0x04, value)
}

fn der_tlv_encode(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    let len = content.len();
    if len < 0x80 {
        out.push(len as u8);
    } else if len < 0x100 {
        out.push(0x81);
        out.push(len as u8);
    } else if len < 0x10000 {
        out.push(0x82);
        out.push((len >> 8) as u8);
        out.push(len as u8);
    } else {
        out.push(0x83);
        out.push((len >> 16) as u8);
        out.push((len >> 8) as u8);
        out.push(len as u8);
    }
    out.extend_from_slice(content);
    out
}

#[allow(clippy::too_many_arguments)]
fn cert_rep(
    rng: &mut impl CryptoRng,
    ca_cert: &Certificate,
    ca_key: &PrivateKey,
    recipient_cert: &Certificate,
    transaction_id: &str,
    sender_nonce: &[u8],
    pki_status: &str,
    fail_info: Option<&str>,
    inner_content: &[u8],
) -> Result<Vec<u8>> {
    let mut server_nonce = [0u8; 16];
    rng.fill_bytes(&mut server_nonce);
    let encrypted = apple_certs::cms_enveloped_encrypt(rng, inner_content, recipient_cert)
        .map_err(|error| ScepError::new(format!("could not encrypt SCEP response: {error}")))?;
    let mut attributes = vec![
        (OID_SCEP_TRANSACTION_ID.to_vec(), der_utf8(transaction_id)),
        (OID_SCEP_PKI_STATUS.to_vec(), der_printable(pki_status)),
        (OID_SCEP_MESSAGE_TYPE.to_vec(), der_printable("3")),
        (OID_SCEP_SENDER_NONCE.to_vec(), der_octet(&server_nonce)),
        (OID_SCEP_RECIPIENT_NONCE.to_vec(), der_octet(sender_nonce)),
    ];
    if let Some(fail_info) = fail_info {
        attributes.push((OID_SCEP_FAIL_INFO.to_vec(), der_printable(fail_info)));
    }
    apple_certs::cms_sign_with_attributes(&encrypted, ca_cert, ca_key, &attributes, true)
        .map_err(|error| ScepError::new(format!("could not sign SCEP response: {error}")))
}

/// Build a successful CertRep containing the issued certificate.
pub fn build_cert_rep_success(
    rng: &mut impl CryptoRng,
    ca_cert: &Certificate,
    ca_key: &PrivateKey,
    issued_cert: &Certificate,
    recipient_cert: &Certificate,
    transaction_id: &str,
    request_sender_nonce: &[u8],
) -> Result<Vec<u8>> {
    let degenerate = apple_certs::cms_degenerate_certificates(std::slice::from_ref(issued_cert))
        .map_err(|error| ScepError::new(format!("could not build SCEP response: {error}")))?;
    cert_rep(
        rng,
        ca_cert,
        ca_key,
        recipient_cert,
        transaction_id,
        request_sender_nonce,
        "0",
        None,
        &degenerate,
    )
}

/// Build a failed CertRep.
pub fn build_cert_rep_failure(
    rng: &mut impl CryptoRng,
    ca_cert: &Certificate,
    ca_key: &PrivateKey,
    recipient_cert: &Certificate,
    transaction_id: &str,
    request_sender_nonce: &[u8],
    fail_info: &str,
) -> Result<Vec<u8>> {
    cert_rep(
        rng,
        ca_cert,
        ca_key,
        recipient_cert,
        transaction_id,
        request_sender_nonce,
        "2",
        Some(fail_info),
        &[],
    )
}

#[cfg(test)]
mod tests {
    use mttx_domain::{EntropyRng, SystemEntropy};

    use super::*;

    fn test_rng() -> EntropyRng<'static> {
        EntropyRng::new(&SystemEntropy)
    }

    #[test]
    fn challenge_password_types() {
        let key = PrivateKey::generate_rsa_2048(&mut test_rng()).expect("key");
        let mut csr =
            apple_certs::generate_csr_with_challenge(&key, Some("Acme"), None, Some("s3cret"))
                .expect("csr");
        assert_eq!(csr_challenge_password(&csr).as_deref(), Some("s3cret"));
        csr.extend_from_slice(&[0, 0]);
        assert_eq!(csr_challenge_password(&csr).as_deref(), Some("s3cret"));

        let any = |tag, value: &[u8]| Any::new(tag, value).expect("any");
        assert_eq!(
            challenge_password(&any(Tag::Utf8String, "pässword".as_bytes())).as_deref(),
            Some("pässword")
        );
        assert_eq!(
            challenge_password(&any(Tag::PrintableString, b"abc 123")).as_deref(),
            Some("abc 123")
        );
        assert!(challenge_password(&any(Tag::PrintableString, b"a*b")).is_none());
        assert_eq!(
            challenge_password(&any(Tag::TeletexString, b"t61")).as_deref(),
            Some("t61")
        );
        assert!(challenge_password(&any(Tag::BmpString, &[0, 0x61])).is_none());
        assert!(challenge_password(&any(Tag::Ia5String, b"ia5")).is_none());
    }

    #[test]
    fn operations_and_caps() {
        assert!(matches!(
            parse_operation("operation=GetCACert", &[]).expect("parse"),
            Operation::GetCACert
        ));
        assert!(matches!(
            parse_operation("operation=GetCACaps", &[]).expect("parse"),
            Operation::GetCACaps
        ));
        assert!(matches!(
            parse_operation("operation=GetNextCACert", &[]).expect("parse"),
            Operation::GetNextCACert
        ));
        assert!(matches!(
            parse_operation("operation=PKIOperation", &[1, 2, 3]).expect("parse"),
            Operation::PkiOperation { .. }
        ));
        assert!(parse_operation("operation=Nope", &[]).is_err());
        assert!(parse_operation("", &[]).is_err());
        let caps = String::from_utf8_lossy(cacaps());
        assert!(caps.contains("POSTPKIOperation"));
        assert!(caps.contains("Renewal"));
    }

    #[test]
    fn pkcs_req_and_cert_rep_roundtrip() {
        let ca_key = PrivateKey::generate_rsa_2048(&mut test_rng()).expect("ca key");
        let ca_cert = Certificate::self_signed_ca(
            &mut test_rng(),
            &ca_key,
            "Test Apple CA",
            1_700_000_000,
            2_000_000_000,
        )
        .expect("ca cert");
        let device_key = PrivateKey::generate_rsa_2048(&mut test_rng()).expect("device key");
        let csr =
            apple_certs::generate_csr(&device_key, Some("Acme"), Some("tenant")).expect("csr");
        let device_cert = Certificate::sign_csr(
            &mut test_rng(),
            &csr,
            &ca_cert,
            &ca_key,
            None,
            Some("tenant"),
            1_700_000_000,
            2_000_000_000,
        )
        .expect("device cert");
        assert!(csr_challenge_password(&csr).is_none());

        let encrypted = apple_certs::cms_enveloped_encrypt(&mut test_rng(), &csr, &ca_cert)
            .expect("encrypt request");
        let nonce = vec![1u8; 16];
        let attributes = vec![
            (OID_SCEP_TRANSACTION_ID.to_vec(), der_utf8("tx-1")),
            (OID_SCEP_MESSAGE_TYPE.to_vec(), der_printable("19")),
            (OID_SCEP_SENDER_NONCE.to_vec(), der_octet(&nonce)),
        ];
        let body = apple_certs::cms_sign_with_attributes(
            &encrypted,
            &device_cert,
            &device_key,
            &attributes,
            true,
        )
        .expect("sign request");
        let request = parse_request(&body).expect("parse request");
        assert_eq!(request.message_type, MessageType::PKCSReq);
        assert_eq!(request.transaction_id, "tx-1");
        assert_eq!(request.sender_nonce, nonce);
        assert_eq!(request.signer_certificate.to_der(), device_cert.to_der());
        let decrypted = decrypt_csr(&request, &ca_cert, &ca_key).expect("decrypt csr");
        assert_eq!(decrypted, csr);

        let issued = Certificate::sign_csr(
            &mut test_rng(),
            &csr,
            &ca_cert,
            &ca_key,
            None,
            Some("tenant"),
            1_700_000_000,
            2_000_000_000,
        )
        .expect("issue");
        let response = build_cert_rep_success(
            &mut test_rng(),
            &ca_cert,
            &ca_key,
            &issued,
            &device_cert,
            "tx-1",
            &nonce,
        )
        .expect("cert rep");
        let parsed = apple_certs::cms_parse_signed_data(&response).expect("parse rep");
        assert_eq!(
            attribute_string(&parsed.attributes, &OID_SCEP_PKI_STATUS).as_deref(),
            Some("0")
        );
        assert_eq!(
            attribute_string(&parsed.attributes, &OID_SCEP_MESSAGE_TYPE).as_deref(),
            Some("3")
        );
        assert_eq!(
            attribute_string(&parsed.attributes, &OID_SCEP_TRANSACTION_ID).as_deref(),
            Some("tx-1")
        );
        assert_eq!(
            attribute_bytes(&parsed.attributes, &OID_SCEP_RECIPIENT_NONCE),
            Some(nonce.clone())
        );
        let envelope = parsed.content.expect("enveloped content");
        let inner = apple_certs::cms_enveloped_decrypt(&envelope, &device_cert, &device_key)
            .expect("decrypt response");
        assert!(apple_certs::cms_parse_signed_data(&inner).is_ok());

        let failure = build_cert_rep_failure(
            &mut test_rng(),
            &ca_cert,
            &ca_key,
            &device_cert,
            "tx-1",
            &nonce,
            "2",
        )
        .expect("failure");
        let parsed = apple_certs::cms_parse_signed_data(&failure).expect("parse failure");
        assert_eq!(
            attribute_string(&parsed.attributes, &OID_SCEP_PKI_STATUS).as_deref(),
            Some("2")
        );
        assert_eq!(
            attribute_string(&parsed.attributes, &OID_SCEP_FAIL_INFO).as_deref(),
            Some("2")
        );
    }
}
