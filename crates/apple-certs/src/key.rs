use std::fmt;

use pkcs1::DecodeRsaPrivateKey;
use pkcs8::{DecodePrivateKey, EncodePrivateKey, LineEnding};
use spki::EncodePublicKey;

use crate::pem;
use crate::{Error, Result};

/// An RSA private key used for signing, decryption and certificate requests.
#[derive(Clone)]
pub struct PrivateKey {
    inner: rsa::PrivateKey,
}

impl fmt::Debug for PrivateKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PrivateKey(<redacted>)")
    }
}

impl PrivateKey {
    fn from_rsa(inner: rsa::PrivateKey) -> Self {
        Self { inner }
    }

    pub fn from_pkcs8_der(der: &[u8]) -> Result<Self> {
        let inner = rsa::PrivateKey::from_pkcs8_der(der)
            .map_err(|err| Error::Key(format!("invalid PKCS#8 private key: {err}")))?;
        Ok(Self::from_rsa(inner))
    }

    pub fn from_pkcs8_pem(pem: &str) -> Result<Self> {
        let block = pem::parse_blocks(pem)?
            .into_iter()
            .find(|block| block.label == "PRIVATE KEY")
            .ok_or_else(|| Error::Pem("no PRIVATE KEY block found".into()))?;
        Self::from_pkcs8_der(&block.der)
    }

    pub fn from_pem(pem: &str) -> Result<Self> {
        let blocks = pem::parse_blocks(pem)?;
        let mut key = None;
        for block in blocks {
            if block.label == "PRIVATE KEY" {
                if key.is_some() {
                    return Err(Error::Pem("multiple private keys in PEM input".into()));
                }
                key = Some(Self::from_pkcs8_der(&block.der)?);
            } else if block.label == "RSA PRIVATE KEY" {
                if key.is_some() {
                    return Err(Error::Pem("multiple private keys in PEM input".into()));
                }
                let inner = rsa::PrivateKey::from_pkcs1_der(&block.der)
                    .map_err(|err| Error::Key(format!("invalid PKCS#1 private key: {err}")))?;
                key = Some(Self::from_rsa(inner));
            }
        }
        key.ok_or_else(|| Error::Pem("no private key block found".into()))
    }

    pub fn to_pkcs8_der(&self) -> Result<Vec<u8>> {
        let doc = self
            .inner
            .to_pkcs8_der()
            .map_err(|err| Error::Key(format!("failed to encode PKCS#8 key: {err}")))?;
        Ok(doc.as_bytes().to_vec())
    }

    pub fn to_pkcs8_pem(&self) -> Result<String> {
        let pem = self
            .inner
            .to_pkcs8_pem(LineEnding::LF)
            .map_err(|err| Error::Key(format!("failed to encode PKCS#8 PEM: {err}")))?;
        Ok(pem.to_string())
    }

    pub fn generate_rsa_2048() -> Result<Self> {
        let mut rng = getrandom::SysRng;
        let inner = rsa::PrivateKey::new(&mut rng, 2048)
            .map_err(|err| Error::Key(format!("RSA key generation failed: {err}")))?;
        Ok(Self::from_rsa(inner))
    }

    pub fn rsa_private_key(&self) -> &rsa::PrivateKey {
        &self.inner
    }

    pub fn public_key_spki_der(&self) -> Result<Vec<u8>> {
        let public = self.inner.to_public_key();
        let doc = public
            .to_public_key_der()
            .map_err(|err| Error::Key(format!("failed to encode public key: {err}")))?;
        Ok(doc.as_bytes().to_vec())
    }

    pub fn sign_pkcs1v15_sha256(&self, msg: &[u8]) -> Result<Vec<u8>> {
        self.inner
            .pkcs1v15_sign::<sha2::Sha256>(msg)
            .map_err(|err| Error::Crypto(format!("RSA signing failed: {err}")))
    }
}

pub(crate) fn random_bytes(len: usize) -> Result<Vec<u8>> {
    let mut out = vec![0u8; len];
    getrandom::fill(&mut out).map_err(|err| Error::Crypto(format!("RNG failed: {err}")))?;
    Ok(out)
}
