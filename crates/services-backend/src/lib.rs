//! Backend logic for the hosted APNs CSR signing service.
//!
//! The service is generic over persistence, time, email, Turnstile and vendor signing
//! traits so it can run in the Cloudflare Worker and in tests without either dependency.

pub mod service;
pub mod store;
pub mod traits;
mod util;

pub use service::{
    ApnsService, CODE_TTL_SECONDS, CREATE_LIMIT_PER_HOUR, EMAIL_LIMIT_PER_ADDRESS_PER_HOUR,
    EMAIL_LIMIT_PER_IP_PER_HOUR, EMAIL_LIMIT_PER_LINK_PER_HOUR, LINK_TTL_SECONDS,
    MAX_CSR_DER_BYTES, MAX_SERVER_ORIGIN_CHARS, MAX_TENANT_NAME_CHARS, RATE_LIMIT_WINDOW_SECONDS,
    SESSION_TTL_SECONDS, ServiceError, max_code_attempts,
};
pub use store::{
    ApnsLinkStore, CodeRecord, LINK_STATE_DENIED, LINK_STATE_EXPIRED, LINK_STATE_PENDING,
    LINK_STATE_SIGNED, LinkRecord, MAX_CODE_ATTEMPTS, NewCode, NewLink, NewSession, SessionRecord,
    StoreError, StoreResult, VerifyOutcome,
};
pub use traits::{Clock, EmailSender, Turnstile, VendorSigner};
pub use util::{constant_time_eq, hash_code, hash_token, sha256_hex};
