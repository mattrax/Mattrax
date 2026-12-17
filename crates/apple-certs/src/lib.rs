//! Apple certificate, CSR, APNs and CMS helpers.

#![forbid(unsafe_code)]

pub use apple::{
    APPLE_APPLICATION_INTEGRATION_2_CERTIFICATION_AUTHORITY, APPLE_ROOT_CA,
    APPLE_WORLDWIDE_DEVELOPER_RELATIONS_CERTIFICATION_AUTHORITY, ApnsCertificateInfo,
    apple_push_certificate_chain, apple_push_csr_plist, parse_apns_certificate_pem,
    sign_apple_push_csr, validate_apns_certificate,
};
pub use cert::{Certificate, CertificateName};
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

mod apple;
mod ber;
mod cert;
mod cms;
mod crypto;
mod csr;
mod key;
mod pem;
#[cfg(test)]
mod tests;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("ASN.1/DER error: {0}")]
    Der(String),
    #[error("PEM error: {0}")]
    Pem(String),
    #[error("certificate error: {0}")]
    Certificate(String),
    #[error("key error: {0}")]
    Key(String),
    #[error("crypto error: {0}")]
    Crypto(String),
    #[error("CSR error: {0}")]
    Csr(String),
    #[error("CMS error: {0}")]
    Cms(String),
    #[error("Apple push error: {0}")]
    Apple(String),
}

pub type Result<T> = std::result::Result<T, Error>;
