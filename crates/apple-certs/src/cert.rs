use crate::crypto::{self, DigestAlg};
use crate::csr;
use crate::pem;
use crate::{Error, PrivateKey, Result};
use der::Decode as _;
use der::Encode as _;
use der::asn1::{Any, BitString, ObjectIdentifier, OctetString};
use der::{Sequence, Tag};
use spki::DecodePublicKey;
use std::fmt;
use x509_cert::AlgorithmIdentifier;
use x509_cert::Certificate as X509Certificate;
use x509_cert::SubjectPublicKeyInfo;
use x509_cert::Version;
use x509_cert::attr::AttributeTypeAndValue;
use x509_cert::ext::Extension;
use x509_cert::ext::pkix::name::DirectoryString;
use x509_cert::ext::pkix::{BasicConstraints, ExtendedKeyUsage};
use x509_cert::name::{Name, RdnSequence, RelativeDistinguishedName};
use x509_cert::serial_number::SerialNumber;
use x509_cert::time::{Time, Validity};

const OID_CN: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.5.4.3");
const OID_ORGANIZATION: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.5.4.10");
const OID_OU: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.5.4.11");
const OID_UID: ObjectIdentifier = ObjectIdentifier::new_unwrap("0.9.2342.19200300.100.1.1");
const OID_BASIC_CONSTRAINTS: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.5.29.19");
const OID_KEY_USAGE: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.5.29.15");
const OID_EXT_KEY_USAGE: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.5.29.37");
const OID_SKI: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.5.29.14");
const OID_SHA256_WITH_RSA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.11");
const OID_SERVER_AUTH: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.6.1.5.5.7.3.2");

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CertificateName {
    pub common_name: Option<String>,
    pub organization: Option<String>,
    pub organizational_unit: Option<String>,
    pub user_id: Option<String>,
}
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
fn cert_error(message: impl Into<String>) -> Error {
    Error::Certificate(message.into())
}
fn decode_name(name: &Name) -> CertificateName {
    let value = |oid| {
        name.by_oid::<DirectoryString>(oid)
            .ok()
            .flatten()
            .map(String::from)
    };
    CertificateName {
        common_name: value(OID_CN),
        organization: value(OID_ORGANIZATION),
        organizational_unit: value(OID_OU),
        user_id: value(OID_UID),
    }
}
impl Certificate {
    pub fn from_der(der: &[u8]) -> Result<Self> {
        if der.is_empty() {
            return Err(cert_error("empty certificate"));
        }
        X509Certificate::from_der(der)
            .map_err(|err| cert_error(format!("invalid X.509 certificate: {err}")))?;
        Ok(Self { der: der.to_vec() })
    }
    pub fn from_pem(pem_input: &str) -> Result<Self> {
        let certs: Vec<_> = pem::parse_blocks(pem_input)?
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
        pem::parse_blocks(pem_input)?
            .into_iter()
            .filter(|block| block.label == "CERTIFICATE")
            .map(|block| Self::from_der(&block.der))
            .collect()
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
    pub(crate) fn x509(&self) -> Result<X509Certificate> {
        X509Certificate::from_der(&self.der)
            .map_err(|err| cert_error(format!("invalid X.509 certificate: {err}")))
    }
    pub fn serial(&self) -> String {
        self.x509()
            .map(|cert| crypto::hex_lower(cert.tbs_certificate().serial_number().as_bytes()))
            .unwrap_or_default()
    }
    fn validity(&self) -> Result<(i64, i64)> {
        let cert = self.x509()?;
        let validity = cert.tbs_certificate().validity();
        let secs = |time: Time| time.to_unix_duration().as_secs() as i64;
        Ok((secs(validity.not_before), secs(validity.not_after)))
    }
    pub fn not_before(&self) -> i64 {
        self.validity().map(|(start, _)| start).unwrap_or(0)
    }
    pub fn not_after(&self) -> i64 {
        self.validity().map(|(_, end)| end).unwrap_or(0)
    }
    pub fn subject(&self) -> CertificateName {
        self.x509()
            .map(|cert| decode_name(cert.tbs_certificate().subject()))
            .unwrap_or_default()
    }
    pub fn issuer(&self) -> CertificateName {
        self.x509()
            .map(|cert| decode_name(cert.tbs_certificate().issuer()))
            .unwrap_or_default()
    }
    pub fn rsa_public_key(&self) -> Result<rsa::PublicKey> {
        let spki = self
            .x509()?
            .tbs_certificate()
            .subject_public_key_info()
            .to_der()
            .map_err(|err| Error::Key(format!("invalid public key: {err}")))?;
        rsa::PublicKey::from_public_key_der(&spki)
            .map_err(|err| Error::Key(format!("invalid RSA public key in certificate: {err}")))
    }
    pub fn matches_private_key(&self, key: &PrivateKey) -> bool {
        self.rsa_public_key()
            .is_ok_and(|public| public == key.rsa_private_key().to_public_key())
    }
    pub fn is_ca(&self) -> bool {
        self.x509().ok().is_some_and(|cert| {
            cert.tbs_certificate()
                .get_extension::<BasicConstraints>()
                .ok()
                .flatten()
                .is_some_and(|(_, ext)| ext.ca)
        })
    }
    pub fn verify_signed_by(&self, issuer: &Certificate) -> Result<()> {
        let cert = self.x509()?;
        let ca = issuer.x509()?;
        let tbs = cert.tbs_certificate();
        if tbs.issuer() != ca.tbs_certificate().subject() {
            return Err(cert_error(
                "certificate issuer does not match issuer subject",
            ));
        }
        let alg_oid = cert.signature_algorithm().oid;
        let arcs: Vec<u64> = alg_oid
            .to_string()
            .split('.')
            .filter_map(|p| p.parse().ok())
            .collect();
        let digest = DigestAlg::from_signature_oid(&arcs)
            .ok_or_else(|| cert_error(format!("unsupported signature algorithm {alg_oid}")))?;
        let signature = cert
            .signature()
            .as_bytes()
            .ok_or_else(|| cert_error("invalid signature BIT STRING"))?;
        let tbs_der = tbs.to_der()?;
        digest.verify_rsa(&issuer.rsa_public_key()?, &tbs_der, signature)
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
            return Err(cert_error("no trust roots provided"));
        }
        let mut current = self.clone();
        let mut visited: Vec<Vec<u8>> = Vec::new();
        for _ in 0..12 {
            if visited.iter().any(|der| der.as_slice() == current.to_der()) {
                return Err(cert_error("certificate chain loop detected"));
            }
            visited.push(current.to_der().to_vec());
            if !current.valid_at(now_unix)? {
                return Err(cert_error(format!(
                    "certificate is not valid at time {now_unix}"
                )));
            }
            if roots.contains(&current) {
                return Ok(());
            }
            let signed_by = |candidate: &Certificate| {
                candidate.valid_at(now_unix).unwrap_or(false)
                    && current.verify_signed_by(candidate).is_ok()
            };
            if roots.iter().any(signed_by) {
                return Ok(());
            }
            let Some(next) = intermediates.iter().find(|candidate| {
                !visited
                    .iter()
                    .any(|der| der.as_slice() == candidate.to_der())
                    && signed_by(candidate)
            }) else {
                return Err(cert_error(
                    "unable to build certificate chain to trust root",
                ));
            };
            current = next.clone();
        }
        Err(cert_error("certificate chain too long"))
    }
    pub fn self_signed_ca(
        key: &PrivateKey,
        common_name: &str,
        not_before: i64,
        not_after: i64,
    ) -> Result<Certificate> {
        let name = raw_name(vec![rdn(vec![utf8_attr(OID_CN, common_name)?])?])?;
        self_signed(key, name, true, &[0, 5, 6], not_before, not_after)
    }
    pub fn self_signed_with_uid(
        key: &PrivateKey,
        common_name: &str,
        user_id: &str,
        not_before: i64,
        not_after: i64,
    ) -> Result<Certificate> {
        let cn = rdn(vec![utf8_attr(OID_CN, common_name)?])?;
        let uid = rdn(vec![utf8_attr(OID_UID, user_id)?])?;
        let name = raw_name(vec![cn, uid])?;
        self_signed(key, name, false, &[0, 2], not_before, not_after)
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
        check_validity(not_before, not_after)?;
        csr::validate_rsa_csr(csr_der, 2048)?;
        if !ca_cert.is_ca() {
            return Err(cert_error("issuer certificate is not a CA"));
        }
        if !ca_cert.matches_private_key(ca_key) {
            return Err(Error::Key(
                "CA private key does not match CA certificate".into(),
            ));
        }
        let parts = csr::parse_csr(csr_der)?;
        let subject = rewrite_subject(&parts.subject_raw, common_name, organizational_unit)?;
        let issuer = ca_cert.x509()?.tbs_certificate().subject().clone();
        let exts = vec![
            basic_constraints_extension(false)?,
            key_usage_extension(&[0, 2])?,
            extension(
                OID_EXT_KEY_USAGE,
                false,
                &ExtendedKeyUsage(vec![OID_SERVER_AUTH]),
            )?,
            subject_key_identifier_extension(&parts.spki_raw)?,
        ];
        sign_certificate(
            issuer,
            subject,
            &parts.spki_raw,
            not_before,
            not_after,
            &exts,
            ca_key,
        )
    }
}
fn self_signed(
    key: &PrivateKey,
    name: Name,
    ca: bool,
    usage: &[u8],
    not_before: i64,
    not_after: i64,
) -> Result<Certificate> {
    check_validity(not_before, not_after)?;
    let spki = key.public_key_spki_der()?;
    let exts = vec![
        basic_constraints_extension(ca)?,
        key_usage_extension(usage)?,
        subject_key_identifier_extension(&spki)?,
    ];
    sign_certificate(name.clone(), name, &spki, not_before, not_after, &exts, key)
}
fn check_validity(not_before: i64, not_after: i64) -> Result<()> {
    if not_before >= not_after {
        return Err(cert_error("not_before must be earlier than not_after"));
    }
    Ok(())
}
fn cert_time(unix: i64) -> Result<Time> {
    if unix < 0 {
        return Err(cert_error("negative certificate time"));
    }
    let system = std::time::UNIX_EPOCH
        .checked_add(std::time::Duration::from_secs(unix as u64))
        .ok_or_else(|| cert_error("certificate year out of range"))?;
    Ok(Time::try_from(system).map_err(|_| cert_error("certificate year out of range"))?)
}
pub(crate) fn utf8_attr(oid: ObjectIdentifier, value: &str) -> Result<AttributeTypeAndValue> {
    let value = Any::new(Tag::Utf8String, value.as_bytes())
        .map_err(|err| cert_error(format!("invalid name value: {err}")))?;
    Ok(AttributeTypeAndValue { oid, value })
}
pub(crate) fn rdn(attrs: Vec<AttributeTypeAndValue>) -> Result<RelativeDistinguishedName> {
    Ok(RelativeDistinguishedName::try_from(attrs)?)
}
pub(crate) fn raw_name(rdns: Vec<RelativeDistinguishedName>) -> Result<Name> {
    let mut seq = RdnSequence::default();
    for rdn in rdns {
        seq.push(rdn);
    }
    let der = seq.to_der()?;
    Ok(Name::from_der(&der)?)
}
#[derive(Sequence)]
struct LocalTbs {
    #[asn1(context_specific = "0", default = "Default::default")]
    version: Version,
    serial_number: SerialNumber,
    signature: AlgorithmIdentifier,
    issuer: Name,
    validity: Validity,
    subject: Name,
    subject_public_key_info: SubjectPublicKeyInfo,
    #[asn1(context_specific = "1", tag_mode = "IMPLICIT", optional = "true")]
    issuer_unique_id: Option<BitString>,
    #[asn1(context_specific = "2", tag_mode = "IMPLICIT", optional = "true")]
    subject_unique_id: Option<BitString>,
    #[asn1(context_specific = "3", tag_mode = "EXPLICIT", optional = "true")]
    extensions: Option<Vec<Extension>>,
}
#[derive(Sequence)]
struct LocalCertificate {
    tbs_certificate: LocalTbs,
    signature_algorithm: AlgorithmIdentifier,
    signature: BitString,
}
fn sign_certificate(
    issuer: Name,
    subject: Name,
    spki: &[u8],
    not_before: i64,
    not_after: i64,
    extensions: &[Extension],
    signer: &PrivateKey,
) -> Result<Certificate> {
    let sig_alg = AlgorithmIdentifier {
        oid: OID_SHA256_WITH_RSA,
        parameters: Some(Any::null()),
    };
    let tbs = LocalTbs {
        version: Version::V3,
        serial_number: random_serial()?,
        signature: sig_alg.clone(),
        issuer,
        validity: Validity::new(cert_time(not_before)?, cert_time(not_after)?),
        subject,
        subject_public_key_info: SubjectPublicKeyInfo::from_der(spki)?,
        issuer_unique_id: None,
        subject_unique_id: None,
        extensions: Some(extensions.to_vec()),
    };
    let signature = signer.sign_pkcs1v15_sha256(&tbs.to_der()?)?;
    let cert = LocalCertificate {
        tbs_certificate: tbs,
        signature_algorithm: sig_alg,
        signature: BitString::from_bytes(&signature)?,
    };
    Certificate::from_der(&cert.to_der()?)
}
fn random_serial() -> Result<SerialNumber> {
    loop {
        let mut bytes = crate::key::random_array::<16>()?;
        bytes[0] &= 0x7f;
        let Some(start) = bytes.iter().position(|&byte| byte != 0) else {
            continue;
        };
        return Ok(SerialNumber::new(&bytes[start..])?);
    }
}
fn extension(oid: ObjectIdentifier, critical: bool, value: &impl der::Encode) -> Result<Extension> {
    Ok(Extension {
        extn_id: oid,
        critical,
        extn_value: OctetString::new(value.to_der()?)?,
    })
}
fn basic_constraints_extension(ca: bool) -> Result<Extension> {
    extension(
        OID_BASIC_CONSTRAINTS,
        true,
        &BasicConstraints {
            ca,
            path_len_constraint: None,
        },
    )
}
fn key_usage_extension(bits: &[u8]) -> Result<Extension> {
    let max_bit = bits.iter().copied().max().unwrap_or(0);
    let byte_len = usize::from(max_bit / 8) + 1;
    let mut data = vec![0u8; byte_len];
    for &bit in bits {
        data[usize::from(bit / 8)] |= 1 << (7 - (bit % 8));
    }
    let unused = (byte_len * 8 - usize::from(max_bit) - 1) as u8;
    extension(OID_KEY_USAGE, true, &BitString::new(unused, data)?)
}
fn subject_key_identifier_extension(spki_der: &[u8]) -> Result<Extension> {
    let spki = SubjectPublicKeyInfo::from_der(spki_der)?;
    if spki.subject_public_key.unused_bits() != 0 {
        return Err(cert_error("invalid subject public key encoding"));
    }
    let hash = crypto::sha1(spki.subject_public_key.raw_bytes());
    extension(OID_SKI, false, &OctetString::new(hash)?)
}
fn rewrite_subject(
    subject_raw: &[u8],
    common_name: Option<&str>,
    organizational_unit: Option<&str>,
) -> Result<Name> {
    let name = Name::from_der(subject_raw)?;
    let mut out = Vec::new();
    let mut cn_found = false;
    let mut ou_found = false;
    for name_rdn in name.iter_rdn() {
        let mut attrs = Vec::new();
        for attr in name_rdn.iter() {
            let replacement = if attr.oid == OID_CN {
                cn_found |= common_name.is_some();
                common_name
            } else if attr.oid == OID_OU {
                ou_found |= organizational_unit.is_some();
                organizational_unit
            } else {
                None
            };
            attrs.push(match replacement {
                Some(value) => utf8_attr(attr.oid, value)?,
                None => attr.clone(),
            });
        }
        out.push(rdn(attrs)?);
    }
    for (oid, value, found) in [
        (OID_CN, common_name, cn_found),
        (OID_OU, organizational_unit, ou_found),
    ] {
        if let Some(value) = value
            && !found
        {
            out.push(rdn(vec![utf8_attr(oid, value)?])?);
        }
    }
    raw_name(out)
}
