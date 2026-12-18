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
fn oid_arcs(oid: ObjectIdentifier) -> Vec<u64> {
    oid.to_string()
        .split('.')
        .filter_map(|part| part.parse().ok())
        .collect()
}

pub(crate) struct CsrParts {
    pub cri_raw: Vec<u8>,
    pub subject_raw: Vec<u8>,
    pub spki_raw: Vec<u8>,
    pub sig_alg_oids: Vec<u64>,
    pub signature: Vec<u8>,
}

pub(crate) fn parse_csr(csr_der: &[u8]) -> Result<CsrParts> {
    let req = CertReq::from_der(csr_der)?;
    let signature = req
        .signature
        .as_bytes()
        .ok_or_else(|| csr_error("CSR signature has padding bits"))?
        .to_vec();
    let cri_raw = req.info.to_der()?;
    let subject_raw = req.info.subject.to_der()?;
    let spki_raw = req.info.public_key.to_der()?;
    let sig_alg_oids = oid_arcs(req.algorithm.oid);
    Ok(CsrParts {
        cri_raw,
        subject_raw,
        spki_raw,
        sig_alg_oids,
        signature,
    })
}

pub(crate) struct RsaSpkiInfo {
    pub public_key: rsa::PublicKey,
    pub modulus_bits: usize,
}

pub(crate) fn parse_rsa_spki(spki_der: &[u8]) -> Result<RsaSpkiInfo> {
    let public_key = rsa::PublicKey::from_public_key_der(spki_der)?;
    let modulus_bits = public_key.n().bit_width() as usize;
    Ok(RsaSpkiInfo {
        public_key,
        modulus_bits,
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
    let mut rdns = Vec::new();
    for (oid, value) in [
        (OID_ORGANIZATION, organization),
        (OID_ORGANIZATIONAL_UNIT, organizational_unit),
    ] {
        if let Some(value) = value {
            rdns.push(rdn(vec![utf8_attr(oid, value)?])?);
        }
    }
    let subject = raw_name(rdns)?;
    let mut attributes = Attributes::new();
    if let Some(challenge) = challenge {
        let value = Any::new(Tag::Utf8String, challenge.as_bytes())?;
        let attr = Attribute {
            oid: OID_CHALLENGE_PASSWORD,
            values: SetOfVec::try_from(vec![value])?,
        };
        attributes.insert(attr)?;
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
    let info = parse_rsa_spki(&parts.spki_raw)?;
    if info.modulus_bits < min_bits {
        return Err(csr_error(format!(
            "RSA modulus is {} bits, minimum is {min_bits}",
            info.modulus_bits
        )));
    }
    let digest = DigestAlg::from_signature_oid(&parts.sig_alg_oids)
        .ok_or_else(|| csr_error("unsupported CSR signature algorithm"))?;
    digest.verify_rsa(&info.public_key, &parts.cri_raw, &parts.signature)
}
