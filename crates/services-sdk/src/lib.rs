//! Typed client for the Mattrax Cloud Services API (/services/api on https://mattrax.app).
//!
//! Covers only the signed calls a Mattrax server makes for a tenant link: complete, the
//! heartbeat, APNs CSR signing and unlinking. The types come from openapi.json, which is
//! the landing app's OpenAPI document filtered to those paths. See generate.sh to
//! regenerate them.

pub mod attestation;
#[allow(
    clippy::all,
    unused_qualifications,
    unused_imports,
    reason = "generated code"
)]
mod generated;
pub mod signing;

pub use generated::*;
pub use signing::{ErrorCode, SignedClient, SignedError, SigningError, SigningKey, Transport};
