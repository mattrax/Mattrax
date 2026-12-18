#![forbid(unsafe_code)]
#![cfg_attr(not(feature = "cms"), allow(dead_code))]
pub use apple::{
    APPLE_APPLICATION_INTEGRATION_2_CERTIFICATION_AUTHORITY, APPLE_ROOT_CA,
    APPLE_WORLDWIDE_DEVELOPER_RELATIONS_CERTIFICATION_AUTHORITY, ApnsCertificateInfo,
    apple_push_certificate_chain, apple_push_csr_plist, parse_apns_certificate_pem,
    sign_apple_push_csr, validate_apns_certificate,
};
pub use cert::{Certificate, CertificateName};
#[cfg(feature = "cms")]
pub use cms::{
    CmsSignedData, cms_degenerate_certificates, cms_enveloped_decrypt, cms_enveloped_encrypt,
    cms_enveloped_encrypt_with_key, cms_parse_signed_data, cms_sign_inline,
    cms_sign_with_attributes, cms_signed_data_content, cms_verify_detached,
};
pub use csr::{
    csr_public_key_sha256, csr_public_key_spki, generate_csr, generate_csr_with_challenge,
    validate_rsa_csr,
};
pub use key::PrivateKey;
use std::fmt;
mod apple;
mod ber;
mod cert;
#[cfg(feature = "cms")]
mod cms;
mod crypto;
mod csr;
mod key;
mod pem;
#[cfg(test)]
mod tests;
#[derive(Debug)]
pub enum Error {
    Der(String),
    Pem(String),
    Certificate(String),
    Key(String),
    Crypto(String),
    Csr(String),
    Cms(String),
    Apple(String),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Der(message) => write!(f, "ASN.1/DER error: {message}"),
            Self::Pem(message) => write!(f, "PEM error: {message}"),
            Self::Certificate(message) => write!(f, "certificate error: {message}"),
            Self::Key(message) => write!(f, "key error: {message}"),
            Self::Crypto(message) => write!(f, "crypto error: {message}"),
            Self::Csr(message) => write!(f, "CSR error: {message}"),
            Self::Cms(message) => write!(f, "CMS error: {message}"),
            Self::Apple(message) => write!(f, "Apple push error: {message}"),
        }
    }
}
impl std::error::Error for Error {}
impl From<der::Error> for Error {
    fn from(error: der::Error) -> Self {
        Self::Der(error.to_string())
    }
}
impl From<spki::Error> for Error {
    fn from(error: spki::Error) -> Self {
        Self::Key(error.to_string())
    }
}
pub type Result<T> = std::result::Result<T, Error>;
