#![allow(
    clippy::unwrap_used,
    reason = "tests fail loudly when their setup is wrong"
)]

mod support;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mttx_client::dpop;
use mttx_client::{DpopKey, KeyProtection, KeyStore, StoredKey, create_key, create_key_with};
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

fn verify(key: &DpopKey, seed: u8) {
    let url = Url::parse("https://mdm.example.com/oauth/token").unwrap();
    let proof = dpop::proof(
        key,
        &FixedEntropy(seed),
        1_700_000_000_000,
        "POST",
        &url,
        None,
    )
    .unwrap();
    let parts: Vec<&str> = proof.split('.').collect();
    let header = decode(parts[0]);
    let mut sec1 = vec![0x04];
    sec1.extend_from_slice(
        &URL_SAFE_NO_PAD
            .decode(header["jwk"]["x"].as_str().unwrap())
            .unwrap(),
    );
    sec1.extend_from_slice(
        &URL_SAFE_NO_PAD
            .decode(header["jwk"]["y"].as_str().unwrap())
            .unwrap(),
    );
    let signature = Signature::from_slice(&URL_SAFE_NO_PAD.decode(parts[2]).unwrap()).unwrap();
    VerifyingKey::from_sec1_bytes(&sec1)
        .unwrap()
        .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature)
        .unwrap();
}

fn round_trip(key: &DpopKey) -> DpopKey {
    let stored = serde_json::to_value(StoredKey::from_key(key)).unwrap();
    assert_eq!(stored["protection"], key.protection().name());
    let stored: StoredKey = serde_json::from_value(stored).unwrap();
    assert_eq!(stored.protection(), key.protection());
    let restored = stored.load().unwrap();
    assert_eq!(key.thumbprint().unwrap(), restored.thumbprint().unwrap());
    restored
}

#[test]
fn a_stored_key_restores_the_same_identity() {
    for seed in 1..=32u8 {
        let key = DpopKey::generate(&FixedEntropy(seed)).unwrap();
        verify(&round_trip(&key), seed);
    }
}

#[test]
fn a_software_key_is_made_when_hardware_is_unavailable_or_not_asked_for() {
    for seed in 1..=8u8 {
        let fallback = create_key_with(KeyStore::Hardware, &FixedEntropy(seed), |_| {
            Err(mttx_hardware_key::Error::Unavailable(
                "no permission to use the TPM".to_owned(),
            ))
        })
        .unwrap();
        assert_eq!(fallback.key.protection(), KeyProtection::Software);
        assert_eq!(
            fallback.hardware_unavailable.as_deref(),
            Some("no permission to use the TPM")
        );
        verify(&fallback.key, seed);

        let software = create_key_with(KeyStore::Software, &FixedEntropy(seed), |_| {
            panic!("a software sign-in never asks the hardware")
        })
        .unwrap();
        assert_eq!(software.key.protection(), KeyProtection::Software);
        assert_eq!(software.hardware_unavailable, None);
    }
}

#[test]
fn hardware_keys_are_stored_by_reference() {
    for (json, protection) in [
        (
            r#"{"protection":"secure-enclave","reference":"AAEC"}"#,
            KeyProtection::SecureEnclave,
        ),
        (
            r#"{"protection":"tpm","reference":"AAEC"}"#,
            KeyProtection::Tpm,
        ),
    ] {
        let stored: StoredKey = serde_json::from_str(json).unwrap();
        assert_eq!(stored.protection(), protection);
        assert!(protection.hardware_backed());
        assert_eq!(serde_json::to_string(&stored).unwrap(), json);
    }
}

#[test]
#[ignore = "needs this machine's Secure Enclave or TPM"]
fn a_hardware_key_signs_proofs_and_reopens_from_its_reference() {
    let created = create_key(KeyStore::Hardware, &FixedEntropy(1)).unwrap();
    assert_eq!(created.hardware_unavailable, None);
    assert!(created.key.protection().hardware_backed());
    verify(&created.key, 1);
    let restored = round_trip(&created.key);
    verify(&restored, 2);
    StoredKey::from_key(&restored).delete().unwrap();
}
