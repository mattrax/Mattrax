use std::fmt;

use der::asn1::ObjectIdentifier;
use der::{Decode as _, SliceReader};
use rand::CryptoRng;
use spki::DecodePublicKey;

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

const BASIC_CONSTRAINTS: ObjectIdentifier = ObjectIdentifier::new_unwrap(OID_BASIC_CONSTRAINTS);
const SUBJECT_KEY_IDENTIFIER: ObjectIdentifier =
    ObjectIdentifier::new_unwrap(OID_SUBJECT_KEY_IDENTIFIER);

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

/// A certificate decoded by `x509-cert`, plus the raw DER of the fields that
/// are compared or verified byte for byte.
struct ParsedCert<'a> {
    cert: x509_cert::Certificate,
    tbs: &'a [u8],
    serial: &'a [u8],
    issuer: &'a [u8],
    subject: &'a [u8],
    spki: &'a [u8],
    signature_algorithm: Vec<u64>,
    signature_unused_bits: u8,
    signature: &'a [u8],
}

fn parse_cert_der(der: &[u8]) -> Result<ParsedCert<'_>> {
    let tlv = ber::parse_exact_tlv(der)?;
    ber::expect_universal(&tlv, true, 16)?;
    let cert = x509_cert::Certificate::from_der(der).map_err(parsed_error)?;
    let [tbs, algorithm, signature]: [ber::Tlv<'_>; 3] = ber::parse_children(&tlv)?
        .try_into()
        .map_err(|_| Error::Certificate("invalid X.509 certificate structure".into()))?;
    let fields = ber::parse_children(&tbs)?;
    let first = usize::from(fields.first().is_some_and(|field| field.is_context(0)));
    let field = |index: usize| {
        fields
            .get(first + index)
            .ok_or_else(|| Error::Certificate("truncated TBSCertificate".into()))
    };
    let algorithm_oid = ber::parse_children(&algorithm)?
        .first()
        .ok_or_else(|| Error::Certificate("missing signature algorithm".into()))
        .and_then(ber::decode_oid)?;
    let (signature_unused_bits, signature) = ber::bit_string_content(&signature)?;
    Ok(ParsedCert {
        tbs: tbs.raw,
        serial: ber::integer_content(field(0)?)?,
        issuer: field(2)?.raw,
        subject: field(4)?.raw,
        spki: field(5)?.raw,
        signature_algorithm: algorithm_oid,
        signature_unused_bits,
        signature,
        cert,
    })
}

fn unix_seconds(time: x509_cert::time::Time) -> Result<i64> {
    i64::try_from(time.to_unix_duration().as_secs())
        .map_err(|_| Error::Certificate("certificate time out of range".into()))
}

/// Whether a basicConstraints value marks a CA. A `pathLenConstraint` of up
/// to `u32::MAX` is accepted, and anything after the SEQUENCE is ignored.
fn basic_constraints_ca(value: &[u8]) -> bool {
    let Ok(mut reader) = SliceReader::new(value) else {
        return false;
    };
    let Ok(items) = Vec::<der::Any>::decode(&mut reader) else {
        return false;
    };
    match items.as_slice() {
        [ca] => ca.decode_as::<bool>().unwrap_or(false),
        [ca, path_len] => {
            path_len.decode_as::<u32>().is_ok() && ca.decode_as::<bool>().unwrap_or(false)
        }
        _ => false,
    }
}

fn decode_name(raw: &[u8]) -> CertificateName {
    let mut out = CertificateName::default();
    let Ok(name) = ber::parse_exact_tlv(raw) else {
        return out;
    };
    let Ok(rdns) = ber::parse_children(&name) else {
        return out;
    };
    let atavs = rdns
        .iter()
        .filter_map(|rdn| ber::parse_children(rdn).ok())
        .flatten()
        .filter_map(|atav| parse_attr(&atav).ok());
    for atav in atavs {
        let oid = ber::oid_string(&atav.oid);
        let Some(value) = atav_string(atav.value_tlv) else {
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

/// Decode a name attribute value. NumericString, PrintableString, UTF8String
/// and IA5String must be UTF-8 and BMPString must be valid UTF-16; the tag
/// number alone selects the type.
fn atav_string(value: &[u8]) -> Option<String> {
    let value = ber::parse_exact_tlv(value).ok()?;
    let bytes = value.content;
    match value.tag.number {
        12 | 18 | 19 | 22 => std::str::from_utf8(bytes).ok().map(str::to_owned),
        30 if bytes.len() >= 2 && bytes.len().is_multiple_of(2) => {
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                .collect();
            String::from_utf16(&units).ok()
        }
        _ => None,
    }
}

impl Certificate {
    pub fn from_der(der: &[u8]) -> Result<Self> {
        if der.is_empty() {
            return Err(Error::Certificate("empty certificate".into()));
        }
        parse_cert_der(der)?;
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

    fn parsed(&self) -> Result<ParsedCert<'_>> {
        parse_cert_der(&self.der)
    }

    pub fn serial(&self) -> String {
        match self.parsed() {
            Ok(cert) => crypto::hex_lower(cert.serial),
            Err(_) => String::new(),
        }
    }

    fn validity(&self) -> Result<(i64, i64)> {
        let cert = self.parsed()?;
        let validity = cert.cert.tbs_certificate().validity();
        Ok((
            unix_seconds(validity.not_before)?,
            unix_seconds(validity.not_after)?,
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
            Ok(cert) => decode_name(cert.subject),
            Err(_) => CertificateName::default(),
        }
    }

    pub fn issuer(&self) -> CertificateName {
        match self.parsed() {
            Ok(cert) => decode_name(cert.issuer),
            Err(_) => CertificateName::default(),
        }
    }

    pub fn subject_public_key_info(&self) -> &[u8] {
        match parse_cert_der(&self.der) {
            Ok(cert) => cert.spki,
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
        let mut basic_constraints = cert
            .cert
            .tbs_certificate()
            .extensions()
            .into_iter()
            .flatten()
            .filter(|ext| ext.extn_id == BASIC_CONSTRAINTS);
        match (basic_constraints.next(), basic_constraints.next()) {
            (Some(ext), None) => basic_constraints_ca(ext.extn_value.as_bytes()),
            _ => false,
        }
    }

    /// The first subjectKeyIdentifier extension's key identifier.
    pub(crate) fn subject_key_identifier(&self) -> Option<Vec<u8>> {
        let cert = self.parsed().ok()?;
        let ext = cert
            .cert
            .tbs_certificate()
            .extensions()?
            .iter()
            .find(|ext| ext.extn_id == SUBJECT_KEY_IDENTIFIER)?;
        let tlv = ber::parse_exact_tlv(ext.extn_value.as_bytes()).ok()?;
        ber::octet_string_content(&tlv).ok()
    }

    pub fn verify_signed_by(&self, issuer: &Certificate) -> Result<()> {
        let cert = self.parsed()?;
        let ca = issuer.parsed()?;
        if cert.issuer != ca.subject {
            return Err(Error::Certificate(
                "certificate issuer does not match issuer subject".into(),
            ));
        }
        let digest = DigestAlg::from_signature_oid(&cert.signature_algorithm).ok_or_else(|| {
            Error::Certificate(format!(
                "unsupported signature algorithm {}",
                ber::oid_string(&cert.signature_algorithm)
            ))
        })?;
        if cert.signature_unused_bits != 0 {
            return Err(Error::Certificate("invalid signature BIT STRING".into()));
        }
        let public = issuer.rsa_public_key()?;
        digest.verify_rsa(&public, cert.tbs, cert.signature)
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

    /// Check that a path of signatures leads from this certificate through CA
    /// certificates in `intermediates` to one of `anchors`. Validity periods
    /// are ignored, for CAs that are expired but still in use. An anchor is
    /// trusted by its own key, never by a copy in `intermediates`.
    pub fn verify_chain_signatures(
        &self,
        intermediates: &[Certificate],
        anchors: &[Certificate],
    ) -> Result<()> {
        let mut current = self.clone();
        for _ in 0..=intermediates.len().min(8) {
            if anchors
                .iter()
                .any(|anchor| current.verify_signed_by(anchor).is_ok())
            {
                return Ok(());
            }
            let next = intermediates.iter().find(|candidate| {
                *candidate != &current
                    && candidate.is_ca()
                    && current.verify_signed_by(candidate).is_ok()
            });
            match next {
                Some(next) => current = next.clone(),
                None => {
                    return Err(Error::Certificate(
                        "certificate is not issued by a trusted CA".into(),
                    ));
                }
            }
        }
        Err(Error::Certificate("certificate chain too long".into()))
    }

    pub(crate) fn issuer_raw_der(&self) -> Result<Vec<u8>> {
        Ok(self.parsed()?.issuer.to_vec())
    }

    pub(crate) fn subject_raw_der(&self) -> Result<Vec<u8>> {
        Ok(self.parsed()?.subject.to_vec())
    }

    pub(crate) fn serial_raw_content(&self) -> Result<Vec<u8>> {
        Ok(self.parsed()?.serial.to_vec())
    }

    pub fn self_signed_ca(
        rng: &mut impl CryptoRng,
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
        let serial = random_serial(rng)?;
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
        rng: &mut impl CryptoRng,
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
        let serial = random_serial(rng)?;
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

    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the fields of an issued certificate"
    )]
    pub fn sign_csr(
        rng: &mut impl CryptoRng,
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
        let serial = random_serial(rng)?;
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

fn random_serial(rng: &mut impl CryptoRng) -> Result<Vec<u8>> {
    loop {
        let mut bytes = [0u8; 16];
        rng.fill_bytes(&mut bytes);
        if let Some(serial) = serial_from_bytes(bytes) {
            return Ok(serial);
        }
    }
}

/// A positive, minimal DER INTEGER from random bytes, or `None` when they're all zero.
fn serial_from_bytes(mut bytes: [u8; 16]) -> Option<Vec<u8>> {
    bytes[0] &= 0x7f;
    let start = bytes.iter().position(|&byte| byte != 0)?;
    let mut content = bytes[start..].to_vec();
    if content[0] & 0x80 != 0 {
        content.insert(0, 0);
    }
    Some(ber::integer_from_content(&content))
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

#[cfg(test)]
mod tests {
    use der::Decode as _;

    use super::{atav_string, basic_constraints_ca, serial_from_bytes};

    #[test]
    fn serials_are_positive_canonical_integers() {
        for first in 0..=255u8 {
            for second in 0..=255u8 {
                let mut bytes = [0xff; 16];
                bytes[0] = first;
                bytes[1] = second;
                if let Some(serial) = serial_from_bytes(bytes) {
                    der::asn1::UintRef::from_der(&serial).expect("a canonical positive INTEGER");
                }
            }
        }
        assert_eq!(serial_from_bytes([0; 16]), None);
    }

    #[test]
    fn name_attribute_strings() {
        assert_eq!(atav_string(b"\x0c\x02hi").as_deref(), Some("hi"));
        assert_eq!(atav_string(b"\x13\x02hi").as_deref(), Some("hi"));
        assert_eq!(atav_string(b"\x16\x02hi").as_deref(), Some("hi"));
        assert_eq!(atav_string(b"\x1e\x04\x00A\x00b").as_deref(), Some("Ab"));
        assert_eq!(atav_string(b"\x1e\x03\x00A\x00"), None);
        assert_eq!(atav_string(b"\x0c\x01\xff"), None);
        assert_eq!(atav_string(b"\x14\x02hi"), None);
    }

    #[test]
    fn basic_constraints_values() {
        assert!(!basic_constraints_ca(b"\x30\x00"));
        assert!(basic_constraints_ca(b"\x30\x03\x01\x01\xff"));
        assert!(!basic_constraints_ca(b"\x30\x03\x01\x01\x00"));
        assert!(!basic_constraints_ca(b"\x30\x03\x01\x01\x01"));
        assert!(!basic_constraints_ca(b"\x30\x03\x02\x01\x05"));
        assert!(basic_constraints_ca(
            b"\x30\x07\x01\x01\xff\x02\x02\x03\xe8"
        ));
        assert!(!basic_constraints_ca(b"\x30\x06\x01\x01\xff\x02\x01\xff"));
        assert!(basic_constraints_ca(b"\x30\x03\x01\x01\xff\x00"));
    }
}
