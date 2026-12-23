//! Interop vectors shared with the Worker's WebCrypto signature verifier.

#![allow(clippy::unwrap_used)]

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use mttx_domain::Entropy;
use mttx_services_sdk::SigningKey;
use mttx_services_sdk::signing::{body_sha256, canonical_request, verify_ml_dsa_65};
use serde::Deserialize;

struct FixedEntropy;

impl Entropy for FixedEntropy {
    fn fill_bytes(&self, dst: &mut [u8]) {
        dst.fill(9);
    }
}

#[derive(Deserialize)]
struct Fixture {
    public_key: String,
    private_key_seed: String,
    fingerprint: String,
    vectors: Vec<Vector>,
}

#[derive(Deserialize)]
struct Vector {
    method: String,
    target: String,
    timestamp: String,
    request_id: String,
    body: String,
    key_id: String,
    body_sha256: String,
    canonical: String,
    signature: String,
}

#[test]
fn fixture_vectors_canonical_sign_and_verify() {
    let fixture: Fixture =
        serde_json::from_str(include_str!("fixtures/request_signature.json")).unwrap();
    let public_key = STANDARD.decode(&fixture.public_key).unwrap();
    assert_eq!(public_key.len(), 1952);

    let seed = STANDARD.decode(&fixture.private_key_seed).unwrap();
    let key = SigningKey::from_seed(&seed).unwrap();
    assert_eq!(key.public_key_base64(), fixture.public_key);
    assert_eq!(key.fingerprint(), fixture.fingerprint);

    for vector in &fixture.vectors {
        assert_eq!(body_sha256(vector.body.as_bytes()), vector.body_sha256);
        let canonical = canonical_request(
            &vector.method,
            &vector.target,
            &vector.timestamp,
            &vector.request_id,
            &vector.body_sha256,
            &vector.key_id,
        );
        assert_eq!(canonical, vector.canonical);
        let signature = URL_SAFE_NO_PAD.decode(&vector.signature).unwrap();
        verify_ml_dsa_65(&public_key, vector.canonical.as_bytes(), &signature).unwrap();
        assert!(verify_ml_dsa_65(&public_key, b"different", &signature).is_err());
    }

    // Key generation, PKCS#8 export and a fresh sign/verify roundtrip use the same path as the server.
    let generated = SigningKey::generate(&FixedEntropy);
    let der = generated.to_pkcs8_der().unwrap();
    let loaded = SigningKey::from_pkcs8_der(&der).unwrap();
    assert_eq!(loaded.public_key_raw(), generated.public_key_raw());
    let message = b"MATTRAX-SERVICES-SIG-V1\nGET\n/services/api/v1/tenants/me";
    let signature = loaded.sign(message, &FixedEntropy).unwrap();
    verify_ml_dsa_65(&loaded.public_key_raw(), message, &signature).unwrap();
    assert!(verify_ml_dsa_65(&loaded.public_key_raw(), b"other", &signature).is_err());
}
