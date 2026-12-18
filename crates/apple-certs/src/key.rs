use crate::pem;
use crate::{Error, Result};
use pkcs1::DecodeRsaPrivateKey;
use pkcs8::{DecodePrivateKey, EncodePrivateKey, LineEnding};
use spki::EncodePublicKey;
use std::fmt;
#[derive(Clone)]
pub struct PrivateKey {
    inner: rsa::PrivateKey,
}
impl fmt::Debug for PrivateKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PrivateKey(<redacted>)")
    }
}
fn key_error(error: impl fmt::Display) -> Error {
    Error::Key(error.to_string())
}
impl PrivateKey {
    pub fn from_pkcs8_der(der: &[u8]) -> Result<Self> {
        let inner = rsa::PrivateKey::from_pkcs8_der(der).map_err(key_error)?;
        Ok(Self { inner })
    }
    pub fn from_pkcs8_pem(pem_input: &str) -> Result<Self> {
        let mut blocks = pem::parse_blocks(pem_input)?.into_iter();
        let block = blocks.find(|block| block.label == "PRIVATE KEY");
        let block = block.ok_or_else(|| Error::Pem("no PRIVATE KEY block found".into()))?;
        Self::from_pkcs8_der(&block.der)
    }
    pub fn from_pem(pem_input: &str) -> Result<Self> {
        let mut key = None;
        for block in pem::parse_blocks(pem_input)? {
            let parsed = match block.label.as_str() {
                "PRIVATE KEY" => Some(Self::from_pkcs8_der(&block.der)?),
                "RSA PRIVATE KEY" => {
                    let inner = rsa::PrivateKey::from_pkcs1_der(&block.der).map_err(key_error)?;
                    Some(Self { inner })
                }
                _ => None,
            };
            if let Some(parsed) = parsed
                && key.replace(parsed).is_some()
            {
                return Err(Error::Pem("multiple private keys in PEM input".into()));
            }
        }
        key.ok_or_else(|| Error::Pem("no private key block found".into()))
    }
    pub fn to_pkcs8_der(&self) -> Result<Vec<u8>> {
        let der = self.inner.to_pkcs8_der().map_err(key_error)?;
        Ok(der.as_bytes().to_vec())
    }
    pub fn to_pkcs8_pem(&self) -> Result<String> {
        let pem = self.inner.to_pkcs8_pem(LineEnding::LF).map_err(key_error)?;
        Ok(pem.to_string())
    }
    pub fn generate_rsa_2048() -> Result<Self> {
        let inner = rsa::PrivateKey::new(&mut getrandom::SysRng, 2048).map_err(key_error)?;
        Ok(Self { inner })
    }
    pub fn rsa_private_key(&self) -> &rsa::PrivateKey {
        &self.inner
    }
    pub fn public_key_spki_der(&self) -> Result<Vec<u8>> {
        let key = self.inner.to_public_key();
        let spki = key.to_public_key_der().map_err(key_error)?;
        Ok(spki.as_bytes().to_vec())
    }
    pub fn sign_pkcs1v15_sha256(&self, msg: &[u8]) -> Result<Vec<u8>> {
        let signature = self.inner.pkcs1v15_sign::<sha2::Sha256>(msg);
        signature.map_err(|error| Error::Crypto(format!("RSA signing failed: {error}")))
    }
}
pub(crate) fn random_array<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).map_err(|error| Error::Crypto(format!("RNG failed: {error}")))?;
    Ok(out)
}
