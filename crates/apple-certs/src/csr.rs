use crate::cert::{raw_name, rdn, utf8_attr};
use crate::crypto::{self, DigestAlg};
use crate::{Error, PrivateKey, Result};
use der::Decode as _;
use der::Encode as _;
use der::Tag;
use der::asn1::{Any, BitString, ObjectIdentifier, SetOfVec};
use rsa::traits::PublicKeyParts as _;
use spki::DecodePublicKey;
use x509_cert::attr::{Attribute, Attributes};
use x509_cert::request::{CertReq, CertReqInfo, Version};
use x509_cert::{AlgorithmIdentifier, SubjectPublicKeyInfo};

const MAX_CSR_LEN: usize = 16 * 1024;
const OID_ORGANIZATION: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.5.4.10");
const OID_ORGANIZATIONAL_UNIT: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.5.4.11");
const OID_CHALLENGE_PASSWORD: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.7");
const OID_SHA256_WITH_RSA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.11");

fn csr_error(message: impl Into<String>) -> Error {
    Error::Csr(message.into())
}
pub(crate) struct CsrParts {
    pub cri_raw: Vec<u8>,
    pub subject_raw: Vec<u8>,
    pub spki_raw: Vec<u8>,
    pub sig_alg_oid: ObjectIdentifier,
    pub signature: Vec<u8>,
}

pub(crate) fn parse_csr(csr_der: &[u8]) -> Result<CsrParts> {
    let req = CertReq::from_der(csr_der)?;
    let signature = req.signature.as_bytes();
    let signature = signature.ok_or_else(|| csr_error("CSR signature has padding bits"))?;
    let signature = signature.to_vec();
    Ok(CsrParts {
        cri_raw: req.info.to_der()?,
        subject_raw: req.info.subject.to_der()?,
        spki_raw: req.info.public_key.to_der()?,
        sig_alg_oid: req.algorithm.oid,
        signature,
    })
}

pub fn generate_csr(
    key: &PrivateKey,
    organization: Option<&str>,
    organizational_unit: Option<&str>,
) -> Result<Vec<u8>> {
    generate_csr_with_challenge(key, organization, organizational_unit, None)
}

pub fn generate_csr_with_challenge(
    key: &PrivateKey,
    organization: Option<&str>,
    organizational_unit: Option<&str>,
    challenge: Option<&str>,
) -> Result<Vec<u8>> {
    let spki_der = key.public_key_spki_der()?;
    let rdns = [
        (OID_ORGANIZATION, organization),
        (OID_ORGANIZATIONAL_UNIT, organizational_unit),
    ]
    .into_iter()
    .filter_map(|(oid, value)| value.map(|value| (oid, value)))
    .map(|(oid, value)| rdn(vec![utf8_attr(oid, value)?]))
    .collect::<Result<Vec<_>>>()?;
    let subject = raw_name(rdns)?;
    let mut attributes = Attributes::new();
    if let Some(challenge) = challenge {
        let values = SetOfVec::try_from(vec![Any::new(Tag::Utf8String, challenge.as_bytes())?])?;
        attributes.insert(Attribute {
            oid: OID_CHALLENGE_PASSWORD,
            values,
        })?;
    }
    let info = CertReqInfo {
        version: Version::V1,
        subject,
        public_key: SubjectPublicKeyInfo::from_der(&spki_der)?,
        attributes,
    };
    let cri = info.to_der()?;
    let signature = key.sign_pkcs1v15_sha256(&cri)?;
    let req = CertReq {
        info,
        algorithm: AlgorithmIdentifier {
            oid: OID_SHA256_WITH_RSA,
            parameters: Some(Any::null()),
        },
        signature: BitString::from_bytes(&signature)?,
    };
    Ok(req.to_der()?)
}
pub fn csr_public_key_spki(csr_der: &[u8]) -> Result<Vec<u8>> {
    Ok(parse_csr(csr_der)?.spki_raw)
}
pub fn csr_public_key_sha256(csr_der: &[u8]) -> Result<String> {
    Ok(crypto::sha256_hex(&csr_public_key_spki(csr_der)?))
}
pub fn validate_rsa_csr(csr_der: &[u8], min_bits: usize) -> Result<()> {
    if csr_der.len() > MAX_CSR_LEN {
        return Err(csr_error("CSR exceeds 16 KiB limit"));
    }
    let parts = parse_csr(csr_der)?;
    let public_key = rsa::PublicKey::from_public_key_der(&parts.spki_raw)?;
    let modulus_bits = public_key.n().bit_width() as usize;
    if modulus_bits < min_bits {
        return Err(csr_error(format!(
            "RSA modulus is {modulus_bits} bits, minimum is {min_bits}"
        )));
    }
    let digest = DigestAlg::from_signature_oid(parts.sig_alg_oid)
        .ok_or_else(|| csr_error("unsupported CSR signature algorithm"))?;
    digest.verify_rsa(&public_key, &parts.cri_raw, &parts.signature)
}
