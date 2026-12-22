use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};

use crate::ber::{self, Tlv};
use crate::crypto::{self, DigestAlg};
use crate::{Certificate, Error, PrivateKey, Result};

const OID_ID_DATA: &str = "1.2.840.113549.1.7.1";
const OID_ID_SIGNED_DATA: &str = "1.2.840.113549.1.7.2";
const OID_ID_ENVELOPED_DATA: &str = "1.2.840.113549.1.7.3";
const OID_SIGNED_ATTR_CONTENT_TYPE: &str = "1.2.840.113549.1.9.3";
const OID_SIGNED_ATTR_MESSAGE_DIGEST: &str = "1.2.840.113549.1.9.4";
const OID_RSA_ENCRYPTION: &str = "1.2.840.113549.1.1.1";
const OID_AES128_CBC: &str = "2.16.840.1.101.3.4.1.2";
const OID_AES192_CBC: &str = "2.16.840.1.101.3.4.1.22";
const OID_AES256_CBC: &str = "2.16.840.1.101.3.4.1.42";

fn oid_is(oids: &[u64], expected: &str) -> bool {
    match ber::parse_oid_str(expected) {
        Ok(arcs) => arcs.as_slice() == oids,
        Err(_) => false,
    }
}

fn issuer_and_serial(cert: &Certificate) -> Result<Vec<u8>> {
    Ok(ber::sequence(&[
        cert.issuer_raw_der()?,
        ber::integer_from_content(&cert.serial_raw_content()?),
    ]))
}

fn framework_alg_id(oid: &str, params: Option<Vec<u8>>) -> Result<Vec<u8>> {
    let oid_der = ber::oid_from_str(oid)?;
    match params {
        Some(params) => Ok(ber::sequence(&[oid_der, params])),
        None => Ok(ber::sequence(&[oid_der])),
    }
}

fn rsa_alg_id() -> Result<Vec<u8>> {
    framework_alg_id(OID_RSA_ENCRYPTION, Some(ber::null()))
}

fn sha256_alg_id() -> Vec<u8> {
    DigestAlg::Sha256.digest_alg_id()
}

fn build_attribute(oid: &[u64], value_der: &[u8]) -> Result<Vec<u8>> {
    if ber::parse_exact_tlv(value_der).is_err() {
        return Err(Error::Cms("attribute value is not a DER value".into()));
    }
    let oid_der = ber::oid_arcs(oid)?;
    let values = ber::encode_tlv(ber::CLASS_UNIVERSAL, true, 17, value_der);
    Ok(ber::sequence(&[oid_der, values]))
}

fn build_signed_data(
    content: &[u8],
    cert: &Certificate,
    key: &PrivateKey,
    custom_attributes: Option<&[(Vec<u64>, Vec<u8>)]>,
    inline_content: bool,
) -> Result<Vec<u8>> {
    if !cert.matches_private_key(key) {
        return Err(Error::Key(
            "private key does not match signer certificate".into(),
        ));
    }
    let mut encap_fields = vec![ber::oid_from_str(OID_ID_DATA)?];
    if inline_content {
        encap_fields.push(ber::context_explicit(0, &ber::octet_string(content)));
    }
    let encap_content_info = ber::sequence(&encap_fields);
    let certificates = ber::context_constructed(0, cert.to_der());

    let signer_info = match custom_attributes {
        None => {
            let signature = key.sign_pkcs1v15_sha256(content)?;
            ber::sequence(&[
                ber::integer_u64(1),
                issuer_and_serial(cert)?,
                sha256_alg_id(),
                rsa_alg_id()?,
                ber::octet_string(&signature),
            ])
        }
        Some(attributes) => {
            let mut attr_tlvs = Vec::with_capacity(attributes.len() + 2);
            let content_type_value = ber::oid_from_str(OID_ID_DATA)?;
            attr_tlvs.push(build_attribute(
                &ber::parse_oid_str(OID_SIGNED_ATTR_CONTENT_TYPE)?,
                &content_type_value,
            )?);
            let digest_value = ber::octet_string(&crypto::sha256(content));
            attr_tlvs.push(build_attribute(
                &ber::parse_oid_str(OID_SIGNED_ATTR_MESSAGE_DIGEST)?,
                &digest_value,
            )?);
            for (oid, value) in attributes {
                attr_tlvs.push(build_attribute(oid, value)?);
            }
            attr_tlvs.sort();
            let mut attrs_content = Vec::new();
            for attr in &attr_tlvs {
                attrs_content.extend_from_slice(attr);
            }
            let signed_attrs_set = ber::encode_tlv(ber::CLASS_UNIVERSAL, true, 17, &attrs_content);
            let signature = key.sign_pkcs1v15_sha256(&signed_attrs_set)?;
            ber::sequence(&[
                ber::integer_u64(1),
                issuer_and_serial(cert)?,
                sha256_alg_id(),
                ber::context_constructed(0, &attrs_content),
                rsa_alg_id()?,
                ber::octet_string(&signature),
            ])
        }
    };

    let signed_data = ber::sequence(&[
        ber::integer_u64(1),
        ber::set_sorted(vec![sha256_alg_id()]),
        encap_content_info,
        certificates,
        ber::set_sorted(vec![signer_info]),
    ]);
    Ok(ber::sequence(&[
        ber::oid_from_str(OID_ID_SIGNED_DATA)?,
        ber::context_explicit(0, &signed_data),
    ]))
}

pub fn cms_sign_inline(content: &[u8], cert: &Certificate, key: &PrivateKey) -> Result<Vec<u8>> {
    build_signed_data(content, cert, key, None, true)
}

pub fn cms_sign_with_attributes(
    content: &[u8],
    cert: &Certificate,
    key: &PrivateKey,
    attributes: &[(Vec<u64>, Vec<u8>)],
    inline_content: bool,
) -> Result<Vec<u8>> {
    build_signed_data(content, cert, key, Some(attributes), inline_content)
}

fn content_info_inner<'a>(der: &'a [u8], expected_oid: &str) -> Result<Tlv<'a>> {
    let ci = ber::parse_exact_tlv(der)?;
    ber::expect_universal(&ci, true, 16)?;
    let fields = ber::parse_children(&ci)?;
    if fields.len() != 2 {
        return Err(Error::Cms("invalid ContentInfo".into()));
    }
    let oid = ber::decode_oid(&fields[0])?;
    if !oid_is(&oid, expected_oid) {
        return Err(Error::Cms(format!(
            "unexpected CMS contentType {}",
            ber::oid_string(&oid)
        )));
    }
    ber::expect_context(&fields[1], true, 0)?;
    let inner = ber::parse_children(&fields[1])?;
    if inner.len() != 1 {
        return Err(Error::Cms("invalid ContentInfo content field".into()));
    }
    Ok(inner[0])
}

struct ParsedSignedData<'a> {
    encap_content_type: Vec<u64>,
    content: Option<Vec<u8>>,
    certificates: Vec<Certificate>,
    signers: Vec<ParsedSignerInfo<'a>>,
}

enum SignerId {
    IssuerAndSerial { issuer: Vec<u8>, serial: Vec<u8> },
    SubjectKeyIdentifier(Vec<u8>),
}

struct ParsedSignerInfo<'a> {
    sid: SignerId,
    digest: DigestAlg,
    signed_attrs: Option<Tlv<'a>>,
    signature_alg: Vec<u64>,
    signature: Vec<u8>,
}

fn parse_signer_info<'a>(tlv: &Tlv<'a>) -> Result<ParsedSignerInfo<'a>> {
    ber::expect_universal(tlv, true, 16)?;
    let fields = ber::parse_children(tlv)?;
    let mut idx = 0usize;
    let version_field = fields
        .get(idx)
        .ok_or_else(|| Error::Cms("truncated SignerInfo".into()))?;
    let _version = ber::integer_to_u64(version_field)?;
    idx += 1;
    let sid_field = fields
        .get(idx)
        .ok_or_else(|| Error::Cms("truncated SignerInfo sid".into()))?;
    idx += 1;
    let sid = if sid_field.tag.class == ber::CLASS_UNIVERSAL
        && sid_field.tag.constructed
        && sid_field.tag.number == 16
    {
        let sid_fields = ber::parse_children(sid_field)?;
        if sid_fields.len() != 2 {
            return Err(Error::Cms("invalid IssuerAndSerialNumber".into()));
        }
        ber::expect_universal(&sid_fields[0], true, 16)?;
        let serial = ber::integer_content(&sid_fields[1])?.to_vec();
        SignerId::IssuerAndSerial {
            issuer: sid_fields[0].raw.to_vec(),
            serial,
        }
    } else if sid_field.is_context(0) {
        let keyid = if sid_field.tag.constructed {
            let mut out = Vec::new();
            for child in ber::parse_children(sid_field)? {
                out.extend_from_slice(&ber::octet_string_content(&child)?);
            }
            out
        } else {
            sid_field.content.to_vec()
        };
        SignerId::SubjectKeyIdentifier(keyid)
    } else {
        return Err(Error::Cms("unsupported SignerIdentifier".into()));
    };
    let digest_field = fields
        .get(idx)
        .ok_or_else(|| Error::Cms("truncated SignerInfo digestAlgorithm".into()))?;
    idx += 1;
    let (digest_oids, _) = crypto::parse_alg_id(digest_field)?;
    let digest = DigestAlg::from_digest_oid(&digest_oids)
        .ok_or_else(|| Error::Cms("unsupported CMS digestAlgorithm".into()))?;
    let mut signed_attrs = None;
    if let Some(field) = fields.get(idx)
        && field.tag.class == ber::CLASS_CONTEXT
        && field.tag.number == 0
        && field.tag.constructed
    {
        signed_attrs = Some(*field);
        idx += 1;
    }
    let sig_alg_field = fields
        .get(idx)
        .ok_or_else(|| Error::Cms("truncated SignerInfo signatureAlgorithm".into()))?;
    idx += 1;
    let (signature_alg, _) = crypto::parse_alg_id(sig_alg_field)?;
    let sig_field = fields
        .get(idx)
        .ok_or_else(|| Error::Cms("truncated SignerInfo signature".into()))?;
    idx += 1;
    let signature = ber::octet_string_content(sig_field)?;
    if let Some(field) = fields.get(idx)
        && field.tag.class == ber::CLASS_CONTEXT
        && field.tag.number == 1
        && field.tag.constructed
    {
        idx += 1;
    }
    if idx != fields.len() {
        return Err(Error::Cms("unexpected trailing SignerInfo fields".into()));
    }
    Ok(ParsedSignerInfo {
        sid,
        digest,
        signed_attrs,
        signature_alg,
        signature,
    })
}

fn parse_signed_data_der<'a>(der: &'a [u8]) -> Result<ParsedSignedData<'a>> {
    let sd_tlv = content_info_inner(der, OID_ID_SIGNED_DATA)?;
    ber::expect_universal(&sd_tlv, true, 16)?;
    let fields = ber::parse_children(&sd_tlv)?;
    if fields.len() < 4 {
        return Err(Error::Cms("truncated SignedData".into()));
    }
    let _version = ber::integer_to_u64(&fields[0])?;
    ber::expect_universal(&fields[1], true, 17)?;
    let encap = &fields[2];
    ber::expect_universal(encap, true, 16)?;
    let encap_fields = ber::parse_children(encap)?;
    if encap_fields.is_empty() || encap_fields.len() > 2 {
        return Err(Error::Cms("invalid EncapsulatedContentInfo".into()));
    }
    let encap_content_type = ber::decode_oid(&encap_fields[0])?;
    let content = if let Some(econtent) = encap_fields.get(1) {
        ber::expect_context(econtent, true, 0)?;
        let inner = ber::parse_children(econtent)?;
        if inner.len() != 1 {
            return Err(Error::Cms("invalid eContent".into()));
        }
        Some(ber::octet_string_content(&inner[0])?)
    } else {
        None
    };
    let mut idx = 3usize;
    let mut certificates = Vec::new();
    if let Some(field) = fields.get(idx)
        && field.tag.class == ber::CLASS_CONTEXT
        && field.tag.number == 0
        && field.tag.constructed
    {
        for choice in ber::parse_children(field)? {
            if choice.tag.class == ber::CLASS_UNIVERSAL
                && choice.tag.constructed
                && choice.tag.number == 16
            {
                certificates.push(Certificate::from_der(choice.raw)?);
            }
        }
        idx += 1;
    }
    if let Some(field) = fields.get(idx)
        && field.tag.class == ber::CLASS_CONTEXT
        && field.tag.number == 1
    {
        idx += 1;
    }
    let signer_infos = fields
        .get(idx)
        .ok_or_else(|| Error::Cms("SignedData has no signerInfos".into()))?;
    idx += 1;
    if idx != fields.len() {
        return Err(Error::Cms("unexpected trailing SignedData fields".into()));
    }
    ber::expect_universal(signer_infos, true, 17)?;
    let mut signers = Vec::new();
    for signer_tlv in ber::parse_children(signer_infos)? {
        signers.push(parse_signer_info(&signer_tlv)?);
    }
    Ok(ParsedSignedData {
        encap_content_type,
        content,
        certificates,
        signers,
    })
}

struct ParsedAttribute {
    oid: Vec<u64>,
    values: Vec<Vec<u8>>,
}

type RawAttribute = (Vec<u64>, Vec<u8>);

fn parse_signed_attributes(tlv: &Tlv<'_>) -> Result<(Vec<ParsedAttribute>, Vec<RawAttribute>)> {
    ber::expect_context(tlv, true, 0)?;
    let attrs = ber::parse_children(tlv)?;
    let mut parsed = Vec::new();
    let mut flat = Vec::new();
    for attr_tlv in &attrs {
        ber::expect_universal(attr_tlv, true, 16)?;
        let fields = ber::parse_children(attr_tlv)?;
        if fields.len() != 2 {
            return Err(Error::Cms("invalid signed attribute".into()));
        }
        let oid = ber::decode_oid(&fields[0])?;
        ber::expect_universal(&fields[1], true, 17)?;
        let values = ber::parse_children(&fields[1])?;
        if values.is_empty() {
            return Err(Error::Cms("empty signed attribute value set".into()));
        }
        let mut raw_values = Vec::with_capacity(values.len());
        for value in &values {
            raw_values.push(value.raw.to_vec());
            flat.push((oid.clone(), value.raw.to_vec()));
        }
        parsed.push(ParsedAttribute {
            oid,
            values: raw_values,
        });
    }
    Ok((parsed, flat))
}

fn encode_set_from_raw(values: &[Vec<u8>]) -> Vec<u8> {
    let total: usize = values.iter().map(Vec::len).sum();
    let mut content = Vec::with_capacity(total);
    for value in values {
        content.extend_from_slice(value);
    }
    ber::encode_tlv(ber::CLASS_UNIVERSAL, true, 17, &content)
}

fn normalize_int(bytes: &[u8]) -> &[u8] {
    let mut out = bytes;
    while out.len() > 1 && out[0] == 0 {
        out = &out[1..];
    }
    out
}

fn cert_matches_sid(cert: &Certificate, sid: &SignerId) -> bool {
    match sid {
        SignerId::IssuerAndSerial { issuer, serial } => {
            let issuer_ok = cert
                .issuer_raw_der()
                .map(|value| value.as_slice() == issuer.as_slice())
                .unwrap_or(false);
            let serial_ok = cert
                .serial_raw_content()
                .map(|value| normalize_int(&value) == normalize_int(serial))
                .unwrap_or(false);
            issuer_ok && serial_ok
        }
        SignerId::SubjectKeyIdentifier(keyid) => cert
            .subject_key_identifier()
            .map(|value| value == *keyid)
            .unwrap_or(false),
    }
}

fn check_signature_algorithm(oids: &[u64], digest: DigestAlg) -> Result<()> {
    if oid_is(oids, OID_RSA_ENCRYPTION) {
        return Ok(());
    }
    if let Some(implied) = DigestAlg::from_signature_oid(oids) {
        if implied == digest {
            return Ok(());
        }
        return Err(Error::Cms(
            "CMS signature algorithm digest does not match digestAlgorithm".into(),
        ));
    }
    Err(Error::Cms("unsupported CMS signature algorithm".into()))
}

fn verify_signer(
    signer: &ParsedSignerInfo<'_>,
    cert: &Certificate,
    encap_content_type: &[u64],
    content: &[u8],
) -> Result<()> {
    check_signature_algorithm(&signer.signature_alg, signer.digest)?;
    let public = cert.rsa_public_key()?;
    if let Some(signed_attrs_tlv) = signer.signed_attrs {
        let (parsed_attrs, _) = parse_signed_attributes(&signed_attrs_tlv)?;
        let digest_attrs: Vec<_> = parsed_attrs
            .iter()
            .filter(|attr| oid_is(&attr.oid, OID_SIGNED_ATTR_MESSAGE_DIGEST))
            .collect();
        if digest_attrs.len() != 1 || digest_attrs[0].values.len() != 1 {
            return Err(Error::Cms(
                "signed attributes must contain exactly one messageDigest".into(),
            ));
        }
        let md_tlv = ber::parse_exact_tlv(&digest_attrs[0].values[0])?;
        let md = ber::octet_string_content(&md_tlv)?;
        if md != signer.digest.digest(content) {
            return Err(Error::Cms("messageDigest does not match content".into()));
        }
        let content_type_attrs: Vec<_> = parsed_attrs
            .iter()
            .filter(|attr| oid_is(&attr.oid, OID_SIGNED_ATTR_CONTENT_TYPE))
            .collect();
        if content_type_attrs.len() > 1 {
            return Err(Error::Cms("duplicate content-type signed attribute".into()));
        }
        if let Some(attr) = content_type_attrs.first() {
            if attr.values.len() != 1 {
                return Err(Error::Cms("invalid content-type signed attribute".into()));
            }
            let ct_tlv = ber::parse_exact_tlv(&attr.values[0])?;
            let ct_oid = ber::decode_oid(&ct_tlv)?;
            if ct_oid != *encap_content_type {
                return Err(Error::Cms(
                    "content-type signed attribute does not match eContentType".into(),
                ));
            }
        }
        let attr_tlvs = ber::parse_children(&signed_attrs_tlv)?;
        let raw_attrs: Vec<Vec<u8>> = attr_tlvs.iter().map(|attr| attr.raw.to_vec()).collect();
        let mut sorted = raw_attrs.clone();
        sorted.sort();
        let sorted_der = encode_set_from_raw(&sorted);
        let original_der = encode_set_from_raw(&raw_attrs);
        let first = signer
            .digest
            .verify_rsa(&public, &sorted_der, &signer.signature);
        if first.is_ok() {
            return Ok(());
        }
        if original_der != sorted_der {
            signer
                .digest
                .verify_rsa(&public, &original_der, &signer.signature)?;
            return Ok(());
        }
        first?;
        Ok(())
    } else {
        signer
            .digest
            .verify_rsa(&public, content, &signer.signature)
    }
}

pub fn cms_verify_detached(signature_der: &[u8], content: &[u8]) -> Result<Certificate> {
    let signed = parse_signed_data_der(signature_der)?;
    if signed.signers.is_empty() {
        return Err(Error::Cms("CMS SignedData has no signers".into()));
    }
    let mut last_error: Option<Error> = None;
    for signer in &signed.signers {
        let Some(cert) = signed
            .certificates
            .iter()
            .find(|cert| cert_matches_sid(cert, &signer.sid))
        else {
            last_error = Some(Error::Cms(
                "signer certificate not found in CMS data".into(),
            ));
            continue;
        };
        match verify_signer(signer, cert, &signed.encap_content_type, content) {
            Ok(()) => return Ok(cert.clone()),
            Err(err) => last_error = Some(err),
        }
    }
    Err(last_error.unwrap_or_else(|| Error::Cms("no valid CMS signer".into())))
}

/// Attached CMS SignedData whose single signature has been verified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CmsVerifiedContent {
    pub content: Vec<u8>,
    pub signer: Certificate,
    /// Every certificate the SignedData carries, including the signer.
    pub certificates: Vec<Certificate>,
}

/// Verify attached SignedData with exactly one signer whose certificate is
/// included. The signer certificate itself is not checked against any trust
/// anchor.
pub fn cms_verify_attached(der: &[u8]) -> Result<CmsVerifiedContent> {
    let signed = parse_signed_data_der(der)?;
    let [signer] = signed.signers.as_slice() else {
        return Err(Error::Cms(format!(
            "expected exactly one CMS signer, found {}",
            signed.signers.len()
        )));
    };
    let content = signed
        .content
        .clone()
        .ok_or_else(|| Error::Cms("CMS SignedData has no content".into()))?;
    let certificate = signed
        .certificates
        .iter()
        .find(|cert| cert_matches_sid(cert, &signer.sid))
        .ok_or_else(|| Error::Cms("signer certificate not found in CMS data".into()))?;
    verify_signer(signer, certificate, &signed.encap_content_type, &content)?;
    Ok(CmsVerifiedContent {
        content,
        signer: certificate.clone(),
        certificates: signed.certificates,
    })
}

pub fn cms_signed_data_content(der: &[u8]) -> Result<Option<Vec<u8>>> {
    let signed = parse_signed_data_der(der)?;
    Ok(signed.content)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CmsSignedData {
    pub content: Option<Vec<u8>>,
    pub signer_certificate: Option<Certificate>,
    pub certificates: Vec<Certificate>,
    pub attributes: Vec<(Vec<u64>, Vec<u8>)>,
}

pub fn cms_parse_signed_data(der: &[u8]) -> Result<CmsSignedData> {
    let signed = parse_signed_data_der(der)?;
    let mut signer_certificate = None;
    let mut attributes = Vec::new();
    if let Some(signer) = signed.signers.first() {
        if let Some(signed_attrs) = signer.signed_attrs {
            let (_parsed, flat) = parse_signed_attributes(&signed_attrs)?;
            attributes = flat;
        }
        signer_certificate = signed
            .certificates
            .iter()
            .find(|cert| cert_matches_sid(cert, &signer.sid))
            .cloned();
    }
    Ok(CmsSignedData {
        content: signed.content,
        signer_certificate,
        certificates: signed.certificates.clone(),
        attributes,
    })
}

pub fn cms_degenerate_certificates(certs: &[Certificate]) -> Result<Vec<u8>> {
    let mut certs_sorted: Vec<Vec<u8>> = certs.iter().map(|c| c.to_der().to_vec()).collect();
    certs_sorted.sort();
    let mut certs_content = Vec::new();
    for cert in &certs_sorted {
        certs_content.extend_from_slice(cert);
    }
    let certificates = ber::context_constructed(0, &certs_content);
    let encap = ber::sequence(&[ber::oid_from_str(OID_ID_DATA)?]);
    let signed_data = ber::sequence(&[
        ber::integer_u64(1),
        ber::encode_tlv(ber::CLASS_UNIVERSAL, true, 17, &[]),
        encap,
        certificates,
        ber::encode_tlv(ber::CLASS_UNIVERSAL, true, 17, &[]),
    ]);
    Ok(ber::sequence(&[
        ber::oid_from_str(OID_ID_SIGNED_DATA)?,
        ber::context_explicit(0, &signed_data),
    ]))
}

pub fn cms_enveloped_encrypt(content: &[u8], recipient_cert: &Certificate) -> Result<Vec<u8>> {
    let key_vec = crate::key::random_bytes(16)?;
    let iv_vec = crate::key::random_bytes(16)?;
    let key: [u8; 16] = key_vec
        .as_slice()
        .try_into()
        .map_err(|_| Error::Crypto("failed to generate AES key".into()))?;
    let iv: [u8; 16] = iv_vec
        .as_slice()
        .try_into()
        .map_err(|_| Error::Crypto("failed to generate AES IV".into()))?;
    cms_enveloped_encrypt_with_key(content, recipient_cert, &key, &iv)
}

pub fn cms_enveloped_encrypt_with_key(
    content: &[u8],
    recipient_cert: &Certificate,
    aes_key: &[u8; 16],
    iv: &[u8; 16],
) -> Result<Vec<u8>> {
    let ciphertext = aes128_encrypt(aes_key, iv, content);
    let public = recipient_cert.rsa_public_key()?;
    let encrypted_key = public
        .pkcs1v15_encrypt_with_rng(&mut getrandom::SysRng, aes_key)
        .map_err(|err| Error::Crypto(format!("RSA key encryption failed: {err}")))?;
    let enc_alg = ber::sequence(&[ber::oid_from_str(OID_AES128_CBC)?, ber::octet_string(iv)]);
    let encrypted_content = ber::context_primitive(0, &ciphertext);
    let eci = ber::sequence(&[ber::oid_from_str(OID_ID_DATA)?, enc_alg, encrypted_content]);
    let ktri = ber::sequence(&[
        ber::integer_u64(0),
        issuer_and_serial(recipient_cert)?,
        rsa_alg_id()?,
        ber::octet_string(&encrypted_key),
    ]);
    let enveloped = ber::sequence(&[ber::integer_u64(0), ber::set_sorted(vec![ktri]), eci]);
    Ok(ber::sequence(&[
        ber::oid_from_str(OID_ID_ENVELOPED_DATA)?,
        ber::context_explicit(0, &enveloped),
    ]))
}

struct KeyTransRecipient {
    issuer: Vec<u8>,
    serial: Vec<u8>,
    key_alg: Vec<u64>,
    encrypted_key: Vec<u8>,
}

fn implicit_octet_content(tlv: &Tlv<'_>) -> Result<Vec<u8>> {
    ber::expect_context(tlv, tlv.tag.constructed, 0)?;
    if !tlv.tag.constructed {
        return Ok(tlv.content.to_vec());
    }
    let mut out = Vec::new();
    for child in ber::parse_children(tlv)? {
        out.extend_from_slice(&ber::octet_string_content(&child)?);
    }
    Ok(out)
}

pub fn cms_enveloped_decrypt(der: &[u8], cert: &Certificate, key: &PrivateKey) -> Result<Vec<u8>> {
    if !cert.matches_private_key(key) {
        return Err(Error::Key(
            "private key does not match recipient certificate".into(),
        ));
    }
    let enveloped = content_info_inner(der, OID_ID_ENVELOPED_DATA)?;
    ber::expect_universal(&enveloped, true, 16)?;
    let fields = ber::parse_children(&enveloped)?;
    if fields.len() < 3 {
        return Err(Error::Cms("truncated EnvelopedData".into()));
    }
    let _version = ber::integer_to_u64(&fields[0])?;
    let mut idx = 1usize;
    if let Some(field) = fields.get(idx)
        && field.tag.class == ber::CLASS_CONTEXT
        && field.tag.number == 0
        && field.tag.constructed
    {
        idx += 1;
    }
    let recipient_infos = fields
        .get(idx)
        .ok_or_else(|| Error::Cms("missing RecipientInfos".into()))?;
    idx += 1;
    ber::expect_universal(recipient_infos, true, 17)?;
    let eci = fields
        .get(idx)
        .ok_or_else(|| Error::Cms("missing EncryptedContentInfo".into()))?;
    idx += 1;
    if let Some(field) = fields.get(idx)
        && field.tag.class == ber::CLASS_CONTEXT
        && field.tag.number == 1
    {
        idx += 1;
    }
    if idx != fields.len() {
        return Err(Error::Cms(
            "unexpected trailing EnvelopedData fields".into(),
        ));
    }

    let cert_issuer = cert.issuer_raw_der()?;
    let cert_serial = cert.serial_raw_content()?;
    let mut matched: Option<KeyTransRecipient> = None;
    let mut first: Option<KeyTransRecipient> = None;
    for ri in ber::parse_children(recipient_infos)? {
        if !(ri.tag.class == ber::CLASS_UNIVERSAL && ri.tag.constructed && ri.tag.number == 16) {
            continue;
        }
        let ktri_fields = ber::parse_children(&ri)?;
        if ktri_fields.len() != 4 {
            return Err(Error::Cms("invalid KeyTransRecipientInfo".into()));
        }
        let _version = ber::integer_to_u64(&ktri_fields[0])?;
        ber::expect_universal(&ktri_fields[1], true, 16)?;
        let rid = ber::parse_children(&ktri_fields[1])?;
        if rid.len() != 2 {
            return Err(Error::Cms("invalid RecipientIdentifier".into()));
        }
        let issuer = rid[0].raw.to_vec();
        let serial = ber::integer_content(&rid[1])?.to_vec();
        let (key_alg, _) = crypto::parse_alg_id(&ktri_fields[2])?;
        let encrypted_key = ber::octet_string_content(&ktri_fields[3])?;
        let recipient = KeyTransRecipient {
            issuer,
            serial,
            key_alg,
            encrypted_key,
        };
        let is_match = recipient.issuer.as_slice() == cert_issuer.as_slice()
            && normalize_int(&recipient.serial) == normalize_int(&cert_serial);
        if is_match {
            matched = Some(recipient);
            break;
        }
        if first.is_none() {
            first = Some(recipient);
        }
    }
    let recipient = matched
        .or(first)
        .ok_or_else(|| Error::Cms("no KeyTransRecipientInfo found".into()))?;
    if !oid_is(&recipient.key_alg, OID_RSA_ENCRYPTION) {
        return Err(Error::Cms("unsupported keyEncryptionAlgorithm".into()));
    }
    let key_bytes = key
        .rsa_private_key()
        .pkcs1v15_decrypt(&recipient.encrypted_key)
        .map_err(|err| Error::Crypto(format!("RSA key decryption failed: {err}")))?;

    ber::expect_universal(eci, true, 16)?;
    let eci_fields = ber::parse_children(eci)?;
    if eci_fields.len() < 2 || eci_fields.len() > 3 {
        return Err(Error::Cms("invalid EncryptedContentInfo".into()));
    }
    let content_type = ber::decode_oid(&eci_fields[0])?;
    if !oid_is(&content_type, OID_ID_DATA) {
        return Err(Error::Cms("unsupported encrypted content type".into()));
    }
    let (alg_oids, params) = crypto::parse_alg_id(&eci_fields[1])?;
    let params = params.ok_or_else(|| Error::Cms("missing AES IV parameter".into()))?;
    let iv_bytes = ber::octet_string_content(&params)?;
    let iv: [u8; 16] = iv_bytes
        .as_slice()
        .try_into()
        .map_err(|_| Error::Cms("invalid AES IV length".into()))?;
    let encrypted = eci_fields
        .get(2)
        .ok_or_else(|| Error::Cms("missing encryptedContent".into()))?;
    let ciphertext = implicit_octet_content(encrypted)?;

    let expected_len = if oid_is(&alg_oids, OID_AES128_CBC) {
        16
    } else if oid_is(&alg_oids, OID_AES192_CBC) {
        24
    } else if oid_is(&alg_oids, OID_AES256_CBC) {
        32
    } else {
        return Err(Error::Cms("unsupported contentEncryptionAlgorithm".into()));
    };
    if key_bytes.len() != expected_len {
        return Err(Error::Cms(
            "decrypted content encryption key has wrong length".into(),
        ));
    }
    let plaintext = match expected_len {
        16 => {
            let key_arr: [u8; 16] = key_bytes
                .as_slice()
                .try_into()
                .map_err(|_| Error::Cms("invalid AES-128 key".into()))?;
            aes128_decrypt(&key_arr, &iv, &ciphertext)?
        }
        24 => {
            let key_arr: [u8; 24] = key_bytes
                .as_slice()
                .try_into()
                .map_err(|_| Error::Cms("invalid AES-192 key".into()))?;
            aes192_decrypt(&key_arr, &iv, &ciphertext)?
        }
        _ => {
            let key_arr: [u8; 32] = key_bytes
                .as_slice()
                .try_into()
                .map_err(|_| Error::Cms("invalid AES-256 key".into()))?;
            aes256_decrypt(&key_arr, &iv, &ciphertext)?
        }
    };
    Ok(plaintext)
}

fn aes128_encrypt(key: &[u8; 16], iv: &[u8; 16], data: &[u8]) -> Vec<u8> {
    let encryptor = cbc::Encryptor::<aes::Aes128>::new(key.into(), iv.into());
    encryptor.encrypt_padded_vec::<Pkcs7>(data)
}

fn aes128_decrypt(key: &[u8; 16], iv: &[u8; 16], data: &[u8]) -> Result<Vec<u8>> {
    let decryptor = cbc::Decryptor::<aes::Aes128>::new(key.into(), iv.into());
    decryptor
        .decrypt_padded_vec::<Pkcs7>(data)
        .map_err(|_| Error::Crypto("AES-128-CBC padding error".into()))
}

fn aes192_decrypt(key: &[u8; 24], iv: &[u8; 16], data: &[u8]) -> Result<Vec<u8>> {
    let decryptor = cbc::Decryptor::<aes::Aes192>::new(key.into(), iv.into());
    decryptor
        .decrypt_padded_vec::<Pkcs7>(data)
        .map_err(|_| Error::Crypto("AES-192-CBC padding error".into()))
}

fn aes256_decrypt(key: &[u8; 32], iv: &[u8; 16], data: &[u8]) -> Result<Vec<u8>> {
    let decryptor = cbc::Decryptor::<aes::Aes256>::new(key.into(), iv.into());
    decryptor
        .decrypt_padded_vec::<Pkcs7>(data)
        .map_err(|_| Error::Crypto("AES-256-CBC padding error".into()))
}
