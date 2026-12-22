use std::sync::OnceLock;

use mttx_domain::{EntropyRng, SystemEntropy};
use rand::RngExt;

use crate::ber;
use crate::*;

fn test_rng() -> EntropyRng<'static> {
    EntropyRng::new(&SystemEntropy)
}

fn test_key() -> &'static PrivateKey {
    static KEY: OnceLock<PrivateKey> = OnceLock::new();
    KEY.get_or_init(|| PrivateKey::generate_rsa_2048(&mut test_rng()).expect("generate RSA key"))
}

const NOW: i64 = 1_700_000_000;
const NB: i64 = 1_699_999_000;
const NA: i64 = 1_800_000_000;

fn find_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

fn encode_indefinite(class: u8, number: u32, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    ber::tag_len(class, true, number, &mut out);
    out.push(0x80);
    out.extend_from_slice(content);
    out.extend_from_slice(&[0, 0]);
    out
}

fn to_ber_indefinite(der: &[u8]) -> Vec<u8> {
    let ci = ber::parse_exact_tlv(der).expect("parse ContentInfo");
    let ci_fields = ber::parse_children(&ci).expect("ContentInfo children");
    let explicit = ber::parse_children(&ci_fields[1]).expect("explicit children");
    let sd = &explicit[0];
    let sd_fields = ber::parse_children(sd).expect("SignedData children");
    let mut new_fields: Vec<Vec<u8>> = Vec::new();
    for (index, field) in sd_fields.iter().enumerate() {
        if index + 1 == sd_fields.len() && field.is_universal(17) {
            let mut si_content = Vec::new();
            for signer_info in ber::parse_children(field).expect("signerInfos children") {
                let si_fields = ber::parse_children(&signer_info).expect("signerInfo children");
                let mut content = Vec::new();
                for f in &si_fields {
                    if f.tag.class == ber::CLASS_CONTEXT && f.tag.number == 0 && f.tag.constructed {
                        let mut attrs_content = Vec::new();
                        for attr in ber::parse_children(f).expect("signedAttrs children") {
                            attrs_content.extend_from_slice(attr.raw);
                        }
                        content.extend_from_slice(&encode_indefinite(2, 0, &attrs_content));
                    } else {
                        content.extend_from_slice(f.raw);
                    }
                }
                si_content.extend_from_slice(&encode_indefinite(0, 16, &content));
            }
            new_fields.push(encode_indefinite(0, 17, &si_content));
        } else {
            new_fields.push(field.raw.to_vec());
        }
    }
    let mut sd_content = Vec::new();
    for field in new_fields {
        sd_content.extend_from_slice(&field);
    }
    let sd_ber = encode_indefinite(0, 16, &sd_content);
    let mut ci_content = Vec::new();
    ci_content.extend_from_slice(ci_fields[0].raw);
    ci_content.extend_from_slice(&encode_indefinite(2, 0, &sd_ber));
    encode_indefinite(0, 16, &ci_content)
}

#[test]
fn apple_embedded_certificates_parse_and_chain() {
    let root = Certificate::from_pem(APPLE_ROOT_CA).expect("parse Apple root");
    let aia = Certificate::from_pem(APPLE_APPLICATION_INTEGRATION_2_CERTIFICATION_AUTHORITY)
        .expect("parse AIA");
    let wwdr = Certificate::from_pem(APPLE_WORLDWIDE_DEVELOPER_RELATIONS_CERTIFICATION_AUTHORITY)
        .expect("parse WWDR");
    assert!(root.is_ca());
    assert!(aia.is_ca());
    assert!(wwdr.is_ca());
    assert_eq!(root.subject().common_name.as_deref(), Some("Apple Root CA"));
    root.verify_signed_by(&root)
        .expect("Apple root self-signature");
    assert!(aia.verify_signed_by(&root).is_ok());
    assert!(wwdr.verify_signed_by(&root).is_ok());
    assert!(root.verify_signed_by(&aia).is_err());
    aia.verify_chain(&[], std::slice::from_ref(&root), NOW)
        .expect("AIA chain");
    wwdr.verify_chain(&[], std::slice::from_ref(&root), NOW)
        .expect("WWDR chain");
    assert!(
        aia.verify_chain(&[], std::slice::from_ref(&root), 2_000_000_000)
            .is_err()
    );
    assert!(
        root.verify_chain(&[], std::slice::from_ref(&root), NOW)
            .is_ok()
    );
    assert!(aia.to_pem().contains("BEGIN CERTIFICATE"));
    assert_eq!(aia.fingerprint_sha256().len(), 64);
    let reencoded = Certificate::from_der(aia.to_der()).expect("reparse");
    assert_eq!(aia, reencoded);
    let parsed = Certificate::parse_pem_chain(&format!(
        "  \n{}\n\n{}\n",
        APPLE_APPLICATION_INTEGRATION_2_CERTIFICATION_AUTHORITY,
        APPLE_WORLDWIDE_DEVELOPER_RELATIONS_CERTIFICATION_AUTHORITY
    ))
    .expect("parse chain");
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0], aia);
    assert_eq!(parsed[1], wwdr);
}

#[test]
fn private_key_formats_and_signing() {
    let key = test_key();
    assert_eq!(format!("{key:?}"), "PrivateKey(<redacted>)");
    let pem = key.to_pkcs8_pem().expect("encode pkcs8 pem");
    let from_pem = PrivateKey::from_pkcs8_pem(&pem).expect("parse pkcs8 pem");
    let der = key.to_pkcs8_der().expect("encode pkcs8 der");
    let from_der = PrivateKey::from_pkcs8_der(&der).expect("parse pkcs8 der");
    let generic = PrivateKey::from_pem(&pem).expect("parse generic pem");
    assert_eq!(
        from_pem.public_key_spki_der().expect("spki"),
        from_der.public_key_spki_der().expect("spki")
    );
    assert_eq!(
        generic.public_key_spki_der().expect("spki"),
        key.public_key_spki_der().expect("spki")
    );

    use pkcs1::EncodeRsaPrivateKey;
    let pkcs1_pem = key
        .rsa_private_key()
        .to_pkcs1_pem(pkcs1::LineEnding::LF)
        .expect("encode pkcs1 pem");
    let from_pkcs1 = PrivateKey::from_pem(&pkcs1_pem).expect("parse pkcs1 pem");
    assert_eq!(
        from_pkcs1.public_key_spki_der().expect("spki"),
        key.public_key_spki_der().expect("spki")
    );

    let cert = Certificate::self_signed_ca(&mut test_rng(), key, "Test CA", NB, NA)
        .expect("self signed CA");
    let message = b"hello signing";
    let signature = key.sign_pkcs1v15_sha256(message).expect("sign");
    let pubkey = cert.rsa_public_key().expect("rsa pubkey");
    pubkey
        .pkcs1v15_verify::<sha2::Sha256>(message, &signature)
        .expect("verify signature");
    assert!(cert.matches_private_key(key));
    let apple_root = Certificate::from_pem(APPLE_ROOT_CA).expect("root");
    assert!(!apple_root.matches_private_key(key));
}

#[test]
fn csr_generation_validation_and_certificate_signing() {
    let key = test_key();
    let csr = generate_csr(key, Some("Example Org"), Some("Example OU")).expect("generate csr");
    validate_rsa_csr(&csr, 2048).expect("validate csr");
    assert!(validate_rsa_csr(&csr, 4096).is_err());
    assert_eq!(
        csr_public_key_spki(&csr).expect("spki"),
        key.public_key_spki_der().expect("spki")
    );
    let fingerprint = csr_public_key_sha256(&csr).expect("fingerprint");
    assert_eq!(fingerprint.len(), 64);
    assert!(
        fingerprint
            .chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );
    let mut tampered = csr.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0x01;
    assert!(validate_rsa_csr(&tampered, 2048).is_err());
    let oversized = vec![0u8; 16 * 1024 + 1];
    assert!(validate_rsa_csr(&oversized, 2048).is_err());

    let ca = Certificate::self_signed_ca(&mut test_rng(), key, "Test CA", NB, NA).expect("ca cert");
    assert!(ca.is_ca());
    assert!(ca.verify_signed_by(&ca).is_ok());
    let leaf = Certificate::sign_csr(
        &mut test_rng(),
        &csr,
        &ca,
        key,
        Some("Leaf CN"),
        Some("Leaf OU"),
        NB,
        NA,
    )
    .expect("sign csr");
    assert!(!leaf.is_ca());
    assert!(leaf.matches_private_key(key));
    let subject = leaf.subject();
    assert_eq!(subject.common_name.as_deref(), Some("Leaf CN"));
    assert_eq!(subject.organizational_unit.as_deref(), Some("Leaf OU"));
    assert_eq!(subject.organization.as_deref(), Some("Example Org"));
    leaf.verify_signed_by(&ca).expect("leaf issued by ca");
    leaf.verify_chain(&[], std::slice::from_ref(&ca), NOW)
        .expect("leaf chain");
    assert!(
        leaf.verify_chain(std::slice::from_ref(&ca), std::slice::from_ref(&ca), 0)
            .is_err()
    );
    let ca_leaf = Certificate::sign_csr(&mut test_rng(), &csr, &ca, key, None, None, NB, NA)
        .expect("sign csr without overrides");
    assert_eq!(ca_leaf.subject().common_name.as_deref(), None);
    assert_eq!(
        ca_leaf.subject().organizational_unit.as_deref(),
        Some("Example OU")
    );
}

#[test]
fn apple_push_csr_signing_and_plist() {
    let key = test_key();
    let csr = generate_csr(key, Some("Vendor Org"), Some("Vendor OU")).expect("csr");
    let vendor_cert = Certificate::self_signed_ca(&mut test_rng(), key, "Vendor Cert", NB, NA)
        .expect("vendor cert");
    let vendor_pem = vendor_cert.to_pem();
    let key_pem = key.to_pkcs8_pem().expect("key pem");
    let signature = sign_apple_push_csr(&csr, &vendor_pem, &key_pem).expect("sign csr");
    vendor_cert
        .rsa_public_key()
        .expect("pubkey")
        .pkcs1v15_verify::<sha2::Sha256>(&csr, &signature)
        .expect("verify push csr signature");

    let chain = apple_push_certificate_chain(&format!("\n{vendor_pem}\n\n")).expect("chain");
    assert!(!chain.contains("\n\n"));
    let certs = Certificate::parse_pem_chain(&chain).expect("parse chain");
    assert_eq!(certs.len(), 3);
    assert_eq!(certs[0], vendor_cert);
    assert_eq!(
        certs[1],
        Certificate::from_pem(APPLE_WORLDWIDE_DEVELOPER_RELATIONS_CERTIFICATION_AUTHORITY)
            .expect("wwdr")
    );
    assert_eq!(
        certs[2],
        Certificate::from_pem(APPLE_ROOT_CA).expect("root")
    );

    let plist_bytes = apple_push_csr_plist(&chain, &csr, &signature).expect("plist");
    let value =
        plist::Value::from_reader_xml(std::io::Cursor::new(&plist_bytes)).expect("parse plist");
    let dict = value.as_dictionary().expect("dict");
    assert_eq!(
        dict.get("PushCertCertificateChain")
            .and_then(|v| v.as_string()),
        Some(chain.as_str())
    );
    assert_eq!(
        dict.get("PushCertRequestCSR").and_then(|v| v.as_data()),
        Some(csr.as_slice())
    );
    assert_eq!(
        dict.get("PushCertSignature").and_then(|v| v.as_data()),
        Some(signature.as_slice())
    );
}

#[test]
fn cms_sign_parse_and_verify() {
    let key = test_key();
    let cert =
        Certificate::self_signed_ca(&mut test_rng(), key, "CMS Signer", NB, NA).expect("cert");
    let content = b"<plist><dict><key>Payload</key><string>Hello</string></dict></plist>";

    let inline = cms_sign_inline(content, &cert, key).expect("sign inline");
    assert_eq!(
        cms_signed_data_content(&inline).expect("content"),
        Some(content.to_vec())
    );
    let parsed = cms_parse_signed_data(&inline).expect("parse inline");
    assert_eq!(parsed.content.as_deref(), Some(content.as_ref()));
    assert_eq!(parsed.signer_certificate.as_ref(), Some(&cert));
    assert!(parsed.attributes.is_empty());
    assert_eq!(
        cms_verify_detached(&inline, content).expect("verify inline"),
        cert
    );
    assert!(cms_verify_detached(&inline, b"different").is_err());
    assert!(cms_signed_data_content(&inline[..inline.len() - 1]).is_err());

    let transaction_oid = ber::parse_oid_str("1.2.840.113733.1.9.7").expect("oid");
    let message_type_oid = ber::parse_oid_str("1.2.840.113733.1.9.2").expect("oid");
    let custom = vec![
        (
            transaction_oid.clone(),
            ber::printable_string_bytes("tx-1234"),
        ),
        (message_type_oid.clone(), ber::printable_string_bytes("19")),
    ];
    let with_attrs =
        cms_sign_with_attributes(content, &cert, key, &custom, true).expect("sign attrs");
    assert_eq!(
        cms_signed_data_content(&with_attrs).expect("content"),
        Some(content.to_vec())
    );
    let parsed = cms_parse_signed_data(&with_attrs).expect("parse attrs");
    assert_eq!(parsed.signer_certificate.as_ref(), Some(&cert));
    assert!(parsed.attributes.iter().any(|(oid, value)| {
        *oid == transaction_oid && value == &ber::printable_string_bytes("tx-1234")
    }));
    assert!(
        parsed
            .attributes
            .iter()
            .any(|(oid, _)| { *oid == ber::parse_oid_str("1.2.840.113549.1.9.4").expect("oid") })
    );
    assert_eq!(
        cms_verify_detached(&with_attrs, content).expect("verify attrs"),
        cert
    );
    assert!(cms_verify_detached(&with_attrs, b"wrong content").is_err());

    let detached =
        cms_sign_with_attributes(content, &cert, key, &custom, false).expect("sign detached");
    assert_eq!(
        cms_signed_data_content(&detached).expect("no content"),
        None
    );
    assert_eq!(
        cms_verify_detached(&detached, content).expect("verify detached attrs"),
        cert
    );
    let parsed = cms_parse_signed_data(&detached).expect("parse detached");
    assert_eq!(parsed.content, None);
    assert_eq!(parsed.signer_certificate.as_ref(), Some(&cert));
    let transaction = parsed
        .attributes
        .iter()
        .find(|(oid, _)| *oid == transaction_oid)
        .expect("transaction attr");
    let value_tlv = ber::parse_exact_tlv(&transaction.1).expect("attr value");
    assert_eq!(value_tlv.content, b"tx-1234");

    let ber_inline = to_ber_indefinite(&inline);
    assert_eq!(
        cms_signed_data_content(&ber_inline).expect("ber content"),
        Some(content.to_vec())
    );
    assert_eq!(
        cms_verify_detached(&ber_inline, content).expect("verify ber"),
        cert
    );
    let ber_attrs = to_ber_indefinite(&with_attrs);
    assert_eq!(
        cms_verify_detached(&ber_attrs, content).expect("verify ber attrs"),
        cert
    );

    let degenerate = cms_degenerate_certificates(std::slice::from_ref(&cert)).expect("degenerate");
    let parsed = cms_parse_signed_data(&degenerate).expect("parse degenerate");
    assert_eq!(parsed.content, None);
    assert_eq!(parsed.signer_certificate, None);
    assert!(parsed.attributes.is_empty());
    assert!(find_subslice(&degenerate, cert.to_der()));
}

#[test]
fn cms_enveloped_encrypt_decrypt() {
    let key = test_key();
    let cert =
        Certificate::self_signed_ca(&mut test_rng(), key, "Recipient", NB, NA).expect("cert");
    let message = b"secret CMS enveloped content for SCEP";
    let encrypted = cms_enveloped_encrypt(&mut test_rng(), message, &cert).expect("encrypt");
    let decrypted = cms_enveloped_decrypt(&encrypted, &cert, key).expect("decrypt");
    assert_eq!(decrypted, message);

    let aes_key: [u8; 16] = test_rng().random();
    let iv: [u8; 16] = test_rng().random();
    let deterministic =
        cms_enveloped_encrypt_with_key(&mut test_rng(), message, &cert, &aes_key, &iv)
            .expect("encrypt with key");
    let decrypted =
        cms_enveloped_decrypt(&deterministic, &cert, key).expect("decrypt deterministic");
    assert_eq!(decrypted, message);

    let empty = cms_enveloped_encrypt(&mut test_rng(), b"", &cert).expect("encrypt empty");
    assert_eq!(
        cms_enveloped_decrypt(&empty, &cert, key).expect("decrypt empty"),
        b""
    );

    let apple_root = Certificate::from_pem(APPLE_ROOT_CA).expect("root");
    assert!(cms_enveloped_decrypt(&encrypted, &apple_root, key).is_err());
    // Flip a ciphertext byte using the fixed key and IV so the resulting padding
    // is deterministic; a random key would only fail padding about 255 times in 256.
    let mut corrupted = deterministic;
    let last = corrupted.len() - 1;
    corrupted[last] ^= 0xff;
    assert!(cms_enveloped_decrypt(&corrupted, &cert, key).is_err());
}

#[test]
fn apns_validation_error_cases() {
    let key = test_key();
    let root = Certificate::from_pem(APPLE_ROOT_CA).expect("root");
    assert_eq!(
        parse_apns_certificate_pem(APPLE_ROOT_CA).expect("pem"),
        root.to_der()
    );
    assert!(validate_apns_certificate(root.to_der(), key, NOW).is_err());
    assert!(validate_apns_certificate(root.to_der(), key, 0).is_err());
    assert!(validate_apns_certificate(root.to_der(), key, 2_100_000_000).is_err());
    let local = Certificate::self_signed_ca(&mut test_rng(), key, "Local", NB, NA).expect("local");
    let err = validate_apns_certificate(local.to_der(), key, NOW).expect_err("must fail");
    assert!(err.to_string().contains("chain") || err.to_string().contains("APNs"));
    let aia = Certificate::from_pem(APPLE_APPLICATION_INTEGRATION_2_CERTIFICATION_AUTHORITY)
        .expect("aia");
    assert!(validate_apns_certificate(aia.to_der(), key, NOW).is_err());
}

#[test]
fn apple_device_signed_attributes_chain_to_the_iphone_device_ca() {
    let signed = include_bytes!("../testdata/apple-device-signed-attributes.der");
    let device_ca = Certificate::from_pem(APPLE_IPHONE_DEVICE_CA).expect("device CA");

    let verified = cms_verify_attached(signed).expect("verify attributes");

    let attributes: plist::Dictionary = plist::from_bytes(&verified.content).expect("plist");
    assert_eq!(
        attributes.get("UDID").and_then(plist::Value::as_string),
        Some("00008101-001938611EE9001E")
    );
    verified
        .signer
        .verify_chain_signatures(&verified.certificates, std::slice::from_ref(&device_ca))
        .expect("chains to the Apple iPhone Device CA");
    let other = Certificate::self_signed_ca(&mut test_rng(), test_key(), "Not Apple", NB, NA)
        .expect("cert");
    assert!(
        verified
            .signer
            .verify_chain_signatures(&verified.certificates, &[other])
            .is_err()
    );
}

#[test]
fn tampered_apple_device_attributes_are_rejected() {
    let mut signed = include_bytes!("../testdata/apple-device-signed-attributes.der").to_vec();
    let udid = b"00008101-001938611EE9001E";
    let at = signed
        .windows(udid.len())
        .position(|window| window == udid)
        .expect("UDID in content");
    signed[at] = b'1';

    assert!(cms_verify_attached(&signed).is_err());
}
