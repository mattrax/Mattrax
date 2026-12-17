use crate::ber;
use crate::crypto::{self, DigestAlg};
use crate::{Error, PrivateKey, Result};
use spki::DecodePublicKey;

const MAX_CSR_LEN: usize = 16 * 1024;

pub(crate) struct CsrParts<'a> {
    pub cri_raw: &'a [u8],
    pub subject_raw: &'a [u8],
    pub spki_raw: &'a [u8],
    pub sig_alg_oids: Vec<u64>,
    pub signature: &'a [u8],
}

pub(crate) fn parse_csr(csr_der: &[u8]) -> Result<CsrParts<'_>> {
    let outer = ber::parse_exact_tlv(csr_der)?;
    ber::expect_universal(&outer, true, 16)?;
    let parts = ber::parse_children(&outer)?;
    if parts.len() != 3 {
        return Err(Error::Csr("CertificationRequest must have three fields".into()));
    }
    let cri = &parts[0];
    ber::expect_universal(cri, true, 16)?;
    let cri_fields = ber::parse_children(cri)?;
    if cri_fields.len() < 3 || cri_fields.len() > 4 {
        return Err(Error::Csr("invalid CertificationRequestInfo".into()));
    }
    let version = ber::integer_to_u64(&cri_fields[0])?;
    if version != 0 {
        return Err(Error::Csr(format!("unsupported CSR version {version}")));
    }
    let subject = &cri_fields[1];
    ber::expect_universal(subject, true, 16)?;
    let spki = &cri_fields[2];
    ber::expect_universal(spki, true, 16)?;
    if let Some(attrs) = cri_fields.get(3) {
        if attrs.tag.class != ber::CLASS_CONTEXT
            || attrs.tag.number != 0
            || !attrs.tag.constructed
        {
            return Err(Error::Csr("invalid CSR attributes field".into()));
        }
    }
    let (sig_alg_oids, _params) = crypto::parse_alg_id(&parts[1])?;
    let (unused, signature) = ber::bit_string_content(&parts[2])?;
    if unused != 0 {
        return Err(Error::Csr("CSR signature has padding bits".into()));
    }
    Ok(CsrParts {
        cri_raw: cri.raw,
        subject_raw: subject.raw,
        spki_raw: spki.raw,
        sig_alg_oids,
        signature,
    })
}

pub(crate) struct RsaSpkiInfo {
    pub public_key: rsa::PublicKey,
    pub modulus_bits: usize,
}

pub(crate) fn parse_rsa_spki(spki_der: &[u8]) -> Result<RsaSpkiInfo> {
    let spki = ber::parse_exact_tlv(spki_der)?;
    ber::expect_universal(&spki, true, 16)?;
    let fields = ber::parse_children(&spki)?;
    if fields.len() != 2 {
        return Err(Error::Csr("invalid SubjectPublicKeyInfo".into()));
    }
    let (alg_oids, _) = crypto::parse_alg_id(&fields[0])?;
    if alg_oids != [1, 2, 840, 113549, 1, 1, 1] {
        return Err(Error::Csr("only RSA public keys are supported".into()));
    }
    let (unused, key_bytes) = ber::bit_string_content(&fields[1])?;
    if unused != 0 {
        return Err(Error::Csr("invalid RSA public key bit string".into()));
    }
    let rsa_pub = ber::parse_exact_tlv(key_bytes)?;
    ber::expect_universal(&rsa_pub, true, 16)?;
    let pub_fields = ber::parse_children(&rsa_pub)?;
    if pub_fields.len() != 2 {
        return Err(Error::Csr("invalid RSAPublicKey".into()));
    }
    let n_content = ber::integer_content(&pub_fields[0])?;
    let _e_content = ber::integer_content(&pub_fields[1])?;
    if n_content[0] & 0x80 != 0 {
        return Err(Error::Csr("negative RSA modulus".into()));
    }
    let mut n = n_content;
    while n.len() > 1 && n[0] == 0 {
        n = &n[1..];
    }
    if n.is_empty() || n.iter().all(|&b| b == 0) {
        return Err(Error::Csr("zero RSA modulus".into()));
    }
    let modulus_bits = n.len() * 8 - n[0].leading_zeros() as usize;
    let public_key = rsa::PublicKey::from_public_key_der(spki_der)
        .map_err(|err| Error::Csr(format!("invalid RSA public key: {err}")))?;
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
    let spki = key.public_key_spki_der()?;
    let mut rdns = Vec::new();
    if let Some(org) = organization {
        let attr = ber::sequence(&[ber::oid_from_str("2.5.4.10")?, ber::utf8_string(org)]);
        rdns.push(ber::set_sorted(vec![attr]));
    }
    if let Some(unit) = organizational_unit {
        let attr = ber::sequence(&[ber::oid_from_str("2.5.4.11")?, ber::utf8_string(unit)]);
        rdns.push(ber::set_sorted(vec![attr]));
    }
    let subject = ber::sequence(&rdns);
    let mut attr_bytes = Vec::new();
    if let Some(challenge) = challenge {
        let attr = ber::sequence(&[
            ber::oid_from_str("1.2.840.113549.1.9.7")?,
            ber::set_sorted(vec![ber::utf8_string(challenge)]),
        ]);
        attr_bytes.extend_from_slice(&attr);
    }
    let attributes = ber::context_constructed(0, &attr_bytes);
    let cri = ber::sequence(&[
        ber::integer_u64(0),
        subject,
        spki,
        attributes,
    ]);
    let signature = key.sign_pkcs1v15_sha256(&cri)?;
    let sig_alg = ber::sequence(&[
        ber::oid_from_str("1.2.840.113549.1.1.11")?,
        ber::null(),
    ]);
    Ok(ber::sequence(&[
        cri,
        sig_alg,
        ber::bit_string(0, &signature),
    ]))
}

pub fn csr_public_key_spki(csr_der: &[u8]) -> Result<Vec<u8>> {
    let parts = parse_csr(csr_der)?;
    Ok(parts.spki_raw.to_vec())
}

pub fn csr_public_key_sha256(csr_der: &[u8]) -> Result<String> {
    let spki = csr_public_key_spki(csr_der)?;
    Ok(crypto::sha256_hex(&spki))
}

pub fn validate_rsa_csr(csr_der: &[u8], min_bits: usize) -> Result<()> {
    if csr_der.len() > MAX_CSR_LEN {
        return Err(Error::Csr("CSR exceeds 16 KiB limit".into()));
    }
    let parts = parse_csr(csr_der)?;
    let info = parse_rsa_spki(parts.spki_raw)?;
    if info.modulus_bits < min_bits {
        return Err(Error::Csr(format!(
            "RSA modulus is {} bits, minimum is {min_bits}",
            info.modulus_bits
        )));
    }
    let digest = DigestAlg::from_signature_oid(&parts.sig_alg_oids)
        .ok_or_else(|| Error::Csr("unsupported CSR signature algorithm".into()))?;
    digest.verify_rsa(&info.public_key, parts.cri_raw, parts.signature)?;
    Ok(())
}
