//! Secret encryption, key derivation and bearer token helpers.

pub mod management_key;

use std::fmt;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit as HmacKeyInit, Mac};
use mttx_domain::{Entropy, EntropyRng, Envelope, SecretName, TenantId};
use rand::RngExt;
use sha2::{Digest, Sha256};

use crate::settings::Settings;

const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 24;

/// Everything that can go wrong with encryption or key loading.
#[derive(Debug)]
pub enum CryptoError {
    MissingKey,
    InvalidKey(String),
    Encrypt,
    Decrypt,
    WrongKey { expected: String, found: String },
    InvalidEnvelope(String),
}

impl fmt::Display for CryptoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingKey => write!(
                f,
                "MATTRAX_SECRET_KEY is not set; provide 32 random bytes encoded as base64"
            ),
            Self::InvalidKey(reason) => write!(f, "invalid MATTRAX_SECRET_KEY: {reason}"),
            Self::Encrypt => write!(f, "could not encrypt secret"),
            Self::Decrypt => write!(f, "could not decrypt secret"),
            Self::WrongKey { expected, found } => write!(
                f,
                "secret envelope was encrypted with key '{found}', but this server uses key '{expected}'"
            ),
            Self::InvalidEnvelope(reason) => write!(f, "invalid secret envelope: {reason}"),
        }
    }
}

impl std::error::Error for CryptoError {}

/// The server's secret-encryption key and derived-purpose keys.
#[derive(Clone)]
pub struct SecretCrypto {
    key: [u8; KEY_LEN],
    kid: String,
    entropy: Arc<dyn Entropy>,
}

impl SecretCrypto {
    /// Wrap a 32-byte key. Nonces come from `entropy`.
    pub fn new(key: [u8; KEY_LEN], entropy: Arc<dyn Entropy>) -> Self {
        let digest = Sha256::digest(key);
        let kid = hex::encode(&digest[..4]);
        Self { key, kid, entropy }
    }

    /// Load the key from the settings: base64 of 32 bytes.
    pub fn from_settings(
        settings: &Settings,
        entropy: Arc<dyn Entropy>,
    ) -> Result<Self, CryptoError> {
        let encoded = settings
            .secret_key
            .as_deref()
            .ok_or(CryptoError::MissingKey)?;
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|error| CryptoError::InvalidKey(error.to_string()))?;
        let key: [u8; KEY_LEN] = bytes.try_into().map_err(|bytes: Vec<u8>| {
            CryptoError::InvalidKey(format!("expected 32 bytes, got {}", bytes.len()))
        })?;
        Ok(Self::new(key, entropy))
    }

    pub fn kid(&self) -> &str {
        &self.kid
    }

    /// Derive a separate 32-byte key for another purpose with HKDF-SHA256.
    pub fn derive_key(&self, info: &[u8]) -> [u8; KEY_LEN] {
        let hkdf = Hkdf::<Sha256>::new(None, &self.key);
        let mut out = [0u8; KEY_LEN];
        let _ = hkdf.expand(info, &mut out);
        out
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new((&self.key).into())
    }

    /// An HMAC-SHA256 keyed with a key derived for `purpose`.
    fn mac(&self, purpose: &[u8]) -> Hmac<Sha256> {
        <Hmac<Sha256> as HmacKeyInit>::new_from_slice(&self.derive_key(purpose))
            .expect("HMAC accepts keys of any length")
    }

    /// Encrypt a secret for a tenant and name.
    pub fn encrypt(
        &self,
        tenant: &TenantId,
        name: &SecretName,
        plaintext: &str,
    ) -> Result<Envelope, CryptoError> {
        let nonce = random_nonce(&*self.entropy);
        let aad = format!("{tenant}\0{name}");
        let ciphertext = self
            .cipher()
            .encrypt(
                &nonce,
                Payload {
                    msg: plaintext.as_bytes(),
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| CryptoError::Encrypt)?;

        Ok(Envelope {
            v: 1,
            kid: self.kid.clone(),
            nonce: STANDARD.encode(nonce),
            ciphertext: STANDARD.encode(ciphertext),
        })
    }

    /// Decrypt a secret for a tenant and name.
    pub fn decrypt(
        &self,
        tenant: &TenantId,
        name: &SecretName,
        envelope: &Envelope,
    ) -> Result<String, CryptoError> {
        if envelope.v != 1 {
            return Err(CryptoError::InvalidEnvelope(format!(
                "unsupported version {}",
                envelope.v
            )));
        }
        if envelope.kid != self.kid {
            return Err(CryptoError::WrongKey {
                expected: self.kid.clone(),
                found: envelope.kid.clone(),
            });
        }
        let nonce = STANDARD
            .decode(&envelope.nonce)
            .map_err(|error| CryptoError::InvalidEnvelope(error.to_string()))?;
        let nonce = XNonce::try_from(nonce.as_slice())
            .map_err(|_| CryptoError::InvalidEnvelope("nonce has the wrong length".to_owned()))?;
        let ciphertext = STANDARD
            .decode(&envelope.ciphertext)
            .map_err(|error| CryptoError::InvalidEnvelope(error.to_string()))?;
        let aad = format!("{tenant}\0{name}");
        let plaintext = self
            .cipher()
            .decrypt(
                &nonce,
                Payload {
                    msg: &ciphertext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| CryptoError::Decrypt)?;
        String::from_utf8(plaintext)
            .map_err(|_| CryptoError::InvalidEnvelope("secret is not UTF-8".to_owned()))
    }

    /// Encrypt arbitrary bytes under a purpose string (used for PKI private keys).
    pub fn encrypt_bytes(&self, purpose: &str, plaintext: &[u8]) -> Result<String, CryptoError> {
        let nonce = random_nonce(&*self.entropy);
        let ciphertext = self
            .cipher()
            .encrypt(
                &nonce,
                Payload {
                    msg: plaintext,
                    aad: purpose.as_bytes(),
                },
            )
            .map_err(|_| CryptoError::Encrypt)?;
        let mut out = Vec::with_capacity(NONCE_LEN + ciphertext.len());
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&ciphertext);
        Ok(STANDARD.encode(out))
    }

    /// Decrypt bytes produced by [`Self::encrypt_bytes`].
    pub fn decrypt_bytes(&self, purpose: &str, encoded: &str) -> Result<Vec<u8>, CryptoError> {
        let raw = STANDARD
            .decode(encoded)
            .map_err(|error| CryptoError::InvalidEnvelope(error.to_string()))?;
        if raw.len() <= NONCE_LEN {
            return Err(CryptoError::InvalidEnvelope(
                "ciphertext is too short".to_owned(),
            ));
        }
        let (nonce, ciphertext) = raw.split_at(NONCE_LEN);
        let nonce = XNonce::try_from(nonce)
            .map_err(|_| CryptoError::InvalidEnvelope("nonce has the wrong length".to_owned()))?;
        self.cipher()
            .decrypt(
                &nonce,
                Payload {
                    msg: ciphertext,
                    aad: purpose.as_bytes(),
                },
            )
            .map_err(|_| CryptoError::Decrypt)
    }

    /// Encrypt a UTF-8 string with [`Self::encrypt_bytes`].
    pub fn encrypt_string(&self, purpose: &str, plaintext: &str) -> Result<String, CryptoError> {
        self.encrypt_bytes(purpose, plaintext.as_bytes())
    }

    /// Decrypt a UTF-8 string produced by [`Self::encrypt_string`].
    pub fn decrypt_string(&self, purpose: &str, encoded: &str) -> Result<String, CryptoError> {
        String::from_utf8(self.decrypt_bytes(purpose, encoded)?)
            .map_err(|_| CryptoError::InvalidEnvelope("secret is not UTF-8".to_owned()))
    }

    /// Encode bytes as unpadded URL-safe base64.
    pub fn base64url(bytes: &[u8]) -> String {
        URL_SAFE_NO_PAD.encode(bytes)
    }

    /// Decode unpadded URL-safe base64.
    pub fn base64url_decode(value: &str) -> Result<Vec<u8>, String> {
        URL_SAFE_NO_PAD
            .decode(value)
            .map_err(|error| error.to_string())
    }

    /// Sign arbitrary bytes with an HMAC key derived for `purpose`.
    pub fn hmac(&self, purpose: &[u8], message: &[u8]) -> [u8; 32] {
        let mut mac = self.mac(purpose);
        mac.update(message);
        mac.finalize().into_bytes().into()
    }

    /// Verify an HMAC using constant-time comparison.
    pub fn hmac_verify(&self, purpose: &[u8], message: &[u8], expected: &[u8]) -> bool {
        let mut mac = self.mac(purpose);
        mac.update(message);
        mac.verify_slice(expected).is_ok()
    }

    /// Sign a JSON value as `base64url(json).base64url(hmac)` with an HMAC key
    /// derived for `purpose`.
    pub fn sign_envelope<T: serde::Serialize>(
        &self,
        purpose: &[u8],
        value: &T,
    ) -> Result<String, serde_json::Error> {
        let payload = serde_json::to_vec(value)?;
        let mac = self.hmac(purpose, &payload);
        Ok(format!(
            "{}.{}",
            Self::base64url(&payload),
            Self::base64url(&mac)
        ))
    }

    /// Verify and decode a token made by [`Self::sign_envelope`] for the same
    /// `purpose`. Any malformed, forged or undecodable token is `None`.
    pub fn verify_envelope<T: serde::de::DeserializeOwned>(
        &self,
        purpose: &[u8],
        token: &str,
    ) -> Option<T> {
        let (payload, mac) = token.split_once('.')?;
        let payload = URL_SAFE_NO_PAD.decode(payload).ok()?;
        let mac = URL_SAFE_NO_PAD.decode(mac).ok()?;
        if !self.hmac_verify(purpose, &payload, &mac) {
            return None;
        }
        serde_json::from_slice(&payload).ok()
    }
}

pub(crate) fn random_bytes<const N: usize>(entropy: &dyn Entropy) -> [u8; N] {
    EntropyRng::new(entropy).random()
}

pub fn generate_secret(entropy: &dyn Entropy) -> String {
    base32_encode(&random_bytes::<32>(entropy))
}

pub fn hash_secret(secret: &str) -> [u8; 32] {
    Sha256::digest(secret.as_bytes()).into()
}

/// Generate a six-digit login code.
pub fn generate_login_code(entropy: &dyn Entropy) -> String {
    let value = u32::from_le_bytes(random_bytes::<4>(entropy)) % 1_000_000;
    format!("{value:06}")
}

pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for index in 0..a.len().max(b.len()) {
        let left = a.get(index).copied().unwrap_or(0);
        let right = b.get(index).copied().unwrap_or(0);
        diff |= usize::from(left ^ right);
    }
    diff == 0
}

/// Standard base64 encoding for API field values that need it.
pub fn encode_standard(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

fn random_nonce(entropy: &dyn Entropy) -> XNonce {
    XNonce::from(random_bytes::<NONCE_LEN>(entropy))
}

fn base32_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut out = String::with_capacity(bytes.len().div_ceil(5) * 8);
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    for byte in bytes {
        buffer = (buffer << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use mttx_domain::{Identifier, SystemClock, SystemEntropy};

    fn new_id<T: Identifier>() -> T {
        T::generate(&SystemClock, &SystemEntropy)
    }

    fn test_crypto(key: [u8; KEY_LEN]) -> SecretCrypto {
        SecretCrypto::new(key, Arc::new(SystemEntropy))
    }

    fn random_key() -> [u8; KEY_LEN] {
        random_bytes(&SystemEntropy)
    }

    fn tenant() -> TenantId {
        new_id::<TenantId>()
    }

    fn name(value: &str) -> SecretName {
        SecretName::parse(value).unwrap()
    }

    #[test]
    fn secrets_only_decrypt_for_the_same_tenant_name_and_key() {
        let crypto = test_crypto(random_key());
        let acme = tenant();
        let envelope = crypto.encrypt(&acme, &name("wifi"), "hunter2").unwrap();
        assert_eq!(
            crypto.decrypt(&acme, &name("wifi"), &envelope).unwrap(),
            "hunter2"
        );

        assert!(matches!(
            crypto.decrypt(&tenant(), &name("wifi"), &envelope),
            Err(CryptoError::Decrypt)
        ));
        assert!(matches!(
            crypto.decrypt(&acme, &name("vpn"), &envelope),
            Err(CryptoError::Decrypt)
        ));
        assert!(matches!(
            test_crypto(random_key()).decrypt(&acme, &name("wifi"), &envelope),
            Err(CryptoError::WrongKey { .. })
        ));
    }

    #[test]
    fn tampered_envelopes_are_rejected() {
        let crypto = test_crypto(random_key());
        let acme = tenant();
        let envelope = crypto.encrypt(&acme, &name("wifi"), "hunter2").unwrap();

        let mut ciphertext = STANDARD.decode(&envelope.ciphertext).unwrap();
        ciphertext[0] ^= 1;
        let flipped = Envelope {
            ciphertext: STANDARD.encode(ciphertext),
            ..envelope.clone()
        };
        assert!(matches!(
            crypto.decrypt(&acme, &name("wifi"), &flipped),
            Err(CryptoError::Decrypt)
        ));

        for bad in [
            Envelope {
                v: 2,
                ..envelope.clone()
            },
            Envelope {
                nonce: STANDARD.encode([0u8; 12]),
                ..envelope.clone()
            },
            Envelope {
                nonce: "!!".to_owned(),
                ..envelope.clone()
            },
            Envelope {
                ciphertext: "!!".to_owned(),
                ..envelope.clone()
            },
        ] {
            assert!(matches!(
                crypto.decrypt(&acme, &name("wifi"), &bad),
                Err(CryptoError::InvalidEnvelope(_))
            ));
        }
    }

    #[test]
    fn encrypted_bytes_are_bound_to_their_purpose() {
        let crypto = test_crypto(random_key());
        let sealed = crypto.encrypt_bytes("pki:root", b"private key").unwrap();
        assert_eq!(
            crypto.decrypt_bytes("pki:root", &sealed).unwrap(),
            b"private key"
        );
        assert!(crypto.decrypt_bytes("pki:other", &sealed).is_err());
        assert!(
            test_crypto(random_key())
                .decrypt_bytes("pki:root", &sealed)
                .is_err()
        );
        assert!(
            crypto
                .decrypt_bytes("pki:root", &STANDARD.encode([0u8; NONCE_LEN]))
                .is_err()
        );
        assert!(crypto.decrypt_bytes("pki:root", "not base64!").is_err());
    }

    #[test]
    fn hmac_verify_rejects_other_purposes_and_truncated_macs() {
        let crypto = test_crypto(random_key());
        let mac = crypto.hmac(b"purpose", b"message");
        assert!(crypto.hmac_verify(b"purpose", b"message", &mac));
        assert!(!crypto.hmac_verify(b"other", b"message", &mac));
        assert!(!crypto.hmac_verify(b"purpose", b"message2", &mac));
        assert!(!crypto.hmac_verify(b"purpose", b"message", &mac[..16]));
        assert!(!crypto.hmac_verify(b"purpose", b"message", &[]));
    }

    #[test]
    fn constant_time_eq_needs_equal_length_and_bytes() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(constant_time_eq(b"", b""));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
        assert!(!constant_time_eq(b"", b"a"));
    }
}
