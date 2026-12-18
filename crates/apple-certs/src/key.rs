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
    fn from_rsa(inner: rsa::PrivateKey) -> Self {
        Self { inner }
    }
    pub fn from_pkcs8_der(der: &[u8]) -> Result<Self> {
        Ok(Self::from_rsa(
            rsa::PrivateKey::from_pkcs8_der(der).map_err(key_error)?,
        ))
    }
    pub fn from_pkcs8_pem(pem_input: &str) -> Result<Self> {
        let block = pem::parse_blocks(pem_input)?
            .into_iter()
            .find(|block| block.label == "PRIVATE KEY")
            .ok_or_else(|| Error::Pem("no PRIVATE KEY block found".into()))?;
        Self::from_pkcs8_der(&block.der)
    }
    pub fn from_pem(pem_input: &str) -> Result<Self> {
        let mut key = None;
        for block in pem::parse_blocks(pem_input)? {
            let parsed = match block.label.as_str() {
                "PRIVATE KEY" => Some(Self::from_pkcs8_der(&block.der)?),
                "RSA PRIVATE KEY" => Some(Self::from_rsa(
                    rsa::PrivateKey::from_pkcs1_der(&block.der).map_err(key_error)?,
                )),
                _ => None,
            };
            if let Some(parsed) = parsed {
                if key.is_some() {
                    return Err(Error::Pem("multiple private keys in PEM input".into()));
                }
                key = Some(parsed);
            }
        }
        key.ok_or_else(|| Error::Pem("no private key block found".into()))
    }
    pub fn to_pkcs8_der(&self) -> Result<Vec<u8>> {
        Ok(self
            .inner
            .to_pkcs8_der()
            .map_err(key_error)?
            .as_bytes()
            .to_vec())
    }
    pub fn to_pkcs8_pem(&self) -> Result<String> {
        Ok(self
            .inner
            .to_pkcs8_pem(LineEnding::LF)
            .map_err(key_error)?
            .to_string())
    }
    pub fn generate_rsa_2048() -> Result<Self> {
        let inner = rsa::PrivateKey::new(&mut getrandom::SysRng, 2048).map_err(key_error)?;
        Ok(Self::from_rsa(inner))
    }
    pub fn rsa_private_key(&self) -> &rsa::PrivateKey {
        &self.inner
    }
    pub fn public_key_spki_der(&self) -> Result<Vec<u8>> {
        Ok(self
            .inner
            .to_public_key()
            .to_public_key_der()
            .map_err(key_error)?
            .as_bytes()
            .to_vec())
    }
    pub fn sign_pkcs1v15_sha256(&self, msg: &[u8]) -> Result<Vec<u8>> {
        self.inner
            .pkcs1v15_sign::<sha2::Sha256>(msg)
            .map_err(|error| Error::Crypto(format!("RSA signing failed: {error}")))
    }
}
pub(crate) fn random_array<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0u8; N];
    getrandom::fill(&mut out).map_err(|error| Error::Crypto(format!("RNG failed: {error}")))?;
    Ok(out)
}
