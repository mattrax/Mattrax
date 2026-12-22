#![allow(
    clippy::unwrap_used,
    reason = "tests fail loudly when their setup is wrong"
)]

mod support;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_client::DpopKey;
use mttx_client::dpop;
use p256::ecdsa::{Signature, VerifyingKey, signature::Verifier as _};
use sha2::{Digest as _, Sha256};
use support::FixedEntropy;
use url::Url;

fn decode(part: &str) -> serde_json::Value {
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).unwrap()).unwrap()
}

#[test]
fn a_proof_verifies_under_its_key_and_binds_the_request() {
    for seed in 1..=32u8 {
        let key = DpopKey::generate(&FixedEntropy(seed)).unwrap();
        let url =
            Url::parse("https://mdm.example.com/api/v1/tenants?include_deleted=true#top").unwrap();
        let proof = dpop::proof(
            &key,
            &FixedEntropy(seed),
            1_700_000_123_456,
            "GET",
            &url,
            Some("secret-token"),
        )
        .unwrap();

        let parts: Vec<&str> = proof.split('.').collect();
        assert_eq!(parts.len(), 3);
        let header = decode(parts[0]);
        let payload = decode(parts[1]);
        assert_eq!(header["typ"], "dpop+jwt");
        assert_eq!(header["alg"], "ES256");
        assert_eq!(payload["htm"], "GET");
        assert_eq!(payload["htu"], "https://mdm.example.com/api/v1/tenants");
        assert_eq!(payload["iat"], 1_700_000_123);
        assert_eq!(
            payload["ath"],
            URL_SAFE_NO_PAD.encode(Sha256::digest(b"secret-token"))
        );

        let (x, y) = key.public_coordinates().unwrap();
        assert_eq!(header["jwk"]["x"], URL_SAFE_NO_PAD.encode(x));
        assert_eq!(header["jwk"]["y"], URL_SAFE_NO_PAD.encode(y));
        let mut sec1 = vec![0x04];
        sec1.extend_from_slice(&x);
        sec1.extend_from_slice(&y);
        let verifying = VerifyingKey::from_sec1_bytes(&sec1).unwrap();
        let signature = Signature::from_slice(&URL_SAFE_NO_PAD.decode(parts[2]).unwrap()).unwrap();
        verifying
            .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature)
            .unwrap();
    }
}

#[test]
fn a_stored_key_restores_the_same_identity() {
    for seed in 1..=32u8 {
        let key = DpopKey::generate(&FixedEntropy(seed)).unwrap();
        let restored = DpopKey::software_from_private(&key.encode_private()).unwrap();
        assert_eq!(key.thumbprint().unwrap(), restored.thumbprint().unwrap());
    }
}
