#![allow(clippy::unwrap_used)]
#![allow(clippy::disallowed_methods, reason = "tests may read the wall clock")]

use mttx_domain::{
    DeploymentVersion, Email, Identifier, SecretName, SecretRef, Sha256, SystemClock,
    SystemEntropy, TenantId, Timestamp,
};

const TENANT: &str = "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV";

#[test]
fn identifiers_are_canonicalised_to_uppercase() {
    // Identifiers are compared and looked up as strings, so a lowercase copy of
    // an id must not become a different tenant.
    let lower = TenantId::parse("tnt_01arz3ndektsv4rrffq69g5fav").unwrap();
    assert_eq!(lower, TenantId::parse(TENANT).unwrap());
    assert_eq!(lower.as_str(), TENANT);
}

#[test]
fn identifiers_reject_wrong_prefix_length_and_overflow() {
    assert!(TenantId::parse("TNT_01ARZ3NDEKTSV4RRFFQ69G5FAV").is_err());
    assert!(TenantId::parse("tnt_01ARZ3NDEKTSV4RRFFQ69G5FA").is_err());
    assert!(TenantId::parse("tnt_01ARZ3NDEKTSV4RRFFQ69G5FAVX").is_err());
    assert!(TenantId::parse("tnt_").is_err());
    // A ULID is 128 bits, so 26 base32 characters can overflow it.
    assert!(TenantId::parse("tnt_81ARZ3NDEKTSV4RRFFQ69G5FAV").is_err());
    // Crockford's ambiguous letters are not part of the alphabet.
    assert!(TenantId::parse("tnt_01ARZ3NDEKTSV4RRFFQ69G5FAU").is_err());
    // Multi-byte characters must not slip past the length check.
    assert!(TenantId::parse("tnt_01ARZ3NDEKTSV4RRFFQ69G5FÄ").is_err());
}

#[test]
fn generated_identifiers_round_trip() {
    let id = TenantId::generate(&SystemClock, &SystemEntropy);
    assert_eq!(TenantId::parse(id.as_str()).unwrap(), id);
}

#[test]
fn secret_names_enforce_charset_and_length() {
    let longest = format!("a{}", "b".repeat(62));
    assert!(SecretName::parse(&longest).is_ok());
    assert!(SecretName::parse(format!("{longest}b")).is_err());
    assert!(SecretName::parse("0-key_1").is_ok());

    for invalid in [
        "",
        "-leading",
        "_leading",
        "Upper",
        "has space",
        "dot.ted",
        "é",
        "slash/name",
        "at@",
    ] {
        assert!(
            SecretName::parse(invalid).is_err(),
            "{invalid:?} should be rejected"
        );
    }
}

#[test]
fn secret_refs_require_a_positive_version() {
    let reference = SecretRef::parse("apns-key@12").unwrap();
    assert_eq!(reference.name.as_str(), "apns-key");
    assert_eq!(reference.version.get(), 12);
    assert_eq!(reference.to_string(), "apns-key@12");

    for invalid in [
        "apns-key",
        "apns-key@",
        "apns-key@0",
        "apns-key@-1",
        "apns-key@1.0",
        "apns-key@4294967296",
        "@1",
        // The version is split at the last `@`, so the name may not contain one.
        "a@b@1",
    ] {
        assert!(
            SecretRef::parse(invalid).is_err(),
            "{invalid:?} should be rejected"
        );
    }
}

#[test]
fn deployment_versions_start_at_one() {
    assert!(DeploymentVersion::new(0).is_err());
    assert!("0".parse::<DeploymentVersion>().is_err());
    assert!("-1".parse::<DeploymentVersion>().is_err());
    assert_eq!("1".parse::<DeploymentVersion>().unwrap().get(), 1);
}

#[test]
fn emails_are_trimmed_and_ascii_case_folded() {
    let email = Email::parse("  Admin@Example.COM \n").unwrap();
    assert_eq!(email.as_str(), "admin@example.com");
    assert_eq!(email, Email::parse("admin@example.com").unwrap());

    for invalid in [
        "",
        "admin",
        "@example.com",
        "admin@",
        "a@b@example.com",
        "ad min@example.com",
        "admin@example.com\r\nBcc: victim@example.com",
    ] {
        assert!(
            Email::parse(invalid).is_err(),
            "{invalid:?} should be rejected"
        );
    }
}

#[test]
fn sha256_matches_known_digests_across_padding_boundaries() {
    let cases: [(&[u8], &str); 3] = [
        (
            b"",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ),
        (
            b"abc",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ),
        (
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(Sha256::from_bytes(input).as_hex(), expected);
    }

    // 55, 56 and 64 bytes straddle the length-padding boundary.
    let expected = [
        (
            55,
            "9f4390f8d30c2dd92ec9f095b65e2b9ae9b0a925a5258e241c9f1e910f734318",
        ),
        (
            56,
            "b35439a4ac6f0948b6d6f9e3c6af0f5f590ce20f1bde7090ef7970686ec6738a",
        ),
        (
            64,
            "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb",
        ),
        (
            1000,
            "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3",
        ),
    ];
    for (len, digest) in expected {
        assert_eq!(
            Sha256::from_bytes(&vec![b'a'; len]).as_hex(),
            digest,
            "{len} bytes"
        );
    }
}

#[test]
fn sha256_hex_must_be_lowercase_and_64_characters() {
    let digest = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
    assert!(Sha256::from_hex(digest).is_ok());
    assert!(Sha256::from_hex(digest.to_uppercase()).is_err());
    assert!(Sha256::from_hex(&digest[..63]).is_err());
    assert!(Sha256::from_hex(format!("{digest}0")).is_err());
    assert!(Sha256::from_hex(format!("{}g", &digest[..63])).is_err());
}

#[test]
fn timestamps_are_normalised_to_utc() {
    // The depots store timestamps as text and compare them as strings, so an
    // offset must not survive parsing.
    let offset = Timestamp::parse("2026-01-02T10:00:00+10:00").unwrap();
    let utc = Timestamp::parse("2026-01-02T00:00:00Z").unwrap();
    assert_eq!(offset.to_string(), "2026-01-02T00:00:00Z");
    assert_eq!(offset, utc);
    assert!(Timestamp::parse("2026-01-02 00:00:00").is_err());
    assert!(Timestamp::parse("2026-01-02T00:00:00").is_err());
}

#[test]
fn timestamp_arithmetic_saturates_instead_of_panicking() {
    let now = Timestamp::now();
    // A server or device can report an arbitrarily large lifetime.
    let far = now.add_seconds(i64::MAX);
    assert!(far > now);
    assert_eq!(now.add_days(i64::MAX), far);
    assert_eq!(now.add_minutes(i64::MAX), far);
    assert!(now.add_seconds(i64::MIN) < now);
    assert_eq!(far.to_string().parse::<Timestamp>().unwrap(), far);

    let epoch = Timestamp::UNIX_EPOCH;
    assert_eq!(epoch.add_days(1).unix_timestamp(), 86_400);
    assert_eq!(epoch.add_minutes(-1).unix_timestamp(), -60);
}

#[test]
fn every_ulid_makes_a_tenant_id_that_parses_back() {
    for value in [0, 1, u128::MAX / 3, u128::MAX - 1, u128::MAX] {
        let id = TenantId::from_ulid(ulid::Ulid::from(value));
        assert_eq!(TenantId::parse(id.as_str()).unwrap(), id);
    }
}
