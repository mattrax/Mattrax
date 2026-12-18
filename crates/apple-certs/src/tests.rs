use crate::*;
use der::Encode as _;
use std::sync::OnceLock;
fn test_key() -> &'static PrivateKey {
    static KEY: OnceLock<PrivateKey> = OnceLock::new();
    KEY.get_or_init(|| PrivateKey::generate_rsa_2048().expect("generate RSA key"))
}
const NOW: i64 = 1_700_000_000;
const NB: i64 = 1_699_999_000;
const NA: i64 = 1_800_000_000;
fn find_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    needle.is_empty()
        || haystack
            .windows(needle.len())
            .any(|window| window == needle)
}
#[derive(Clone, Copy)]
struct TestTlv<'a> {
    class: u8,
    constructed: bool,
    number: u32,
    content: &'a [u8],
    raw: &'a [u8],
}
impl TestTlv<'_> {
    fn is_universal(&self, number: u32) -> bool {
        self.class == 0 && self.number == number
    }
}
fn parse_test_tlv(input: &[u8]) -> (TestTlv<'_>, &[u8]) {
    let (&first, rest) = input.split_first().expect("tag");
    let class = first >> 6;
    let constructed = first & 0x20 != 0;
    let number = u32::from(first & 0x1f);
    let (&len_byte, after_len) = rest.split_first().expect("length");
    let (len, header_len, rest) = if len_byte < 0x80 {
        (usize::from(len_byte), 2, after_len)
    } else {
        let count = usize::from(len_byte & 0x7f);
        let len = after_len[..count]
            .iter()
            .fold(0usize, |len, &b| (len << 8) | usize::from(b));
        (len, 2 + count, &after_len[count..])
    };
    let (content, tail) = rest.split_at(len);
    (
        TestTlv {
            class,
            constructed,
            number,
            content,
            raw: &input[..header_len + len],
        },
        tail,
    )
}
fn parse_test_children(input: &[u8]) -> Vec<TestTlv<'_>> {
    let mut out = Vec::new();
    let mut rest = input;
    while !rest.is_empty() {
        let (tlv, next) = parse_test_tlv(rest);
        out.push(tlv);
        rest = next;
    }
    out
}
fn oid_arcs(text: &str) -> Vec<u64> {
    text.split('.')
        .map(|part| part.parse().expect("oid arc"))
        .collect()
}
fn printable_string_bytes(value: &str) -> Vec<u8> {
    der::asn1::Any::new(der::Tag::PrintableString, value.as_bytes())
        .and_then(|any| any.to_der())
        .expect("printable string")
}
fn encode_indefinite(class: u8, number: u32, content: &[u8]) -> Vec<u8> {
    let mut out = vec![(class << 6) | 0x20 | number as u8, 0x80];
    out.extend_from_slice(content);
    out.extend_from_slice(&[0, 0]);
    out
}
fn to_ber_indefinite(der: &[u8]) -> Vec<u8> {
    let ci = parse_test_tlv(der).0;
    let ci_fields = parse_test_children(ci.content);
    let explicit = parse_test_children(ci_fields[1].content);
    let sd_fields = parse_test_children(explicit[0].content);
    let mut new_fields: Vec<Vec<u8>> = Vec::new();
    for (index, field) in sd_fields.iter().enumerate() {
        if index + 1 != sd_fields.len() || !field.is_universal(17) {
            new_fields.push(field.raw.to_vec());
            continue;
        }
        let mut si_content = Vec::new();
        for signer_info in parse_test_children(field.content) {
            let mut content = Vec::new();
            for f in parse_test_children(signer_info.content) {
                if f.class == 2 && f.number == 0 && f.constructed {
                    let attrs_content: Vec<u8> = parse_test_children(f.content)
                        .iter()
                        .flat_map(|attr| attr.raw.iter().copied())
                        .collect();
                    content.extend_from_slice(&encode_indefinite(2, 0, &attrs_content));
                } else {
                    content.extend_from_slice(f.raw);
                }
            }
            si_content.extend_from_slice(&encode_indefinite(0, 16, &content));
        }
        new_fields.push(encode_indefinite(0, 17, &si_content));
    }
    let sd_ber = encode_indefinite(0, 16, &new_fields.concat());
    let ci_content = [ci_fields[0].raw, &encode_indefinite(2, 0, &sd_ber)].concat();
    encode_indefinite(0, 16, &ci_content)
}
#[rustfmt::skip]
#[test]
fn apple_embedded_certificates_parse_and_chain() {
    let root = Certificate::from_pem(APPLE_ROOT_CA).expect("parse Apple root"); let aia = Certificate::from_pem(APPLE_APPLICATION_INTEGRATION_2_CERTIFICATION_AUTHORITY).expect("parse AIA"); let wwdr = Certificate::from_pem(APPLE_WORLDWIDE_DEVELOPER_RELATIONS_CERTIFICATION_AUTHORITY).expect("parse WWDR"); assert!(root.is_ca() && aia.is_ca() && wwdr.is_ca()); assert_eq!(root.subject().common_name.as_deref(), Some("Apple Root CA")); root.verify_signed_by(&root).expect("Apple root self-signature"); assert!(aia.verify_signed_by(&root).is_ok() && wwdr.verify_signed_by(&root).is_ok()); assert!(root.verify_signed_by(&aia).is_err()); aia.verify_chain(&[], std::slice::from_ref(&root), NOW).expect("AIA chain"); wwdr.verify_chain(&[], std::slice::from_ref(&root), NOW).expect("WWDR chain"); assert!(aia.verify_chain(&[], std::slice::from_ref(&root), 2_000_000_000).is_err()); assert!(root.verify_chain(&[], std::slice::from_ref(&root), NOW).is_ok()); assert!(aia.to_pem().contains("BEGIN CERTIFICATE")); assert_eq!(aia.fingerprint_sha256().len(), 64); assert_eq!(Certificate::from_der(aia.to_der()).expect("reparse"), aia); let parsed = Certificate::parse_pem_chain(&format!( "  \n{}\n\n{}\n", APPLE_APPLICATION_INTEGRATION_2_CERTIFICATION_AUTHORITY, APPLE_WORLDWIDE_DEVELOPER_RELATIONS_CERTIFICATION_AUTHORITY )).expect("parse chain"); assert_eq!(parsed, vec![aia, wwdr]);
}
#[rustfmt::skip]
#[test]
fn private_key_formats_and_signing() {
    let key = test_key(); assert_eq!(format!("{key:?}"), "PrivateKey(<redacted>)"); let pem = key.to_pkcs8_pem().expect("encode pkcs8 pem"); let from_pem = PrivateKey::from_pkcs8_pem(&pem).expect("parse pkcs8 pem"); let from_der = PrivateKey::from_pkcs8_der(&key.to_pkcs8_der().expect("der")).expect("der"); let generic = PrivateKey::from_pem(&pem).expect("parse generic pem"); let spki = key.public_key_spki_der().expect("spki"); assert_eq!(from_pem.public_key_spki_der().expect("spki"), spki); assert_eq!(from_der.public_key_spki_der().expect("spki"), spki); assert_eq!(generic.public_key_spki_der().expect("spki"), spki); use pkcs1::EncodeRsaPrivateKey; let pkcs1_pem = key.rsa_private_key().to_pkcs1_pem(pkcs1::LineEnding::LF).expect("encode pkcs1 pem"); assert_eq!(PrivateKey::from_pem(&pkcs1_pem).expect("pkcs1").public_key_spki_der().expect("spki"), spki); let cert = Certificate::self_signed_ca(key, "Test CA", NB, NA).expect("self signed CA"); let message = b"hello signing"; let signature = key.sign_pkcs1v15_sha256(message).expect("sign"); cert.rsa_public_key().expect("rsa pubkey").pkcs1v15_verify::<sha2::Sha256>(message, &signature).expect("verify signature"); assert!(cert.matches_private_key(key)); assert!(!Certificate::from_pem(APPLE_ROOT_CA).expect("root").matches_private_key(key));
}
#[rustfmt::skip]
#[test]
fn csr_generation_validation_and_certificate_signing() {
    let key = test_key(); let csr = generate_csr(key, Some("Example Org"), Some("Example OU")).expect("generate csr"); validate_rsa_csr(&csr, 2048).expect("validate csr"); assert!(validate_rsa_csr(&csr, 4096).is_err()); assert_eq!(csr_public_key_spki(&csr).expect("spki"), key.public_key_spki_der().expect("spki")); let fingerprint = csr_public_key_sha256(&csr).expect("fingerprint"); assert_eq!(fingerprint.len(), 64); assert!(fingerprint.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())); let mut tampered = csr.clone(); let last = tampered.len() - 1; tampered[last] ^= 0x01; assert!(validate_rsa_csr(&tampered, 2048).is_err()); assert!(validate_rsa_csr(&vec![0u8; 16 * 1024 + 1], 2048).is_err()); let ca = Certificate::self_signed_ca(key, "Test CA", NB, NA).expect("ca cert"); assert!(ca.is_ca() && ca.verify_signed_by(&ca).is_ok()); let leaf = Certificate::sign_csr(&csr, &ca, key, Some("Leaf CN"), Some("Leaf OU"), NB, NA).expect("sign csr"); assert!(!leaf.is_ca() && leaf.matches_private_key(key)); let subject = leaf.subject(); assert_eq!(subject.common_name.as_deref(), Some("Leaf CN")); assert_eq!(subject.organizational_unit.as_deref(), Some("Leaf OU")); assert_eq!(subject.organization.as_deref(), Some("Example Org")); leaf.verify_signed_by(&ca).expect("leaf issued by ca"); leaf.verify_chain(&[], std::slice::from_ref(&ca), NOW).expect("leaf chain"); assert!(leaf.verify_chain(std::slice::from_ref(&ca), std::slice::from_ref(&ca), 0).is_err()); let ca_leaf = Certificate::sign_csr(&csr, &ca, key, None, None, NB, NA).expect("no overrides"); assert_eq!(ca_leaf.subject().common_name.as_deref(), None); assert_eq!(ca_leaf.subject().organizational_unit.as_deref(), Some("Example OU"));
}
#[rustfmt::skip]
#[test]
fn apple_push_csr_signing_and_plist() {
    let key = test_key(); let csr = generate_csr(key, Some("Vendor Org"), Some("Vendor OU")).expect("csr"); let vendor_cert = Certificate::self_signed_ca(key, "Vendor Cert", NB, NA).expect("vendor cert"); let vendor_pem = vendor_cert.to_pem(); let key_pem = key.to_pkcs8_pem().expect("key pem"); let signature = sign_apple_push_csr(&csr, &vendor_pem, &key_pem).expect("sign csr"); vendor_cert.rsa_public_key().expect("pubkey").pkcs1v15_verify::<sha2::Sha256>(&csr, &signature).expect("verify push csr signature"); let chain = apple_push_certificate_chain(&format!("\n{vendor_pem}\n\n")).expect("chain"); assert!(!chain.contains("\n\n")); let certs = Certificate::parse_pem_chain(&chain).expect("parse chain"); assert_eq!(certs.len(), 3); assert_eq!(certs[0], vendor_cert); assert_eq!(certs[1], Certificate::from_pem(APPLE_WORLDWIDE_DEVELOPER_RELATIONS_CERTIFICATION_AUTHORITY).expect("wwdr")); assert_eq!(certs[2], Certificate::from_pem(APPLE_ROOT_CA).expect("root")); let plist_bytes = apple_push_csr_plist(&chain, &csr, &signature).expect("plist"); let value = plist::Value::from_reader_xml(std::io::Cursor::new(&plist_bytes)).expect("plist"); let dict = value.as_dictionary().expect("dict"); assert_eq!(dict.get("PushCertCertificateChain").and_then(|v| v.as_string()), Some(chain.as_str())); assert_eq!(dict.get("PushCertRequestCSR").and_then(|v| v.as_data()), Some(csr.as_slice())); assert_eq!(dict.get("PushCertSignature").and_then(|v| v.as_data()), Some(signature.as_slice()));
}
#[rustfmt::skip]
#[test]
fn cms_sign_parse_and_verify() {
    let key = test_key(); let cert = Certificate::self_signed_ca(key, "CMS Signer", NB, NA).expect("cert"); let content = b"<plist><dict><key>Payload</key><string>Hello</string></dict></plist>"; let inline = cms_sign_inline(content, &cert, key).expect("sign inline"); assert_eq!(cms_signed_data_content(&inline).expect("content"), Some(content.to_vec())); let parsed = cms_parse_signed_data(&inline).expect("parse inline"); assert_eq!(parsed.content.as_deref(), Some(content.as_ref())); assert_eq!(parsed.signer_certificate.as_ref(), Some(&cert)); assert!(parsed.attributes.is_empty()); assert_eq!(cms_verify_detached(&inline, content).expect("verify inline"), cert); assert!(cms_verify_detached(&inline, b"different").is_err()); assert!(cms_signed_data_content(&inline[..inline.len() - 1]).is_err()); let transaction_oid = oid_arcs("1.2.840.113733.1.9.7").to_vec(); let message_type_oid = oid_arcs("1.2.840.113733.1.9.2").to_vec(); let custom = vec![(transaction_oid.clone(), printable_string_bytes("tx-1234")), (message_type_oid.clone(), printable_string_bytes("19"))]; let with_attrs = cms_sign_with_attributes(content, &cert, key, &custom, true).expect("attrs"); assert_eq!(cms_signed_data_content(&with_attrs).expect("content"), Some(content.to_vec())); let parsed = cms_parse_signed_data(&with_attrs).expect("parse attrs"); assert_eq!(parsed.signer_certificate.as_ref(), Some(&cert)); assert!(parsed.attributes.iter().any(|(oid, value)| *oid == transaction_oid && value == &printable_string_bytes("tx-1234"))); assert!(parsed.attributes.iter().any(|(oid, _)| *oid == oid_arcs("1.2.840.113549.1.9.4").to_vec())); assert_eq!(cms_verify_detached(&with_attrs, content).expect("verify attrs"), cert); assert!(cms_verify_detached(&with_attrs, b"wrong content").is_err()); let detached = cms_sign_with_attributes(content, &cert, key, &custom, false).expect("sign detached"); assert_eq!(cms_signed_data_content(&detached).expect("no content"), None); assert_eq!(cms_verify_detached(&detached, content).expect("verify detached"), cert); let parsed = cms_parse_signed_data(&detached).expect("parse detached"); assert_eq!(parsed.content, None); assert_eq!(parsed.signer_certificate.as_ref(), Some(&cert)); let transaction = parsed.attributes.iter().find(|(oid, _)| *oid == transaction_oid).expect("transaction attr"); let attr = parse_test_tlv(&transaction.1).0; assert_eq!(attr.content, b"tx-1234"); let ber_inline = to_ber_indefinite(&inline); assert_eq!(cms_signed_data_content(&ber_inline).expect("ber content"), Some(content.to_vec())); assert_eq!(cms_verify_detached(&ber_inline, content).expect("verify ber"), cert); let ber_attrs = to_ber_indefinite(&with_attrs); assert_eq!(cms_verify_detached(&ber_attrs, content).expect("verify ber attrs"), cert); let degenerate = cms_degenerate_certificates(std::slice::from_ref(&cert)).expect("degenerate"); let parsed = cms_parse_signed_data(&degenerate).expect("parse degenerate"); assert_eq!(parsed.content, None); assert_eq!(parsed.signer_certificate, None); assert!(parsed.attributes.is_empty()); assert!(find_subslice(&degenerate, cert.to_der()));
}
#[rustfmt::skip]
#[test]
fn cms_enveloped_encrypt_decrypt() {
    let key = test_key(); let cert = Certificate::self_signed_ca(key, "Recipient", NB, NA).expect("cert"); let message = b"secret CMS enveloped content for SCEP"; let encrypted = cms_enveloped_encrypt(message, &cert).expect("encrypt"); assert_eq!(cms_enveloped_decrypt(&encrypted, &cert, key).expect("decrypt"), message); let aes_key = [7u8; 16]; let iv = [9u8; 16]; let deterministic = cms_enveloped_encrypt_with_key(message, &cert, &aes_key, &iv).expect("encrypt with key"); assert_eq!(cms_enveloped_decrypt(&deterministic, &cert, key).expect("decrypt"), message); let empty = cms_enveloped_encrypt(b"", &cert).expect("encrypt empty"); assert_eq!(cms_enveloped_decrypt(&empty, &cert, key).expect("decrypt empty"), b""); let apple_root = Certificate::from_pem(APPLE_ROOT_CA).expect("root"); assert!(cms_enveloped_decrypt(&encrypted, &apple_root, key).is_err()); let mut corrupted = encrypted; let last = corrupted.len() - 1; corrupted[last] ^= 0xff; assert!(cms_enveloped_decrypt(&corrupted, &cert, key).is_err());
}
#[rustfmt::skip]
#[test]
fn apns_validation_error_cases() {
    let key = test_key(); let root = Certificate::from_pem(APPLE_ROOT_CA).expect("root"); assert_eq!(parse_apns_certificate_pem(APPLE_ROOT_CA).expect("pem"), root.to_der()); assert!(validate_apns_certificate(root.to_der(), key, NOW).is_err()); assert!(validate_apns_certificate(root.to_der(), key, 0).is_err()); assert!(validate_apns_certificate(root.to_der(), key, 2_100_000_000).is_err()); let local = Certificate::self_signed_ca(key, "Local", NB, NA).expect("local"); let err = validate_apns_certificate(local.to_der(), key, NOW).expect_err("must fail"); assert!(err.to_string().contains("chain") || err.to_string().contains("APNs")); let aia = Certificate::from_pem(APPLE_APPLICATION_INTEGRATION_2_CERTIFICATION_AUTHORITY).expect("aia"); assert!(validate_apns_certificate(aia.to_der(), key, NOW).is_err());
}
