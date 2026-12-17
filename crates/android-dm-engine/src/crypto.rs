//! Certificate signing requests, SPKI pins and encoding helpers.
//!
//! Device private keys never leave Android Keystore. Rust builds the PKCS#10
//! CertificationRequestInfo and asks the [`Platform`] signing callback to
//! sign it, using the same alias for TLS handshakes.

use std::io::Cursor;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rand::RngCore;
use rand::rngs::OsRng;
use rustls::pki_types::CertificateDer;
use sha2::{Digest, Sha256};
use x509_parser::prelude::FromDer;

use crate::error::EngineError;
use crate::platform::{Platform, SigningAlgorithm};

/// Encode bytes as unpadded base64url.
pub fn b64url_encode(bytes: &[u8]) -> String {
    android_dm_protocol::b64url::encode(bytes)
}

/// Encode bytes as standard base64.
pub fn b64_encode(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

/// Random bytes encoded as unpadded base64url.
pub fn random_token(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    OsRng.fill_bytes(&mut buffer);
    b64url_encode(&buffer)
}

/// Generate a PKCE verifier and S256 challenge.
pub fn pkce_pair() -> (String, String) {
    let verifier = random_token(32);
    let digest = Sha256::digest(verifier.as_bytes());
    (verifier, b64url_encode(&digest))
}

/// SHA-256 of a public key, encoded as the protocol's CA/CSR pin.
pub fn spki_pin(spki_der: &[u8]) -> String {
    let digest = Sha256::digest(spki_der);
    b64url_encode(&digest)
}

/// Parse a PEM certificate chain into DER blocks.
pub fn certs_from_pem(pem: &str) -> Result<Vec<Vec<u8>>, EngineError> {
    let mut reader = Cursor::new(pem.as_bytes());
    let mut certs = Vec::new();
    for cert in rustls_pemfile::certs(&mut reader) {
        let cert =
            cert.map_err(|error| EngineError::new("invalid_certificate_pem", error.to_string()))?;
        certs.push(cert.to_vec());
    }
    if certs.is_empty() {
        return Err(EngineError::new(
            "invalid_certificate_pem",
            "PEM contained no certificates",
        ));
    }
    Ok(certs)
}

/// Parse a PEM certificate chain into rustls certificate DER values.
pub fn rustls_certs_from_pem(pem: &str) -> Result<Vec<CertificateDer<'static>>, EngineError> {
    let mut reader = Cursor::new(pem.as_bytes());
    let mut certs = Vec::new();
    for cert in rustls_pemfile::certs(&mut reader) {
        let cert =
            cert.map_err(|error| EngineError::new("invalid_certificate_pem", error.to_string()))?;
        certs.push(cert);
    }
    if certs.is_empty() {
        return Err(EngineError::new(
            "invalid_certificate_pem",
            "PEM contained no certificates",
        ));
    }
    Ok(certs)
}

/// SPKI SHA-256 pin of a single DER certificate.
pub fn cert_der_spki_pin(der: &[u8]) -> Result<String, EngineError> {
    let (_, cert) = x509_parser::certificate::X509Certificate::from_der(der)
        .map_err(|error| EngineError::new("invalid_certificate", error.to_string()))?;
    Ok(spki_pin(cert.tbs_certificate.subject_pki.raw))
}

/// SPKI SHA-256 pin of the first certificate in a PEM bundle.
pub fn cert_pem_spki_pin(pem: &str) -> Result<String, EngineError> {
    let certs = certs_from_pem(pem)?;
    let (_, cert) = x509_parser::certificate::X509Certificate::from_der(&certs[0])
        .map_err(|error| EngineError::new("invalid_certificate", error.to_string()))?;
    Ok(spki_pin(cert.tbs_certificate.subject_pki.raw))
}

/// Check that a certificate PEM matches an SPKI pin.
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

/// Check a single DER certificate is self-signed (issuer equals subject and
/// signature verifies under its own public key).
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

/// Build a PKCS#10 DER Certificate Signing Request using the platform signer.
pub async fn build_csr(
    platform: &dyn Platform,
    alias: &str,
    public_key_spki: &[u8],
) -> Result<Vec<u8>, EngineError> {
    // CertificationRequestInfo ::= SEQUENCE {
    //   version INTEGER 0,
    //   subject Name (empty SEQUENCE),
    //   subjectPKInfo SubjectPublicKeyInfo,
    //   attributes [0] IMPLICIT Attributes (empty)
    // }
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
    // OID 1.2.840.10045.4.3.2 (ecdsa-with-SHA256)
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

/// Jittered exponential backoff for certificate renewal retries.
pub fn retry_backoff_seconds(attempt: u32) -> i64 {
    let exponent = attempt.min(6);
    let base = 60i64.saturating_mul(1i64 << exponent).min(3600);
    let jitter_bound = (base / 2).max(1);
    let jitter = (rand::random::<u64>() % (jitter_bound as u64 + 1)) as i64;
    base + jitter
}
