//! DPoP (RFC 9449) keys and proofs.
//!
//! A key is a P-256 key that signs proofs for one request. A hardware key is
//! held by the Secure Enclave or a TPM and never leaves it; a software key is
//! kept in the credentials file.

use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use keygu::{HardwareKey, Protection};
use mttx_domain::Entropy;
use p256::SecretKey;
use p256::ecdsa::{Signature, SigningKey, signature::Signer as _};
use p256::elliptic_curve::sec1::ToSec1Point as _;
use serde_json::json;
use sha2::{Digest as _, Sha256};
use url::Url;

/// Where a DPoP key's private part is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyProtection {
    /// A P-256 key in the credentials file, readable only by its owner.
    Software,
    /// The macOS Secure Enclave.
    SecureEnclave,
    /// A TPM 2.0, on Windows or Linux.
    Tpm,
}

impl KeyProtection {
    /// The name shown to people and stored in the credentials file.
    pub fn name(self) -> &'static str {
        match self {
            Self::Software => "software",
            Self::SecureEnclave => HardwareProtection::SecureEnclave.name(),
            Self::Tpm => HardwareProtection::Tpm.name(),
        }
    }

    /// Whether the private key is held by hardware that won't export it.
    pub fn hardware_backed(self) -> bool {
        !matches!(self, Self::Software)
    }
}

/// Where a hardware key's private part is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HardwareProtection {
    /// The macOS Secure Enclave.
    SecureEnclave,
    /// A TPM 2.0, on Windows or Linux.
    Tpm,
}

impl HardwareProtection {
    pub(crate) fn keygu(self) -> Protection {
        match self {
            Self::SecureEnclave => Protection::SecureEnclave,
            Self::Tpm => Protection::Tpm,
        }
    }

    fn name(self) -> &'static str {
        self.keygu().name()
    }
}

impl TryFrom<Protection> for HardwareProtection {
    type Error = String;

    fn try_from(protection: Protection) -> Result<Self, String> {
        match protection {
            Protection::SecureEnclave => Ok(Self::SecureEnclave),
            Protection::Tpm => Ok(Self::Tpm),
            other => Err(format!("unsupported key protection '{}'", other.name())),
        }
    }
}

impl From<HardwareProtection> for KeyProtection {
    fn from(protection: HardwareProtection) -> Self {
        match protection {
            HardwareProtection::SecureEnclave => Self::SecureEnclave,
            HardwareProtection::Tpm => Self::Tpm,
        }
    }
}

/// Which kind of key a new sign-in asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyStore {
    /// The machine's key hardware, falling back to software without it.
    Hardware,
    /// A software key.
    Software,
}

/// A key made for a new sign-in.
#[derive(Debug)]
pub struct NewKey {
    pub key: DpopKey,
    /// Why a hardware key was asked for but a software key was made.
    pub hardware_unavailable: Option<String>,
}

/// Makes a key in `store`, falling back to software when the hardware can't.
pub fn create_key(store: KeyStore, entropy: &dyn Entropy) -> Result<NewKey, String> {
    create_key_with(store, entropy, HardwareKey::create)
}

/// `create_key`, with `hardware` in place of the machine's key hardware.
pub fn create_key_with(
    store: KeyStore,
    entropy: &dyn Entropy,
    hardware: impl FnOnce(&[u8; 32]) -> Result<HardwareKey, keygu::Error>,
) -> Result<NewKey, String> {
    let mut hardware_unavailable = None;
    if store == KeyStore::Hardware {
        let mut seed = [0u8; 32];
        entropy.fill_bytes(&mut seed);
        let made = hardware(&seed)
            .map_err(|error| error.to_string())
            .and_then(|key| {
                let protection = HardwareProtection::try_from(key.protection())?;
                Ok(DpopKey::Hardware {
                    protection,
                    key: Arc::new(key),
                })
            });
        match made {
            Ok(key) => {
                return Ok(NewKey {
                    key,
                    hardware_unavailable: None,
                });
            }
            Err(error) => hardware_unavailable = Some(error),
        }
    }
    Ok(NewKey {
        key: DpopKey::generate(entropy)?,
        hardware_unavailable,
    })
}

/// A key that signs DPoP proofs.
#[derive(Clone)]
pub enum DpopKey {
    /// A P-256 key held in process memory and stored in the credentials file.
    Software(SecretKey),
    /// A key held by the Secure Enclave or a TPM.
    Hardware {
        protection: HardwareProtection,
        key: Arc<HardwareKey>,
    },
}

impl std::fmt::Debug for DpopKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DpopKey(<redacted>)")
    }
}

impl DpopKey {
    /// Where this key's private part is held.
    pub fn protection(&self) -> KeyProtection {
        match self {
            Self::Software(_) => KeyProtection::Software,
            Self::Hardware { protection, .. } => (*protection).into(),
        }
    }

    /// A new software key, drawn from `entropy`.
    pub fn generate(entropy: &dyn Entropy) -> Result<Self, String> {
        Self::generate_with(|dst| entropy.fill_bytes(dst))
    }

    pub fn generate_with(mut fill: impl FnMut(&mut [u8])) -> Result<Self, String> {
        for _ in 0..16 {
            let mut scalar = [0u8; 32];
            fill(&mut scalar);
            if let Ok(secret) = SecretKey::from_slice(&scalar) {
                return Ok(Self::Software(secret));
            }
        }
        Err("could not generate a P-256 key".to_owned())
    }

    /// The public key's affine coordinates.
    pub fn public_coordinates(&self) -> Result<([u8; 32], [u8; 32]), String> {
        let mut x_bytes = [0u8; 32];
        let mut y_bytes = [0u8; 32];
        match self {
            Self::Software(secret) => {
                let point = secret.public_key().to_sec1_point(false);
                let x = point.x().ok_or("the public key has no x coordinate")?;
                let y = point.y().ok_or("the public key has no y coordinate")?;
                x_bytes.copy_from_slice(x.as_slice());
                y_bytes.copy_from_slice(y.as_slice());
            }
            Self::Hardware { key, .. } => {
                let public = key.public_key();
                x_bytes.copy_from_slice(&public[..32]);
                y_bytes.copy_from_slice(&public[32..]);
            }
        }
        Ok((x_bytes, y_bytes))
    }

    /// The RFC 7638 thumbprint of the public key, which the server binds tokens to.
    pub fn thumbprint(&self) -> Result<String, String> {
        let (x, y) = self.public_coordinates()?;
        let canonical = json!({
            "crv": "P-256",
            "kty": "EC",
            "x": encode(&x),
            "y": encode(&y),
        });
        Ok(encode(&Sha256::digest(canonical.to_string().as_bytes())))
    }

    /// The raw ES256 signature (`r || s`) over `message`.
    pub fn sign(&self, message: &[u8]) -> Result<Vec<u8>, String> {
        match self {
            Self::Software(secret) => {
                let signing_key = SigningKey::from(secret);
                let signature: Signature = signing_key.sign(message);
                Ok(signature.to_bytes().to_vec())
            }
            Self::Hardware { key, .. } => {
                let digest: [u8; 32] = Sha256::digest(message).into();
                key.sign_digest(&digest)
                    .map(|signature| signature.to_vec())
                    .map_err(|error| error.to_string())
            }
        }
    }

    /// Restores a software key from its stored scalar.
    pub fn software_from_private(encoded: &str) -> Result<Self, String> {
        let bytes = URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|error| format!("stored key is not base64url: {error}"))?;
        SecretKey::from_slice(&bytes)
            .map(Self::Software)
            .map_err(|error| format!("stored key is not a P-256 scalar: {error}"))
    }

    /// Reopens a hardware key from its stored reference.
    pub fn hardware_from_reference(
        protection: HardwareProtection,
        encoded: &str,
    ) -> Result<Self, String> {
        let reference = URL_SAFE_NO_PAD
            .decode(encoded)
            .map_err(|error| format!("stored key reference is not base64url: {error}"))?;
        HardwareKey::open(protection.keygu(), &reference)
            .map(|key| Self::Hardware {
                protection,
                key: Arc::new(key),
            })
            .map_err(|error| format!("could not open the {} key: {error}", protection.name()))
    }
}
/// Builds the DPoP proof for one request.
///
/// `htm` is the method and `htu` the URL without its query or fragment. When
/// the proof accompanies an access token, `ath` is the token's hash.
pub fn proof(
    key: &DpopKey,
    entropy: &dyn Entropy,
    now_millis: i64,
    method: &str,
    url: &Url,
    access_token: Option<&str>,
) -> Result<String, String> {
    let (x, y) = key.public_coordinates()?;
    let header = json!({
        "typ": "dpop+jwt",
        "alg": "ES256",
        "jwk": { "kty": "EC", "crv": "P-256", "x": encode(&x), "y": encode(&y) },
    });

    let mut identifier = [0u8; 16];
    entropy.fill_bytes(&mut identifier);
    let mut payload = json!({
        "jti": encode(&identifier),
        "htm": method,
        "htu": htu(url),
        "iat": now_millis.div_euclid(1000),
    });
    if let Some(token) = access_token {
        payload["ath"] = json!(encode(&Sha256::digest(token.as_bytes())));
    }

    let signing_input = format!(
        "{}.{}",
        encode(header.to_string().as_bytes()),
        encode(payload.to_string().as_bytes())
    );
    let signature = key.sign(signing_input.as_bytes())?;
    Ok(format!("{signing_input}.{}", encode(&signature)))
}

/// The `htu` claim: the URL with its query and fragment removed.
pub fn htu(url: &Url) -> String {
    let mut url = url.clone();
    url.set_query(None);
    url.set_fragment(None);
    url.to_string()
}

fn encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}
