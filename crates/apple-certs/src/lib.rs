#![forbid(unsafe_code)]
#![cfg_attr(not(feature = "cms"), allow(dead_code))]
pub use apple::*;
pub use cert::{Certificate, CertificateName};
#[cfg(feature = "cms")]
pub use cms::*;
pub use csr::*;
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
macro_rules! error_enum {
    ($($name:ident => $prefix:literal),+ $(,)?) => {
        #[derive(Debug)]
        pub enum Error {
            $($name(String)),+
        }
        impl fmt::Display for Error {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                let (prefix, message) = match self {
                    $(Self::$name(message) => ($prefix, message)),+
                };
                write!(f, "{prefix}: {message}")
            }
        }
    };
}
error_enum! {
    Der => "ASN.1/DER error", Pem => "PEM error", Certificate => "certificate error",
    Key => "key error", Crypto => "crypto error", Csr => "CSR error",
    Cms => "CMS error", Apple => "Apple push error",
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
