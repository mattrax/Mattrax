use crate::ber;
use crate::crypto::{self, DigestAlg};
use crate::{Certificate, Error, PrivateKey, Result};
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use der::Decode as _;
use der::Encode as _;
use der::asn1::{Any, ObjectIdentifier, OctetString, SetOfVec};
use der::{Choice, Sequence};
use x509_cert::attr::Attribute;
use x509_cert::name::Name;
use x509_cert::serial_number::SerialNumber;
use x509_cert::{AlgorithmIdentifier, Certificate as X509Certificate};

const OID_ID_DATA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.1");
const OID_ID_SIGNED_DATA: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.2");
const OID_ID_ENVELOPED_DATA: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.3");
const OID_SIGNED_ATTR_CONTENT_TYPE: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.3");
const OID_SIGNED_ATTR_MESSAGE_DIGEST: ObjectIdentifier =
    ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.4");
const OID_RSA_ENCRYPTION: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.1");
const OID_SHA256: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.2.1");
const OID_AES128_CBC: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.1.2");
const OID_AES192_CBC: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.1.22");
const OID_AES256_CBC: ObjectIdentifier = ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.1.42");

fn cms(message: impl Into<String>) -> Error {
    Error::Cms(message.into())
}
fn alg_id(oid: ObjectIdentifier) -> AlgorithmIdentifier {
    AlgorithmIdentifier {
        oid,
        parameters: Some(Any::null()),
    }
}
fn arcs(oid: ObjectIdentifier) -> Vec<u64> {
    oid.to_string()
        .split('.')
        .filter_map(|part| part.parse().ok())
        .collect()
}
fn oid_from_arcs(arcs: &[u64]) -> Result<ObjectIdentifier> {
    let text = arcs
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(".");
    ObjectIdentifier::new(&text).map_err(|err| cms(format!("invalid OID: {err}")))
}
#[derive(Clone, Debug, Sequence, der::ValueOrd)]
struct IssuerAndSerialNumber {
    issuer: Name,
    serial_number: SerialNumber,
}
#[derive(Clone, Debug, Choice, der::ValueOrd)]
enum Identifier {
    IssuerAndSerial(IssuerAndSerialNumber),
    #[asn1(context_specific = "0", tag_mode = "IMPLICIT")]
    SubjectKeyIdentifier(OctetString),
}
#[derive(Clone, Debug, Sequence)]
struct EncapsulatedContentInfo {
    content_type: ObjectIdentifier,
    #[asn1(context_specific = "0", tag_mode = "EXPLICIT", optional = "true")]
    content: Option<OctetString>,
}
#[derive(Clone, Debug, Sequence, der::ValueOrd)]
struct SignerInfo {
    version: u32,
    sid: Identifier,
    digest_algorithm: AlgorithmIdentifier,
    #[asn1(context_specific = "0", tag_mode = "IMPLICIT", optional = "true")]
    signed_attrs: Option<SetOfVec<Attribute>>,
    signature_algorithm: AlgorithmIdentifier,
    signature: OctetString,
    #[asn1(context_specific = "1", tag_mode = "IMPLICIT", optional = "true")]
    unsigned_attrs: Option<SetOfVec<Attribute>>,
}
#[derive(Sequence)]
struct SignedData {
    version: u32,
    digest_algorithms: SetOfVec<AlgorithmIdentifier>,
    encap_content_info: EncapsulatedContentInfo,
    #[asn1(context_specific = "0", tag_mode = "IMPLICIT", optional = "true")]
    certificates: Option<SetOfVec<X509Certificate>>,
    #[asn1(context_specific = "1", tag_mode = "IMPLICIT", optional = "true")]
    crls: Option<OctetString>,
    signer_infos: SetOfVec<SignerInfo>,
}
#[derive(Sequence)]
struct SignedDataContentInfo {
    content_type: ObjectIdentifier,
    #[asn1(context_specific = "0", tag_mode = "EXPLICIT")]
    content: SignedData,
}
#[derive(Sequence)]
struct EnvelopedDataContentInfo {
    content_type: ObjectIdentifier,
    #[asn1(context_specific = "0", tag_mode = "EXPLICIT")]
    content: EnvelopedData,
}
#[derive(Clone, Debug, Sequence, der::ValueOrd)]
struct KeyTransRecipientInfo {
    version: u32,
    rid: Identifier,
    key_encryption_algorithm: AlgorithmIdentifier,
    encrypted_key: OctetString,
}
#[derive(Clone, Debug, Sequence)]
struct EncryptedContentInfo {
    content_type: ObjectIdentifier,
    content_encryption_algorithm: AlgorithmIdentifier,
    #[asn1(context_specific = "0", tag_mode = "IMPLICIT", optional = "true")]
    encrypted_content: Option<OctetString>,
}
#[derive(Sequence)]
struct EnvelopedData {
    version: u32,
    #[asn1(context_specific = "0", tag_mode = "IMPLICIT", optional = "true")]
    originator_info: Option<OctetString>,
    recipient_infos: SetOfVec<KeyTransRecipientInfo>,
    encrypted_content_info: EncryptedContentInfo,
    #[asn1(context_specific = "1", tag_mode = "IMPLICIT", optional = "true")]
    unprotected_attrs: Option<OctetString>,
}

fn build_attribute(oid: ObjectIdentifier, value_der: &[u8]) -> Result<Attribute> {
    let value = Any::from_der(value_der).map_err(|_| cms("attribute value is not a DER value"))?;
    let values = SetOfVec::try_from(vec![value])?;
    Ok(Attribute { oid, values })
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
    let encap = EncapsulatedContentInfo {
        content_type: OID_ID_DATA,
        content: inline_content
            .then(|| OctetString::new(content))
            .transpose()?,
    };
    let x509 = cert.x509()?;
    let sid = Identifier::IssuerAndSerial(IssuerAndSerialNumber {
        issuer: x509.tbs_certificate().issuer().clone(),
        serial_number: x509.tbs_certificate().serial_number().clone(),
    });
    let signed_attrs = match custom_attributes {
        None => None,
        Some(attributes) => {
            let mut attrs = vec![
                build_attribute(
                    OID_SIGNED_ATTR_CONTENT_TYPE,
                    &OID_ID_DATA.to_der().unwrap_or_default(),
                )?,
                build_attribute(
                    OID_SIGNED_ATTR_MESSAGE_DIGEST,
                    &OctetString::new(crypto::sha256(content))?.to_der()?,
                )?,
            ];
            for (oid, value) in attributes {
                attrs.push(build_attribute(oid_from_arcs(oid)?, value)?);
            }
            Some(SetOfVec::try_from(attrs)?)
        }
    };
    let signed_der = match &signed_attrs {
        Some(attrs) => Some(attrs.to_der()?),
        None => None,
    };
    let signature = key.sign_pkcs1v15_sha256(signed_der.as_deref().unwrap_or(content))?;
    let signer = SignerInfo {
        version: 1,
        sid,
        digest_algorithm: alg_id(OID_SHA256),
        signed_attrs,
        signature_algorithm: alg_id(OID_RSA_ENCRYPTION),
        signature: OctetString::new(signature)?,
        unsigned_attrs: None,
    };
    let signed_data = SignedData {
        version: 1,
        digest_algorithms: SetOfVec::try_from(vec![alg_id(OID_SHA256)])
            .expect("single digest algorithm fits"),
        encap_content_info: encap,
        certificates: Some(SetOfVec::try_from(vec![x509])?),
        crls: None,
        signer_infos: SetOfVec::try_from(vec![signer])?,
    };
    Ok(SignedDataContentInfo {
        content_type: OID_ID_SIGNED_DATA,
        content: signed_data,
    }
    .to_der()?)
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
struct ParsedSignedData {
    encap_content_type: ObjectIdentifier,
    content: Option<Vec<u8>>,
    certificates: Vec<Certificate>,
    signers: Vec<SignerInfo>,
}
fn parse_signed_data_der(der: &[u8]) -> Result<ParsedSignedData> {
    let normalized = ber::normalize_ber(der)?;
    let info = SignedDataContentInfo::from_der(&normalized)?;
    if info.content_type != OID_ID_SIGNED_DATA {
        return Err(cms(format!(
            "unexpected CMS contentType {}",
            info.content_type
        )));
    }
    let data = info.content;
    let certificates = data
        .certificates
        .unwrap_or_default()
        .iter()
        .map(|cert| {
            let der = cert.to_der()?;
            Certificate::from_der(&der)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(ParsedSignedData {
        encap_content_type: data.encap_content_info.content_type,
        content: data
            .encap_content_info
            .content
            .map(|content| content.as_bytes().to_vec()),
        certificates,
        signers: data.signer_infos.as_slice().to_vec(),
    })
}
fn normalize_int(bytes: &[u8]) -> &[u8] {
    let mut out = bytes;
    while out.len() > 1 && out[0] == 0 {
        out = &out[1..];
    }
    out
}
fn cert_matches_sid(cert: &Certificate, sid: &Identifier) -> bool {
    match sid {
        Identifier::IssuerAndSerial(id) => cert.x509().is_ok_and(|x509| {
            x509.tbs_certificate().issuer() == &id.issuer
                && normalize_int(x509.tbs_certificate().serial_number().as_bytes())
                    == normalize_int(id.serial_number.as_bytes())
        }),
        Identifier::SubjectKeyIdentifier(keyid) => cert.x509().ok().is_some_and(|x509| {
            x509.tbs_certificate()
                .extensions()
                .and_then(|exts| {
                    exts.iter()
                        .find(|ext| ext.extn_id == ObjectIdentifier::new_unwrap("2.5.29.14"))
                        .and_then(|ext| OctetString::from_der(ext.extn_value.as_bytes()).ok())
                })
                .is_some_and(|value| value.as_bytes() == keyid.as_bytes())
        }),
    }
}
fn check_signature_algorithm(alg: &AlgorithmIdentifier, digest: DigestAlg) -> Result<()> {
    let oids = arcs(alg.oid);
    if alg.oid == OID_RSA_ENCRYPTION {
        return Ok(());
    }
    match DigestAlg::from_signature_oid(&oids) {
        Some(implied) if implied == digest => Ok(()),
        Some(_) => Err(cms(
            "CMS signature algorithm digest does not match digestAlgorithm",
        )),
        None => Err(cms("unsupported CMS signature algorithm")),
    }
}
fn verify_signer(
    signer: &SignerInfo,
    cert: &Certificate,
    encap_content_type: ObjectIdentifier,
    content: &[u8],
) -> Result<()> {
    let digest = DigestAlg::from_digest_oid(&arcs(signer.digest_algorithm.oid))
        .ok_or_else(|| cms("unsupported CMS digestAlgorithm"))?;
    check_signature_algorithm(&signer.signature_algorithm, digest)?;
    let public = cert.rsa_public_key()?;
    let Some(signed_attrs) = &signer.signed_attrs else {
        return digest.verify_rsa(&public, content, signer.signature.as_bytes());
    };
    let attrs = signed_attrs.as_slice();
    let digest_attrs: Vec<_> = attrs
        .iter()
        .filter(|attr| attr.oid == OID_SIGNED_ATTR_MESSAGE_DIGEST)
        .collect();
    if digest_attrs.len() != 1 || digest_attrs[0].values.len() != 1 {
        return Err(cms(
            "signed attributes must contain exactly one messageDigest",
        ));
    }
    let md = OctetString::from_der(&digest_attrs[0].values.as_slice()[0].to_der()?)?;
    if md.as_bytes() != digest.digest(content) {
        return Err(cms("messageDigest does not match content"));
    }
    let content_type_attrs: Vec<_> = attrs
        .iter()
        .filter(|attr| attr.oid == OID_SIGNED_ATTR_CONTENT_TYPE)
        .collect();
    if content_type_attrs.len() > 1 {
        return Err(cms("duplicate content-type signed attribute"));
    }
    if let Some(attr) = content_type_attrs.first() {
        if attr.values.len() != 1 {
            return Err(cms("invalid content-type signed attribute"));
        }
        let value = &attr.values.as_slice()[0];
        let value_der = value.to_der()?;
        let ct_oid = ObjectIdentifier::from_der(&value_der)?;
        if ct_oid != encap_content_type {
            return Err(cms(
                "content-type signed attribute does not match eContentType",
            ));
        }
    }
    let signed_der = signed_attrs.to_der()?;
    digest.verify_rsa(&public, &signed_der, signer.signature.as_bytes())
}
pub fn cms_verify_detached(signature_der: &[u8], content: &[u8]) -> Result<Certificate> {
    let signed = parse_signed_data_der(signature_der)?;
    if signed.signers.is_empty() {
        return Err(cms("CMS SignedData has no signers"));
    }
    let mut last_error = None;
    for signer in &signed.signers {
        let Some(cert) = signed
            .certificates
            .iter()
            .find(|cert| cert_matches_sid(cert, &signer.sid))
        else {
            last_error = Some(cms("signer certificate not found in CMS data"));
            continue;
        };
        match verify_signer(signer, cert, signed.encap_content_type, content) {
            Ok(()) => return Ok(cert.clone()),
            Err(err) => last_error = Some(err),
        }
    }
    Err(last_error.unwrap_or_else(|| cms("no valid CMS signer")))
}
pub fn cms_signed_data_content(der: &[u8]) -> Result<Option<Vec<u8>>> {
    Ok(parse_signed_data_der(der)?.content)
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
        if let Some(signed_attrs) = &signer.signed_attrs {
            for attr in signed_attrs.as_slice() {
                for value in attr.values.as_slice() {
                    let der = value.to_der()?;
                    attributes.push((arcs(attr.oid), der));
                }
            }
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
        certificates: signed.certificates,
        attributes,
    })
}
pub fn cms_degenerate_certificates(certs: &[Certificate]) -> Result<Vec<u8>> {
    let mut certs_sorted = certs
        .iter()
        .map(|cert| cert.x509())
        .collect::<Result<Vec<_>>>()?;
    certs_sorted.sort_by(|a, b| {
        a.to_der()
            .unwrap_or_default()
            .cmp(&b.to_der().unwrap_or_default())
    });
    let signed_data = SignedData {
        version: 1,
        digest_algorithms: SetOfVec::new(),
        encap_content_info: EncapsulatedContentInfo {
            content_type: OID_ID_DATA,
            content: None,
        },
        certificates: Some(SetOfVec::try_from(certs_sorted)?),
        crls: None,
        signer_infos: SetOfVec::new(),
    };
    Ok(SignedDataContentInfo {
        content_type: OID_ID_SIGNED_DATA,
        content: signed_data,
    }
    .to_der()?)
}
pub fn cms_enveloped_encrypt(content: &[u8], recipient_cert: &Certificate) -> Result<Vec<u8>> {
    let key = crate::key::random_array::<16>()?;
    let iv = crate::key::random_array::<16>()?;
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
    let x509 = recipient_cert.x509()?;
    let ktri = KeyTransRecipientInfo {
        version: 0,
        rid: Identifier::IssuerAndSerial(IssuerAndSerialNumber {
            issuer: x509.tbs_certificate().issuer().clone(),
            serial_number: x509.tbs_certificate().serial_number().clone(),
        }),
        key_encryption_algorithm: alg_id(OID_RSA_ENCRYPTION),
        encrypted_key: OctetString::new(encrypted_key)?,
    };
    let enc_alg = AlgorithmIdentifier {
        oid: OID_AES128_CBC,
        parameters: Some(Any::from_der(&OctetString::new(iv.as_slice())?.to_der()?)?),
    };
    let enveloped = EnvelopedData {
        version: 0,
        originator_info: None,
        recipient_infos: SetOfVec::try_from(vec![ktri])?,
        encrypted_content_info: EncryptedContentInfo {
            content_type: OID_ID_DATA,
            content_encryption_algorithm: enc_alg,
            encrypted_content: Some(OctetString::new(ciphertext)?),
        },
        unprotected_attrs: None,
    };
    Ok(EnvelopedDataContentInfo {
        content_type: OID_ID_ENVELOPED_DATA,
        content: enveloped,
    }
    .to_der()?)
}
fn decrypt_cbc<C: cbc::cipher::BlockCipherDecrypt>(
    key: &[u8],
    iv: &[u8; 16],
    data: &[u8],
    name: &str,
) -> Result<Vec<u8>>
where
    cbc::Decryptor<C>: KeyIvInit + BlockModeDecrypt,
{
    let decryptor = cbc::Decryptor::<C>::new_from_slices(key, iv)
        .map_err(|_| Error::Crypto(format!("invalid {name} key or IV length")))?;
    decryptor
        .decrypt_padded_vec::<Pkcs7>(data)
        .map_err(|_| Error::Crypto(format!("{name}-CBC padding error")))
}
pub fn cms_enveloped_decrypt(der: &[u8], cert: &Certificate, key: &PrivateKey) -> Result<Vec<u8>> {
    if !cert.matches_private_key(key) {
        return Err(Error::Key(
            "private key does not match recipient certificate".into(),
        ));
    }
    let normalized = ber::normalize_ber(der)?;
    let info = EnvelopedDataContentInfo::from_der(&normalized)?;
    if info.content_type != OID_ID_ENVELOPED_DATA {
        return Err(cms(format!(
            "unexpected CMS contentType {}",
            info.content_type
        )));
    }
    let enveloped = info.content;
    let x509 = cert.x509()?;
    let mut matched = None;
    let mut first = None;
    for recipient in enveloped.recipient_infos.as_slice() {
        let is_match = match &recipient.rid {
            Identifier::IssuerAndSerial(id) => {
                x509.tbs_certificate().issuer() == &id.issuer
                    && normalize_int(x509.tbs_certificate().serial_number().as_bytes())
                        == normalize_int(id.serial_number.as_bytes())
            }
            Identifier::SubjectKeyIdentifier(_) => false,
        };
        let item = (
            recipient.key_encryption_algorithm.clone(),
            recipient.encrypted_key.as_bytes().to_vec(),
        );
        if is_match {
            matched = Some(item);
            break;
        }
        if first.is_none() {
            first = Some(item);
        }
    }
    let (key_alg, encrypted_key) = matched
        .or(first)
        .ok_or_else(|| cms("no KeyTransRecipientInfo found"))?;
    if key_alg.oid != OID_RSA_ENCRYPTION {
        return Err(cms("unsupported keyEncryptionAlgorithm"));
    }
    let key_bytes = key
        .rsa_private_key()
        .pkcs1v15_decrypt(&encrypted_key)
        .map_err(|err| Error::Crypto(format!("RSA key decryption failed: {err}")))?;
    let eci = enveloped.encrypted_content_info;
    if eci.content_type != OID_ID_DATA {
        return Err(cms("unsupported encrypted content type"));
    }
    let params = eci
        .content_encryption_algorithm
        .parameters
        .ok_or_else(|| cms("missing AES IV parameter"))?;
    let iv_value = OctetString::from_der(&params.to_der()?)?;
    let iv: [u8; 16] = iv_value
        .as_bytes()
        .try_into()
        .map_err(|_| cms("invalid AES IV length"))?;
    let ciphertext = eci
        .encrypted_content
        .ok_or_else(|| cms("missing encryptedContent"))?
        .as_bytes()
        .to_vec();
    let (expected_len, name) = match eci.content_encryption_algorithm.oid {
        oid if oid == OID_AES128_CBC => (16, "AES-128"),
        oid if oid == OID_AES192_CBC => (24, "AES-192"),
        oid if oid == OID_AES256_CBC => (32, "AES-256"),
        _ => return Err(cms("unsupported contentEncryptionAlgorithm")),
    };
    if key_bytes.len() != expected_len {
        return Err(cms("decrypted content encryption key has wrong length"));
    }
    match expected_len {
        16 => decrypt_cbc::<aes::Aes128>(&key_bytes, &iv, &ciphertext, name),
        24 => decrypt_cbc::<aes::Aes192>(&key_bytes, &iv, &ciphertext, name),
        _ => decrypt_cbc::<aes::Aes256>(&key_bytes, &iv, &ciphertext, name),
    }
}
fn aes128_encrypt(key: &[u8; 16], iv: &[u8; 16], data: &[u8]) -> Vec<u8> {
    let encryptor = cbc::Encryptor::<aes::Aes128>::new(key.into(), iv.into());
    encryptor.encrypt_padded_vec::<Pkcs7>(data)
}
