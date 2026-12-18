use crate::error::EngineError;
use crate::platform::{Platform, SigningAlgorithm};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rand::Rng as _;
use rustls::pki_types::CertificateDer;
use sha2::{Digest, Sha256};
use std::io::Cursor;
use x509_parser::prelude::FromDer;
pub fn b64url_encode(bytes: &[u8]) -> String {
    android_dm_protocol::b64url::encode(bytes)
}
pub fn b64_encode(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}
pub fn random_token(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut buffer);
    b64url_encode(&buffer)
}
pub fn pkce_pair() -> (String, String) {
    let verifier = random_token(32);
    let digest = Sha256::digest(verifier.as_bytes());
    (verifier, b64url_encode(&digest))
}
pub fn spki_pin(spki_der: &[u8]) -> String {
    let digest = Sha256::digest(spki_der);
    b64url_encode(&digest)
}
fn pem_certs(pem: &str) -> Result<Vec<CertificateDer<'static>>, EngineError> {
    let mut reader = Cursor::new(pem.as_bytes());
    let certs = rustls_pemfile::certs(&mut reader)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| EngineError::new("invalid_certificate_pem", error.to_string()))?;
    if certs.is_empty() {
        return Err(EngineError::new(
            "invalid_certificate_pem",
            "PEM contained no certificates",
        ));
    }
    Ok(certs)
}
pub fn certs_from_pem(pem: &str) -> Result<Vec<Vec<u8>>, EngineError> {
    Ok(pem_certs(pem)?
        .into_iter()
        .map(|cert| cert.to_vec())
        .collect())
}
pub fn rustls_certs_from_pem(pem: &str) -> Result<Vec<CertificateDer<'static>>, EngineError> {
    pem_certs(pem)
}
pub fn cert_der_spki_pin(der: &[u8]) -> Result<String, EngineError> {
    let (_, cert) = x509_parser::certificate::X509Certificate::from_der(der)
        .map_err(|error| EngineError::new("invalid_certificate", error.to_string()))?;
    Ok(spki_pin(cert.tbs_certificate.subject_pki.raw))
}
pub fn cert_pem_spki_pin(pem: &str) -> Result<String, EngineError> {
    let certs = certs_from_pem(pem)?;
    let (_, cert) = x509_parser::certificate::X509Certificate::from_der(&certs[0])
        .map_err(|error| EngineError::new("invalid_certificate", error.to_string()))?;
    Ok(spki_pin(cert.tbs_certificate.subject_pki.raw))
}
pub fn verify_cert_spki_pin(pem: &str, pin: &str) -> Result<(), EngineError> {
    let actual = cert_pem_spki_pin(pem)?;
    if actual != pin {
        return Err(EngineError::new(
            "ca_pin_mismatch",
            "certificate public key does not match the expected pin",
        ));
    }
    Ok(())
}
pub fn verify_self_signed(der: &[u8]) -> Result<(), EngineError> {
    let (_, cert) = x509_parser::certificate::X509Certificate::from_der(der)
        .map_err(|error| EngineError::new("invalid_certificate", error.to_string()))?;
    if cert.tbs_certificate.issuer != cert.tbs_certificate.subject {
        return Err(EngineError::new(
            "root_not_self_signed",
            "the last certificate in the chain is not self-signed",
        ));
    }
    cert.verify_signature(None).map_err(|error| {
        EngineError::new(
            "root_signature_invalid",
            format!("self-signed root signature did not verify: {error}"),
        )
    })
}
pub async fn build_csr(
    platform: &dyn Platform,
    alias: &str,
    public_key_spki: &[u8],
) -> Result<Vec<u8>, EngineError> {
    let version = der_tlv(0x02, &[0x00]);
    let subject = der_tlv(0x30, &[]);
    let attributes = der_tlv(0xa0, &[]);
    let info = der_tlv(
        0x30,
        &concat(&[version, subject, public_key_spki.to_vec(), attributes]),
    );
    let signature = platform
        .keystore_sign(alias, &info, SigningAlgorithm::Sha256WithEcdsa)
        .await?;
    let oid = der_tlv(0x06, &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02]);
    let algorithm = der_tlv(0x30, &oid);
    let mut bit_string = Vec::with_capacity(signature.len() + 1);
    bit_string.push(0);
    bit_string.extend_from_slice(&signature);
    let signature_bits = der_tlv(0x03, &bit_string);
    Ok(der_tlv(0x30, &concat(&[info, algorithm, signature_bits])))
}
fn concat(parts: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}
fn der_tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(tag);
    if content.len() < 128 {
        out.push(content.len() as u8);
    } else {
        let mut length = content.len();
        let mut bytes = Vec::new();
        while length > 0 {
            bytes.push((length & 0xff) as u8);
            length >>= 8;
        }
        bytes.reverse();
        out.push(0x80 | bytes.len() as u8);
        out.extend_from_slice(&bytes);
    }
    out.extend_from_slice(content);
    out
}
pub fn retry_backoff_seconds(attempt: u32) -> i64 {
    let exponent = attempt.min(6);
    let base = 60i64.saturating_mul(1i64 << exponent).min(3600);
    let jitter_bound = (base / 2).max(1);
    let jitter = (rand::random::<u64>() % (jitter_bound as u64 + 1)) as i64;
    base + jitter
}
