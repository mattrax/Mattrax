use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ml_dsa::pkcs8::{DecodePrivateKey as _, EncodePrivateKey as _};
use ml_dsa::{B32, EncodedVerifyingKey, Keypair as _, MlDsa65, Signature, VerifyingKey};
use mttx_domain::{Entropy, EntropyRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

pub const PUBLIC_KEY_BYTES: usize = 1952;
pub const SIGNATURE_BYTES: usize = 3309;
pub const NONCE_BYTES: usize = 32;
pub const CONNECT_DOMAIN: &str = "mattrax services connect\n";
pub const CONNECT_SKEW_SECONDS: u64 = 300;
pub const KEY_HEADER: &str = "x-mattrax-key";
pub const TIMESTAMP_HEADER: &str = "x-mattrax-timestamp";
pub const NONCE_HEADER: &str = "x-mattrax-nonce";
pub const SIGNATURE_HEADER: &str = "x-mattrax-signature";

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

    pub fn connect(
        &self,
        audience: &str,
        timestamp: i64,
        entropy: &dyn Entropy,
    ) -> Result<Connect, SigningError> {
        let mut nonce = [0u8; NONCE_BYTES];
        entropy.fill_bytes(&mut nonce);
        let nonce = STANDARD.encode(nonce);
        let signature = self.sign(&connect_message(audience, timestamp, &nonce), entropy)?;
        Ok(Connect {
            public_key: self.public_key_base64(),
            timestamp,
            nonce,
            signature: STANDARD.encode(signature),
        })
    }
}

pub fn key_id(public_key_raw: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(public_key_raw)))
}

pub fn connect_message(audience: &str, timestamp: i64, nonce: &str) -> Vec<u8> {
    format!("{CONNECT_DOMAIN}{audience}\n{timestamp}\n{nonce}").into_bytes()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Connect {
    pub public_key: String,
    pub timestamp: i64,
    pub nonce: String,
    pub signature: String,
}

impl Connect {
    pub fn headers(&self) -> [(&'static str, String); 4] {
        [
            (KEY_HEADER, self.public_key.clone()),
            (TIMESTAMP_HEADER, self.timestamp.to_string()),
            (NONCE_HEADER, self.nonce.clone()),
            (SIGNATURE_HEADER, self.signature.clone()),
        ]
    }

    pub fn from_headers<'a>(header: impl Fn(&str) -> Option<&'a str>) -> Option<Self> {
        Some(Self {
            public_key: header(KEY_HEADER)?.to_owned(),
            timestamp: header(TIMESTAMP_HEADER)?.parse().ok()?,
            nonce: header(NONCE_HEADER)?.to_owned(),
            signature: header(SIGNATURE_HEADER)?.to_owned(),
        })
    }

    pub fn verify(&self, audience: &str, now: i64) -> Result<String, SigningError> {
        if self.timestamp.abs_diff(now) > CONNECT_SKEW_SECONDS {
            return Err(SigningError(
                "the connect timestamp is too far from Cloud Services' clock".to_owned(),
            ));
        }
        if STANDARD
            .decode(&self.nonce)
            .map_or(true, |nonce| nonce.len() != NONCE_BYTES)
        {
            return Err(SigningError(format!(
                "the connect nonce is {NONCE_BYTES} base64 bytes"
            )));
        }
        let public_key = STANDARD
            .decode(&self.public_key)
            .map_err(|_| SigningError("the public key is not base64".to_owned()))?;
        let signature = STANDARD
            .decode(&self.signature)
            .map_err(|_| SigningError("the signature is not base64".to_owned()))?;
        verify_ml_dsa_65(
            &public_key,
            &connect_message(audience, self.timestamp, &self.nonce),
            &signature,
        )?;
        Ok(key_id(&public_key))
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    struct Fill(u8);

    impl Entropy for Fill {
        fn fill_bytes(&self, dst: &mut [u8]) {
            dst.fill(self.0);
        }
    }

    #[tear_pbt::test]
    fn a_connect_verifies_only_unchanged_for_its_audience_near_its_time(
        byte: u8,
        drift: i16,
        elsewhere: bool,
        tamper: u8,
    ) {
        let key = SigningKey::generate(&Fill(byte));
        let connect = key
            .connect("https://mattrax.app", 1_767_225_600, &Fill(byte))
            .unwrap_or_else(|_| unreachable!("signing works"));
        let audience = if elsewhere {
            "https://staging.mattrax.app"
        } else {
            "https://mattrax.app"
        };
        let mut sent = connect.clone();
        match tamper % 4 {
            0 => {}
            1 => sent.timestamp += 1,
            2 => sent.nonce = STANDARD.encode([byte.wrapping_add(1); NONCE_BYTES]),
            _ => sent.public_key = SigningKey::generate(&Fill(byte ^ 1)).public_key_base64(),
        }
        let now = 1_767_225_600 + i64::from(drift);
        let valid = !elsewhere
            && tamper.is_multiple_of(4)
            && connect.timestamp.abs_diff(now) <= CONNECT_SKEW_SECONDS;
        assert_eq!(
            sent.verify(audience, now).ok(),
            valid.then(|| key.fingerprint())
        );
    }
}
