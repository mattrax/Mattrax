use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ml_dsa::pkcs8::{DecodePrivateKey as _, EncodePrivateKey as _};
use ml_dsa::{B32, EncodedVerifyingKey, Keypair as _, MlDsa65, Signature, VerifyingKey};
use mttx_domain::{Entropy, EntropyRng};
use sha2::{Digest as _, Sha256};

use crate::messages::Auth;

pub const PUBLIC_KEY_BYTES: usize = 1952;
pub const SIGNATURE_BYTES: usize = 3309;
pub const NONCE_BYTES: usize = 32;
pub const CONNECT_DOMAIN: &str = "mattrax services connect\n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigningError(String);

impl fmt::Display for SigningError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0.as_str())
    }
}

impl std::error::Error for SigningError {}

#[derive(Clone)]
pub struct SigningKey {
    key: ml_dsa::SigningKey<MlDsa65>,
}

impl fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SigningKey")
            .field("key_id", &self.fingerprint())
            .finish_non_exhaustive()
    }
}

impl SigningKey {
    pub fn generate(entropy: &dyn Entropy) -> Self {
        let mut seed = [0u8; 32];
        entropy.fill_bytes(&mut seed);
        Self {
            key: ml_dsa::SigningKey::from_seed(&B32::from(seed)),
        }
    }

    pub fn from_seed(seed: &[u8]) -> Result<Self, SigningError> {
        let seed = B32::try_from(seed).map_err(|_| {
            SigningError(format!("an ML-DSA-65 seed is 32 bytes, got {}", seed.len()))
        })?;
        Ok(Self {
            key: ml_dsa::SigningKey::from_seed(&seed),
        })
    }

    pub fn from_pkcs8_der(der: &[u8]) -> Result<Self, SigningError> {
        let key = ml_dsa::SigningKey::from_pkcs8_der(der)
            .map_err(|_| SigningError("invalid ML-DSA-65 PKCS#8 private key".to_owned()))?;
        Ok(Self { key })
    }

    pub fn to_pkcs8_der(&self) -> Result<Vec<u8>, SigningError> {
        self.key
            .to_pkcs8_der()
            .map(|document| document.as_bytes().to_vec())
            .map_err(|_| SigningError("could not export ML-DSA-65 private key".to_owned()))
    }

    pub fn public_key_raw(&self) -> Vec<u8> {
        self.key.verifying_key().encode().to_vec()
    }

    pub fn public_key_base64(&self) -> String {
        STANDARD.encode(self.public_key_raw())
    }

    pub fn fingerprint(&self) -> String {
        key_id(&self.public_key_raw())
    }

    pub fn sign(&self, message: &[u8], entropy: &dyn Entropy) -> Result<Vec<u8>, SigningError> {
        self.key
            .expanded_key()
            .sign_randomized(message, &[], &mut EntropyRng::new(entropy))
            .map(|signature| signature.encode().to_vec())
            .map_err(|_| SigningError("could not sign".to_owned()))
    }

    pub fn authenticate(&self, nonce: &str, entropy: &dyn Entropy) -> Result<Auth, SigningError> {
        let nonce = decode_nonce(nonce)?;
        let signature = self.sign(&connect_message(&nonce), entropy)?;
        Ok(Auth {
            public_key: self.public_key_base64(),
            signature: STANDARD.encode(signature),
        })
    }
}

pub fn key_id(public_key_raw: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(public_key_raw)))
}

pub fn connect_message(nonce: &[u8]) -> Vec<u8> {
    let mut message = CONNECT_DOMAIN.as_bytes().to_vec();
    message.extend_from_slice(nonce);
    message
}

fn decode_nonce(nonce: &str) -> Result<Vec<u8>, SigningError> {
    let bytes = STANDARD
        .decode(nonce)
        .map_err(|_| SigningError("the challenge nonce is not base64".to_owned()))?;
    if bytes.len() != NONCE_BYTES {
        return Err(SigningError(format!(
            "the challenge nonce is {NONCE_BYTES} bytes, got {}",
            bytes.len()
        )));
    }
    Ok(bytes)
}

pub fn verify_auth(auth: &Auth, nonce: &str) -> Result<String, SigningError> {
    let nonce = decode_nonce(nonce)?;
    let public_key = STANDARD
        .decode(&auth.public_key)
        .map_err(|_| SigningError("the public key is not base64".to_owned()))?;
    let signature = STANDARD
        .decode(&auth.signature)
        .map_err(|_| SigningError("the signature is not base64".to_owned()))?;
    verify_ml_dsa_65(&public_key, &connect_message(&nonce), &signature)?;
    Ok(key_id(&public_key))
}

pub fn verify_ml_dsa_65(
    public_key_raw: &[u8],
    message: &[u8],
    signature: &[u8],
) -> Result<(), SigningError> {
    let public_key = EncodedVerifyingKey::<MlDsa65>::try_from(public_key_raw).map_err(|_| {
        SigningError(format!(
            "ML-DSA-65 public key must be {PUBLIC_KEY_BYTES} bytes"
        ))
    })?;
    if signature.len() != SIGNATURE_BYTES {
        return Err(SigningError(format!(
            "ML-DSA-65 signature must be {SIGNATURE_BYTES} bytes"
        )));
    }
    let signature = Signature::<MlDsa65>::try_from(signature)
        .map_err(|_| SigningError("invalid ML-DSA-65 signature".to_owned()))?;
    if VerifyingKey::<MlDsa65>::decode(&public_key).verify_with_context(message, &[], &signature) {
        Ok(())
    } else {
        Err(SigningError("invalid ML-DSA-65 signature".to_owned()))
    }
}
