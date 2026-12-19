use std::fmt;

use der::Decode as _;
use spki::DecodePublicKey;
use x509_parser::certificate::X509Certificate;
use x509_parser::parse_x509_certificate;
use x509_parser::x509::{AttributeTypeAndValue, X509Name};

use crate::ber;
use crate::crypto::{self, DigestAlg};
use crate::csr;
use crate::pem;
use crate::{Error, PrivateKey, Result};

const OID_CN: &str = "2.5.4.3";
const OID_OU: &str = "2.5.4.11";
const OID_UID: &str = "0.9.2342.19200300.100.1.1";

const OID_BASIC_CONSTRAINTS: &str = "2.5.29.19";
const OID_KEY_USAGE: &str = "2.5.29.15";
const OID_EXT_KEY_USAGE: &str = "2.5.29.37";
const OID_SUBJECT_KEY_IDENTIFIER: &str = "2.5.29.14";

const OID_SHA256_WITH_RSA: &str = "1.2.840.113549.1.1.11";

/// Common name and related attributes extracted from an X.509 name.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CertificateName {
    pub common_name: Option<String>,
    pub organization: Option<String>,
    pub organizational_unit: Option<String>,
    pub user_id: Option<String>,
}

/// A parsed X.509 certificate backed by its original DER encoding.
#[derive(Clone, PartialEq, Eq)]
pub struct Certificate {
    der: Vec<u8>,
}

impl fmt::Debug for Certificate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Certificate")
            .field("fingerprint_sha256", &self.fingerprint_sha256())
            .finish()
    }
}

fn parsed_error(err: impl fmt::Display) -> Error {
    Error::Certificate(format!("invalid X.509 certificate: {err}"))
}

fn parse_cert_der(der: &[u8]) -> Result<X509Certificate<'_>> {
    let tlv = ber::parse_exact_tlv(der)?;
    ber::expect_universal(&tlv, true, 16)?;
    let (rest, cert) = parse_x509_certificate(der).map_err(parsed_error)?;
    if !rest.is_empty() {
        return Err(Error::Certificate("trailing data after certificate".into()));
    }
    Ok(cert)
}

fn decode_name(name: &X509Name<'_>) -> CertificateName {
    let mut out = CertificateName::default();
    for atav in name.iter_attributes() {
        let oid = atav.attr_type().to_id_string();
        let value = atav_string(atav);
        let Some(value) = value else {
            continue;
        };
        match oid.as_str() {
            OID_CN => {
                if out.common_name.is_none() {
                    out.common_name = Some(value);
                }
            }
            "2.5.4.10" => {
                if out.organization.is_none() {
                    out.organization = Some(value);
                }
            }
            OID_OU => {
                if out.organizational_unit.is_none() {
                    out.organizational_unit = Some(value);
                }
            }
            OID_UID if out.user_id.is_none() => {
                out.user_id = Some(value);
            }
            _ => {}
        }
    }
    out
}

fn atav_string(atav: &AttributeTypeAndValue<'_>) -> Option<String> {
    if let Ok(value) = atav.as_str() {
        return Some(value.to_string());
    }
    let bytes = atav.as_slice();
    if bytes.len() >= 2
        && bytes.len().is_multiple_of(2)
        && atav.attr_value().tag() == x509_parser::asn1_rs::Tag::BmpString
    {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16(&units).ok();
    }
    None
}

impl Certificate {
    pub fn from_der(der: &[u8]) -> Result<Self> {
        if der.is_empty() {
            return Err(Error::Certificate("empty certificate".into()));
        }
        parse_cert_der(der)?;
        // Keep a second RFC 5280 parser as a strict structural check.
        x509_cert::Certificate::from_der(der)
            .map_err(|err| Error::Certificate(format!("invalid X.509 certificate: {err}")))?;
        Ok(Self { der: der.to_vec() })
    }

    pub fn from_pem(pem_input: &str) -> Result<Self> {
        let blocks = pem::parse_blocks(pem_input)?;
        let certs: Vec<_> = blocks
            .into_iter()
            .filter(|block| block.label == "CERTIFICATE")
            .collect();
        if certs.len() != 1 {
            return Err(Error::Pem(format!(
                "expected exactly one CERTIFICATE PEM block, found {}",
                certs.len()
            )));
        }
        Self::from_der(&certs[0].der)
    }

    pub fn parse_pem_chain(pem_input: &str) -> Result<Vec<Self>> {
        let blocks = pem::parse_blocks(pem_input)?;
        let mut certs = Vec::new();
        for block in blocks {
            if block.label == "CERTIFICATE" {
                certs.push(Self::from_der(&block.der)?);
            }
        }
        Ok(certs)
    }

    pub fn to_der(&self) -> &[u8] {
        &self.der
    }

    pub fn to_pem(&self) -> String {
        pem::encode_block("CERTIFICATE", &self.der)
    }

    pub fn fingerprint_sha256(&self) -> String {
        crypto::sha256_hex(&self.der)
    }

    fn parsed(&self) -> Result<X509Certificate<'_>> {
        parse_cert_der(&self.der)
    }

    pub fn serial(&self) -> String {
        match self.parsed() {
            Ok(cert) => crypto::hex_lower(cert.raw_serial()),
            Err(_) => String::new(),
        }
    }

    fn validity(&self) -> Result<(i64, i64)> {
        let cert = self.parsed()?;
        Ok((
            cert.validity().not_before.timestamp(),
            cert.validity().not_after.timestamp(),
        ))
    }

    pub fn not_before(&self) -> i64 {
        self.validity().map(|(start, _)| start).unwrap_or(0)
    }

    pub fn not_after(&self) -> i64 {
        self.validity().map(|(_, end)| end).unwrap_or(0)
    }

    pub fn subject(&self) -> CertificateName {
        match self.parsed() {
            Ok(cert) => decode_name(cert.subject()),
            Err(_) => CertificateName::default(),
        }
    }

    pub fn issuer(&self) -> CertificateName {
        match self.parsed() {
            Ok(cert) => decode_name(cert.issuer()),
            Err(_) => CertificateName::default(),
        }
    }

    pub fn subject_public_key_info(&self) -> &[u8] {
        match parse_x509_certificate(&self.der) {
            Ok((_, cert)) => cert.tbs_certificate.subject_pki.raw,
            Err(_) => &[],
        }
    }

    pub fn rsa_public_key(&self) -> Result<rsa::PublicKey> {
        let spki = self.subject_public_key_info();
        if spki.is_empty() {
            return Err(Error::Key("certificate has no public key".into()));
        }
        rsa::PublicKey::from_public_key_der(spki)
            .map_err(|err| Error::Key(format!("invalid RSA public key in certificate: {err}")))
    }

    pub fn matches_private_key(&self, key: &PrivateKey) -> bool {
        match self.rsa_public_key() {
            Ok(public) => public == key.rsa_private_key().to_public_key(),
            Err(_) => false,
        }
    }

    pub fn is_ca(&self) -> bool {
        let Ok(cert) = self.parsed() else {
            return false;
        };
        match cert.basic_constraints() {
            Ok(Some(ext)) => ext.value.ca,
            _ => false,
        }
    }

    pub fn verify_signed_by(&self, issuer: &Certificate) -> Result<()> {
        let cert = self.parsed()?;
        let ca = issuer.parsed()?;
        if cert.issuer().as_raw() != ca.subject().as_raw() {
            return Err(Error::Certificate(
                "certificate issuer does not match issuer subject".into(),
            ));
        }
        let alg_oid = cert.signature_algorithm.algorithm.to_id_string();
        let alg_arcs = ber::parse_oid_str(&alg_oid)?;
        let digest = DigestAlg::from_signature_oid(&alg_arcs).ok_or_else(|| {
            Error::Certificate(format!("unsupported signature algorithm {alg_oid}"))
        })?;
        if cert.signature_value.unused_bits != 0 {
            return Err(Error::Certificate("invalid signature BIT STRING".into()));
        }
        let tbs: &[u8] = cert.tbs_certificate.as_ref();
        let signature: &[u8] = cert.signature_value.data.as_ref();
        let public = issuer.rsa_public_key()?;
        digest.verify_rsa(&public, tbs, signature)
    }

    pub fn is_issued_by(&self, ca: &Certificate) -> bool {
        self.verify_signed_by(ca).is_ok()
    }

    fn valid_at(&self, now_unix: i64) -> Result<bool> {
        let (not_before, not_after) = self.validity()?;
        Ok(now_unix >= not_before && now_unix < not_after)
    }

    pub fn verify_chain(
        &self,
        intermediates: &[Certificate],
        roots: &[Certificate],
        now_unix: i64,
    ) -> Result<()> {
        if roots.is_empty() {
            return Err(Error::Certificate("no trust roots provided".into()));
        }
        let mut current = self.clone();
        let mut visited: Vec<Vec<u8>> = Vec::new();
        for _ in 0..12 {
            if visited.iter().any(|der| der.as_slice() == current.to_der()) {
                return Err(Error::Certificate("certificate chain loop detected".into()));
            }
            visited.push(current.to_der().to_vec());
            if !current.valid_at(now_unix)? {
                return Err(Error::Certificate(format!(
                    "certificate is not valid at time {now_unix}"
                )));
            }
            if roots.iter().any(|root| root == &current) {
                return Ok(());
            }
            let mut anchored = false;
            for root in roots {
                if root.valid_at(now_unix).unwrap_or(false)
                    && current.verify_signed_by(root).is_ok()
                {
                    anchored = true;
                    break;
                }
            }
            if anchored {
                return Ok(());
            }
            let mut next: Option<Certificate> = None;
            for intermediate in intermediates {
                if visited
                    .iter()
                    .any(|der| der.as_slice() == intermediate.to_der())
                {
                    continue;
                }
                if intermediate.valid_at(now_unix).unwrap_or(false)
                    && current.verify_signed_by(intermediate).is_ok()
                {
                    next = Some(intermediate.clone());
                    break;
                }
            }
            match next {
                Some(cert) => current = cert,
                None => {
                    return Err(Error::Certificate(
                        "unable to build certificate chain to trust root".into(),
                    ));
                }
            }
        }
        Err(Error::Certificate("certificate chain too long".into()))
    }

    pub(crate) fn issuer_raw_der(&self) -> Result<Vec<u8>> {
        Ok(self.parsed()?.issuer().as_raw().to_vec())
    }

    pub(crate) fn subject_raw_der(&self) -> Result<Vec<u8>> {
        Ok(self.parsed()?.subject().as_raw().to_vec())
    }

    pub(crate) fn serial_raw_content(&self) -> Result<Vec<u8>> {
        Ok(self.parsed()?.raw_serial().to_vec())
    }

    pub fn self_signed_ca(
        key: &PrivateKey,
        common_name: &str,
        not_before: i64,
        not_after: i64,
    ) -> Result<Certificate> {
        if not_before >= not_after {
            return Err(Error::Certificate(
                "not_before must be earlier than not_after".into(),
            ));
        }
        let name = single_rdn_name(OID_CN, common_name)?;
        let spki = key.public_key_spki_der()?;
        let serial = random_serial()?;
        let exts = vec![
            extension(
                OID_BASIC_CONSTRAINTS,
                true,
                &ber::sequence(&[ber::boolean(true)]),
            )?,
            extension(OID_KEY_USAGE, true, &key_usage_value(&[0, 5, 6]))?,
            subject_key_identifier_extension(&spki)?,
        ];
        let cert = build_certificate(
            &serial, &name, &name, &spki, not_before, not_after, &exts, key,
        )?;
        Certificate::from_der(&cert)
    }

    pub fn self_signed_with_uid(
        key: &PrivateKey,
        common_name: &str,
        user_id: &str,
        not_before: i64,
        not_after: i64,
    ) -> Result<Certificate> {
        if not_before >= not_after {
            return Err(Error::Certificate(
                "not_before must be earlier than not_after".into(),
            ));
        }
        let cn = ber::set_sorted(vec![ber::sequence(&[
            ber::oid_from_str("2.5.4.3")?,
            ber::utf8_string(common_name),
        ])]);
        let uid = ber::set_sorted(vec![ber::sequence(&[
            ber::oid_from_str("0.9.2342.19200300.100.1.1")?,
            ber::utf8_string(user_id),
        ])]);
        let name = ber::sequence(&[cn, uid]);
        let spki = key.public_key_spki_der()?;
        let serial = random_serial()?;
        let exts = vec![
            extension(OID_BASIC_CONSTRAINTS, true, &ber::sequence(&[]))?,
            extension(OID_KEY_USAGE, true, &key_usage_value(&[0, 2]))?,
            subject_key_identifier_extension(&spki)?,
        ];
        let cert = build_certificate(
            &serial, &name, &name, &spki, not_before, not_after, &exts, key,
        )?;
        Certificate::from_der(&cert)
    }

    pub fn sign_csr(
        csr_der: &[u8],
        ca_cert: &Certificate,
        ca_key: &PrivateKey,
        common_name: Option<&str>,
        organizational_unit: Option<&str>,
        not_before: i64,
        not_after: i64,
    ) -> Result<Certificate> {
        if not_before >= not_after {
            return Err(Error::Certificate(
                "not_before must be earlier than not_after".into(),
            ));
        }
        csr::validate_rsa_csr(csr_der, 2048)?;
        if !ca_cert.is_ca() {
            return Err(Error::Certificate("issuer certificate is not a CA".into()));
        }
        if !ca_cert.matches_private_key(ca_key) {
            return Err(Error::Key(
                "CA private key does not match CA certificate".into(),
            ));
        }
        let parts = csr::parse_csr(csr_der)?;
        let subject = rewrite_subject(parts.subject_raw, common_name, organizational_unit)?;
        let issuer = ca_cert.subject_raw_der()?;
        let serial = random_serial()?;
        let exts = vec![
            extension(OID_BASIC_CONSTRAINTS, true, &ber::sequence(&[]))?,
            extension(OID_KEY_USAGE, true, &key_usage_value(&[0, 2]))?,
            extension(
                OID_EXT_KEY_USAGE,
                false,
                &ber::sequence(&[ber::oid_from_str("1.3.6.1.5.5.7.3.2")?]),
            )?,
            subject_key_identifier_extension(parts.spki_raw)?,
        ];
        let cert = build_certificate(
            &serial,
            &issuer,
            &subject,
            parts.spki_raw,
            not_before,
            not_after,
            &exts,
            ca_key,
        )?;
        Certificate::from_der(&cert)
    }
}

fn single_rdn_name(oid: &str, value: &str) -> Result<Vec<u8>> {
    let attr = ber::sequence(&[ber::oid_from_str(oid)?, ber::utf8_string(value)]);
    let rdn = ber::set_sorted(vec![attr]);
    Ok(ber::sequence(&[rdn]))
}

fn random_serial() -> Result<Vec<u8>> {
    loop {
        let mut bytes = crate::key::random_bytes(16)?;
        bytes[0] &= 0x7f;
        let Some(start) = bytes.iter().position(|&byte| byte != 0) else {
            continue;
        };
        return Ok(ber::integer_from_content(&bytes[start..]));
    }
}

fn extension(oid: &str, critical: bool, value_der: &[u8]) -> Result<Vec<u8>> {
    let mut parts = vec![ber::oid_from_str(oid)?];
    if critical {
        parts.push(ber::boolean(true));
    }
    parts.push(ber::octet_string(value_der));
    Ok(ber::sequence(&parts))
}

fn key_usage_value(bits: &[u8]) -> Vec<u8> {
    let max_bit = bits.iter().copied().max().unwrap_or(0);
    let byte_len = usize::from(max_bit / 8) + 1;
    let mut data = vec![0u8; byte_len];
    for &bit in bits {
        let index = usize::from(bit / 8);
        let offset = 7 - (bit % 8);
        data[index] |= 1 << offset;
    }
    let unused = (byte_len * 8 - usize::from(max_bit) - 1) as u8;
    ber::bit_string(unused, &data)
}

fn subject_key_identifier_extension(spki_der: &[u8]) -> Result<Vec<u8>> {
    let spki = ber::parse_exact_tlv(spki_der)?;
    let fields = ber::parse_children(&spki)?;
    let bitstring = fields
        .get(1)
        .ok_or_else(|| Error::Certificate("missing subject public key".into()))?;
    let (unused, key_bytes) = ber::bit_string_content(bitstring)?;
    if unused != 0 {
        return Err(Error::Certificate(
            "invalid subject public key encoding".into(),
        ));
    }
    let hash = crypto::sha1(key_bytes);
    let inner = ber::octet_string(&hash);
    extension(OID_SUBJECT_KEY_IDENTIFIER, false, &inner)
}

fn encode_time(unix: i64) -> Result<Vec<u8>> {
    if unix < 0 {
        return Err(Error::Certificate("negative certificate time".into()));
    }
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    if !(0..=9999).contains(&year) {
        return Err(Error::Certificate("certificate year out of range".into()));
    }
    let hour = secs / 3600;
    let minute = (secs % 3600) / 60;
    let second = secs % 60;
    if (1950..=2049).contains(&year) {
        let text = format!(
            "{:02}{:02}{:02}{:02}{:02}{:02}Z",
            year % 100,
            month,
            day,
            hour,
            minute,
            second
        );
        Ok(ber::encode_tlv(
            ber::CLASS_UNIVERSAL,
            false,
            23,
            text.as_bytes(),
        ))
    } else {
        let text = format!(
            "{:04}{:02}{:02}{:02}{:02}{:02}Z",
            year, month, day, hour, minute, second
        );
        Ok(ber::encode_tlv(
            ber::CLASS_UNIVERSAL,
            false,
            24,
            text.as_bytes(),
        ))
    }
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = if m <= 2 { y + 1 } else { y };
    (year, m, d)
}

#[allow(clippy::too_many_arguments)]
fn build_certificate(
    serial_int: &[u8],
    issuer: &[u8],
    subject: &[u8],
    spki: &[u8],
    not_before: i64,
    not_after: i64,
    extensions: &[Vec<u8>],
    signer: &PrivateKey,
) -> Result<Vec<u8>> {
    let sig_alg = ber::sequence(&[ber::oid_from_str(OID_SHA256_WITH_RSA)?, ber::null()]);
    let validity = ber::sequence(&[encode_time(not_before)?, encode_time(not_after)?]);
    let extensions_der = ber::sequence(extensions);
    let version = ber::context_explicit(0, &ber::integer_u64(2));
    let tbs = ber::sequence(&[
        version,
        serial_int.to_vec(),
        sig_alg.clone(),
        issuer.to_vec(),
        validity,
        subject.to_vec(),
        spki.to_vec(),
        ber::context_explicit(3, &extensions_der),
    ]);
    let signature = signer.sign_pkcs1v15_sha256(&tbs)?;
    Ok(ber::sequence(&[
        tbs,
        sig_alg,
        ber::bit_string(0, &signature),
    ]))
}

struct ParsedAttr<'a> {
    raw: &'a [u8],
    oid: Vec<u64>,
    oid_tlv: &'a [u8],
    value_tlv: &'a [u8],
}

fn parse_attr<'a>(attr_tlv: &ber::Tlv<'a>) -> Result<ParsedAttr<'a>> {
    ber::expect_universal(attr_tlv, true, 16)?;
    let children = ber::parse_children(attr_tlv)?;
    if children.len() != 2 {
        return Err(Error::Certificate("invalid name attribute".into()));
    }
    let oid = ber::decode_oid(&children[0])?;
    Ok(ParsedAttr {
        raw: attr_tlv.raw,
        oid,
        oid_tlv: children[0].raw,
        value_tlv: children[1].raw,
    })
}

fn rewrite_subject(
    subject_raw: &[u8],
    common_name: Option<&str>,
    organizational_unit: Option<&str>,
) -> Result<Vec<u8>> {
    let name_tlv = ber::parse_exact_tlv(subject_raw)?;
    ber::expect_universal(&name_tlv, true, 16)?;
    let rdns = ber::parse_children(&name_tlv)?;
    let mut out_rdns = Vec::with_capacity(rdns.len() + 2);
    let mut cn_found = false;
    let mut ou_found = false;
    let cn_arcs = ber::parse_oid_str(OID_CN)?;
    let ou_arcs = ber::parse_oid_str(OID_OU)?;
    for rdn in &rdns {
        ber::expect_universal(rdn, true, 17)?;
        let attrs = ber::parse_children(rdn)?;
        let mut out_attrs = Vec::with_capacity(attrs.len());
        for attr_tlv in &attrs {
            let attr = parse_attr(attr_tlv)?;
            let mut rebuilt = attr.raw.to_vec();
            if attr.oid == cn_arcs {
                if let Some(value) = common_name {
                    cn_found = true;
                    let new_attr = ber::sequence(&[attr.oid_tlv.to_vec(), ber::utf8_string(value)]);
                    rebuilt = new_attr;
                }
            } else if attr.oid == ou_arcs {
                if let Some(value) = organizational_unit {
                    ou_found = true;
                    let new_attr = ber::sequence(&[attr.oid_tlv.to_vec(), ber::utf8_string(value)]);
                    rebuilt = new_attr;
                }
            } else {
                let _ = attr.value_tlv;
            }
            out_attrs.push(rebuilt);
        }
        out_rdns.push(ber::set_sorted(out_attrs));
    }
    if let Some(value) = common_name
        && !cn_found
    {
        let attr = ber::sequence(&[ber::oid_from_str(OID_CN)?, ber::utf8_string(value)]);
        out_rdns.push(ber::set_sorted(vec![attr]));
    }
    if let Some(value) = organizational_unit
        && !ou_found
    {
        let attr = ber::sequence(&[ber::oid_from_str(OID_OU)?, ber::utf8_string(value)]);
        out_rdns.push(ber::set_sorted(vec![attr]));
    }
    Ok(ber::sequence(&out_rdns))
}
