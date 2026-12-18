macro_rules! fail_error {
    ($variant:ident; $message:expr $(,)?) => {
        return Err(crate::error::Error::$variant($message.into()));
    };
}
macro_rules! other_error {
    (fmt $($arg:tt)*) => {
        crate::error::Error::Other(format!($($arg)*))
    };
}
macro_rules! fail_other {
    (fmt $($arg:tt)*) => {
        return Err(crate::error::Error::Other(format!($($arg)*)));
    };
}
pub mod auth;
pub mod client;
pub mod config;
pub mod credentials;
pub mod deployment;
pub mod error;
pub mod secret;
pub mod transfer;
pub use client::{CLOUD_URL, Client, DeviceAuthorization, DeviceTokenOutcome, normalise_server};
pub use credentials::{Credentials, StoredCredential};
pub use error::{ApiError, Error};
