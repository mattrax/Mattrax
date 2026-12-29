//! Signatures on Apple configuration profiles.

use std::sync::OnceLock;

use apple_certs::{Certificate, CertificateName, cms_verify_attached};

const CMS_SIGNED_DATA_OID: &[u8] = &[
    0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x02,
];

const APPLE_ROOTS: [&[u8]; 3] = [
    include_bytes!("../roots/AppleIncRootCertificate.cer"),
    include_bytes!("../roots/AppleRootCA-G2.cer"),
    include_bytes!("../roots/AppleRootCA-G3.cer"),
];

/// The state of a profile's signature, shown like a browser's padlock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignatureStatus {
    Unsigned,
    /// Signed, the signature matches and the chain reaches a trusted root.
    Valid(Signer),
    /// The signature matches, but the chain doesn't reach a trusted root.
    Untrusted {
        signer: Signer,
        reason: String,
    },
    /// The signature matches, but a certificate had expired or wasn't yet valid.
    Expired(Signer),
    /// The signature doesn't match the content or can't be read.
    Invalid {
        reason: String,
    },
}

/// Who signed a profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signer {
    pub subject: String,
    pub issuer: String,
    /// Unix seconds.
    pub not_before: i64,
    /// Unix seconds.
    pub not_after: i64,
    pub fingerprint_sha256: String,
    /// Subjects from the signer up to the root, as far as the chain goes.
    pub chain: Vec<String>,
}

/// Verifies a CMS-signed profile against `roots` at `now` (Unix seconds).
/// Returns `Unsigned` when `bytes` isn't CMS signed data.
pub fn verify_signature(bytes: &[u8], roots: &[Certificate], now: i64) -> SignatureStatus {
    if !is_cms_signed_data(bytes) {
        return SignatureStatus::Unsigned;
    }
    let verified = match cms_verify_attached(bytes) {
        Ok(verified) => verified,
        Err(err) => {
            return SignatureStatus::Invalid {
                reason: err.to_string(),
            };
        }
    };
    let path = build_path(&verified.signer, &verified.certificates, roots, now);
    let signer = Signer {
        subject: display_name(&verified.signer.subject()),
        issuer: display_name(&verified.signer.issuer()),
        not_before: verified.signer.not_before(),
        not_after: verified.signer.not_after(),
        fingerprint_sha256: verified.signer.fingerprint_sha256(),
        chain: path
            .certs
            .iter()
            .map(|cert| display_name(&cert.subject()))
            .collect(),
    };
    if path.certs.iter().any(|cert| !valid_at(cert, now)) {
        return SignatureStatus::Expired(signer);
    }
    if !path.anchored {
        return SignatureStatus::Untrusted {
            signer,
            reason: "certificate chain doesn't reach a trusted root".into(),
        };
    }
    SignatureStatus::Valid(signer)
}

/// The roots profile signatures are checked against: the Mozilla roots that
/// browsers trust, plus Apple's roots.
pub fn trust_roots() -> &'static [Certificate] {
    static ROOTS: OnceLock<Vec<Certificate>> = OnceLock::new();
    ROOTS.get_or_init(|| {
        webpki_root_certs::TLS_SERVER_ROOT_CERTS
            .iter()
            .map(|der| der.as_ref())
            .chain(APPLE_ROOTS)
            .filter_map(|der| Certificate::from_der(der).ok())
            .collect()
    })
}

fn cms_content_info(bytes: &[u8]) -> Option<&[u8]> {
    let (&0x30, rest) = bytes.split_first()? else {
        return None;
    };
    let rest = match rest.split_first()? {
        (&0x80, after) => after,
        (&len, after) if len < 0x80 => after,
        (&len, after) => after.get(usize::from(len & 0x7f)..)?,
    };
    Some(rest)
}

fn is_cms_signed_data(bytes: &[u8]) -> bool {
    cms_content_info(bytes).is_some_and(|body| body.starts_with(CMS_SIGNED_DATA_OID))
}

struct Path {
    certs: Vec<Certificate>,
    anchored: bool,
}

fn build_path(
    signer: &Certificate,
    embedded: &[Certificate],
    roots: &[Certificate],
    now: i64,
) -> Path {
    let mut certs = vec![signer.clone()];
    loop {
        let current = certs.last().unwrap_or(signer).clone();
        let signed_by =
            |issuer: &&Certificate| *issuer == &current || current.verify_signed_by(issuer).is_ok();
        let anchor = roots
            .iter()
            .filter(signed_by)
            .find(|root| valid_at(root, now))
            .or_else(|| roots.iter().find(signed_by));
        if let Some(root) = anchor {
            if *root != current {
                certs.push(root.clone());
            }
            return Path {
                certs,
                anchored: true,
            };
        }
        let next = embedded.iter().find(|candidate| {
            !certs.contains(candidate)
                && candidate.is_ca()
                && current.verify_signed_by(candidate).is_ok()
        });
        match next {
            Some(next) => certs.push(next.clone()),
            None => {
                return Path {
                    certs,
                    anchored: false,
                };
            }
        }
    }
}

fn valid_at(cert: &Certificate, now: i64) -> bool {
    (cert.not_before()..cert.not_after()).contains(&now)
}

fn display_name(name: &CertificateName) -> String {
    if let Some(common_name) = &name.common_name {
        return common_name.clone();
    }
    [
        ("O", &name.organization),
        ("OU", &name.organizational_unit),
        ("UID", &name.user_id),
    ]
    .into_iter()
    .filter_map(|(label, value)| value.as_ref().map(|value| format!("{label}={value}")))
    .collect::<Vec<_>>()
    .join(", ")
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;

    use apple_certs::PrivateKey;
    use mttx_domain::{EntropyRng, SystemEntropy};

    use super::*;

    const NOW: i64 = 1_700_000_000;
    const NOT_BEFORE: i64 = 1_699_999_000;
    const NOT_AFTER: i64 = 1_800_000_000;
    const CONTENT: &[u8] =
        b"<plist><dict><key>PayloadType</key><string>Test</string></dict></plist>";

    struct Fixture {
        key: PrivateKey,
        root: Certificate,
        signer: Certificate,
    }

    fn rng() -> EntropyRng<'static> {
        EntropyRng::new(&SystemEntropy)
    }

    fn fixture() -> &'static Fixture {
        static FIXTURE: OnceLock<Fixture> = OnceLock::new();
        FIXTURE.get_or_init(|| {
            let key = PrivateKey::generate_rsa_2048(&mut rng()).expect("generate key");
            let root =
                Certificate::self_signed_ca(&mut rng(), &key, "Test Root", NOT_BEFORE, NOT_AFTER)
                    .expect("self-signed root");
            let csr = apple_certs::generate_csr(&key, Some("Test Org"), None).expect("csr");
            let signer = Certificate::sign_csr(
                &mut rng(),
                &csr,
                &root,
                &key,
                Some("Test Signer"),
                None,
                NOT_BEFORE,
                NOT_AFTER,
            )
            .expect("signer issued by root");
            Fixture { key, root, signer }
        })
    }

    fn signed_content() -> Vec<u8> {
        let fixture = fixture();
        apple_certs::cms_sign_inline(CONTENT, &fixture.signer, &fixture.key).expect("sign")
    }

    fn expect_signer(status: SignatureStatus) -> Signer {
        match status {
            SignatureStatus::Valid(signer)
            | SignatureStatus::Expired(signer)
            | SignatureStatus::Untrusted { signer, .. } => signer,
            other => panic!("expected a signer, got {other:?}"),
        }
    }

    #[test]
    fn signed_by_trusted_root_is_valid() {
        let fixture = fixture();
        let status = verify_signature(&signed_content(), std::slice::from_ref(&fixture.root), NOW);
        let SignatureStatus::Valid(signer) = status else {
            panic!("expected Valid, got {status:?}");
        };
        assert_eq!(signer.subject, "Test Signer");
        assert_eq!(signer.issuer, "Test Root");
        assert_eq!(signer.not_before, NOT_BEFORE);
        assert_eq!(signer.not_after, NOT_AFTER);
        assert_eq!(
            signer.fingerprint_sha256,
            fixture.signer.fingerprint_sha256()
        );
        assert_eq!(signer.chain, ["Test Signer", "Test Root"]);
    }

    #[test]
    fn signed_without_trusted_root_is_untrusted() {
        let status = verify_signature(&signed_content(), &[], NOW);
        let SignatureStatus::Untrusted { signer, reason } = status else {
            panic!("expected Untrusted, got {status:?}");
        };
        assert_eq!(signer.subject, "Test Signer");
        assert_eq!(signer.chain, ["Test Signer"]);
        assert!(!reason.is_empty());
    }

    #[test]
    fn signed_after_expiry_is_expired() {
        let fixture = fixture();
        let status = verify_signature(
            &signed_content(),
            std::slice::from_ref(&fixture.root),
            NOT_AFTER,
        );
        assert_eq!(expect_signer(status).subject, "Test Signer");
        let status = verify_signature(
            &signed_content(),
            std::slice::from_ref(&fixture.root),
            NOT_AFTER - 1,
        );
        assert!(matches!(status, SignatureStatus::Valid(_)));
    }

    #[test]
    fn tampered_content_is_invalid() {
        let fixture = fixture();
        let mut signed = signed_content();
        let at = signed
            .windows(CONTENT.len())
            .position(|window| window == CONTENT)
            .expect("content is inline");
        signed[at] ^= 0x01;
        let status = verify_signature(&signed, std::slice::from_ref(&fixture.root), NOW);
        assert!(
            matches!(status, SignatureStatus::Invalid { .. }),
            "{status:?}"
        );
    }

    #[test]
    fn plain_content_is_unsigned() {
        let fixture = fixture();
        assert_eq!(
            verify_signature(CONTENT, std::slice::from_ref(&fixture.root), NOW),
            SignatureStatus::Unsigned
        );
    }

    #[tear_pbt::test]
    fn bytes_not_starting_with_a_sequence_are_unsigned(bytes: Vec<u8>) {
        if bytes.first() == Some(&0x30) {
            return;
        }
        assert_eq!(
            verify_signature(&bytes, trust_roots(), NOW),
            SignatureStatus::Unsigned
        );
    }

    #[test]
    fn apple_roots_are_trusted() {
        assert!(
            trust_roots()
                .iter()
                .any(|root| root.subject().common_name.as_deref() == Some("Apple Root CA - G3"))
        );
    }
}
