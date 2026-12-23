//! Hardware-held P-256 keys that sign DPoP proofs: the Secure Enclave on macOS
//! and TPM 2.0 on Windows and Linux.
//!
//! A key never leaves the hardware. What is stored is a reference that only
//! the same machine's hardware can use: the Secure Enclave's wrapped key on
//! macOS, the CNG key name on Windows, and the primary key template's unique
//! value on Linux. Signing never prompts.

use std::fmt;

use p256::ecdsa::Signature;

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;

#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;
#[cfg(windows)]
use windows as platform;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;

#[cfg(any(target_os = "linux", test))]
mod tpm;

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod unsupported;
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
use unsupported as platform;

/// The hardware that holds a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protection {
    SecureEnclave,
    Tpm,
}

impl Protection {
    pub fn name(self) -> &'static str {
        match self {
            Self::SecureEnclave => "secure-enclave",
            Self::Tpm => "tpm",
        }
    }
}

/// The hardware this platform would use, if it has any.
pub fn platform_protection() -> Option<Protection> {
    platform::PROTECTION
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The machine has no usable key hardware, or this process may not use it.
    Unavailable(String),
    /// The hardware refused an operation on a key.
    Failed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(message) | Self::Failed(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

/// A P-256 key held by hardware.
pub struct HardwareKey {
    key: platform::Key,
    protection: Protection,
    reference: Vec<u8>,
    public: [u8; 64],
}

impl fmt::Debug for HardwareKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HardwareKey")
            .field("protection", &self.protection)
            .finish_non_exhaustive()
    }
}

pub(crate) struct Created {
    pub key: platform::Key,
    pub reference: Vec<u8>,
    pub public: [u8; 64],
}

impl HardwareKey {
    /// A new key. `seed` is fresh randomness the platform may use to name it.
    pub fn create(seed: &[u8; 32]) -> Result<Self, Error> {
        let protection = platform::PROTECTION.ok_or_else(no_hardware)?;
        let created = platform::create(seed)?;
        Ok(Self {
            key: created.key,
            protection,
            reference: created.reference,
            public: created.public,
        })
    }

    /// Reopens the key `reference` names.
    pub fn open(protection: Protection, reference: &[u8]) -> Result<Self, Error> {
        if platform::PROTECTION != Some(protection) {
            return Err(Error::Unavailable(format!(
                "this key is held by a {} key store, which this machine doesn't have",
                protection.name()
            )));
        }
        let created = platform::open(reference)?;
        Ok(Self {
            key: created.key,
            protection,
            reference: created.reference,
            public: created.public,
        })
    }

    pub fn protection(&self) -> Protection {
        self.protection
    }

    /// What to store to reopen the key. Useless off this machine.
    pub fn reference(&self) -> &[u8] {
        &self.reference
    }

    /// The public key's affine coordinates, `x || y`.
    pub fn public_key(&self) -> &[u8; 64] {
        &self.public
    }

    /// The ECDSA signature `r || s` over a SHA-256 digest, with a low `s`.
    pub fn sign_digest(&self, digest: &[u8; 32]) -> Result<[u8; 64], Error> {
        self.key.sign(digest)
    }
}

/// Deletes the key `reference` names from hardware that keeps keys (a
/// Windows TPM). Elsewhere the reference is the key, and deleting it is enough.
pub fn delete(protection: Protection, reference: &[u8]) -> Result<(), Error> {
    if platform::PROTECTION != Some(protection) {
        return Ok(());
    }
    platform::delete(reference)
}

fn no_hardware() -> Error {
    Error::Unavailable("this platform has no supported key hardware".to_owned())
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(crate) fn signature_from_der(der: &[u8]) -> Result<[u8; 64], Error> {
    let signature = Signature::from_der(der).map_err(|error| {
        Error::Failed(format!("the hardware returned a bad signature: {error}"))
    })?;
    Ok(low_s(signature))
}

#[cfg_attr(not(any(windows, target_os = "linux", test)), allow(dead_code))]
pub(crate) fn signature_from_scalars(r: &[u8; 32], s: &[u8; 32]) -> Result<[u8; 64], Error> {
    let mut raw = [0u8; 64];
    raw[..32].copy_from_slice(r);
    raw[32..].copy_from_slice(s);
    let signature = Signature::from_slice(&raw).map_err(|error| {
        Error::Failed(format!("the hardware returned a bad signature: {error}"))
    })?;
    Ok(low_s(signature))
}

fn low_s(signature: Signature) -> [u8; 64] {
    let signature = signature.normalize_s();
    let mut raw = [0u8; 64];
    raw.copy_from_slice(&signature.to_bytes());
    raw
}

#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
pub(crate) fn left_pad(bytes: &[u8]) -> Result<[u8; 32], Error> {
    if bytes.len() > 32 {
        return Err(Error::Failed(
            "the hardware returned a value longer than 32 bytes".to_owned(),
        ));
    }
    let mut out = [0u8; 32];
    out[32 - bytes.len()..].copy_from_slice(bytes);
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "tests fail loudly")]

    use super::*;
    use p256::ecdsa::signature::hazmat::PrehashVerifier as _;
    use p256::ecdsa::{SigningKey, VerifyingKey};
    use sha2::{Digest as _, Sha256};

    fn verifying(public: &[u8; 64]) -> VerifyingKey {
        let mut sec1 = vec![0x04];
        sec1.extend_from_slice(public);
        VerifyingKey::from_sec1_bytes(&sec1).unwrap()
    }

    #[test]
    fn der_and_scalar_signatures_come_out_low_s_and_verify() {
        for seed in 1..=16u8 {
            let signing = SigningKey::from_slice(&[seed; 32]).unwrap();
            let point = signing.verifying_key().to_sec1_point(false);
            let mut public = [0u8; 64];
            public.copy_from_slice(&point.as_bytes()[1..]);
            let digest: [u8; 32] = Sha256::digest([seed]).into();
            let signature: Signature =
                p256::ecdsa::signature::hazmat::PrehashSigner::sign_prehash(&signing, &digest)
                    .unwrap();
            let (r, s) = signature.split_bytes();
            let high = Signature::from_scalars(r, -*signature.s()).unwrap();
            for candidate in [signature, high] {
                let from_der = signature_from_der(candidate.to_der().as_bytes()).unwrap();
                let (r, s) = candidate.split_bytes();
                let from_scalars = signature_from_scalars(&r.into(), &s.into()).unwrap();
                assert_eq!(from_der, from_scalars);
                let parsed = Signature::from_slice(&from_der).unwrap();
                assert!(parsed.normalize_s() == parsed);
                verifying(&public).verify_prehash(&digest, &parsed).unwrap();
            }
            let _ = (r, s);
        }
    }

    #[test]
    #[ignore = "needs this machine's key hardware"]
    fn hardware_key_signs_reopens_and_verifies() {
        let key = HardwareKey::create(&[7; 32]).unwrap();
        let digest: [u8; 32] = Sha256::digest(b"mattrax").into();
        let signature = Signature::from_slice(&key.sign_digest(&digest).unwrap()).unwrap();
        verifying(key.public_key())
            .verify_prehash(&digest, &signature)
            .unwrap();
        let reopened = HardwareKey::open(key.protection(), key.reference()).unwrap();
        assert_eq!(reopened.public_key(), key.public_key());
        let signature = Signature::from_slice(&reopened.sign_digest(&digest).unwrap()).unwrap();
        verifying(key.public_key())
            .verify_prehash(&digest, &signature)
            .unwrap();
        delete(key.protection(), key.reference()).unwrap();
    }
}
