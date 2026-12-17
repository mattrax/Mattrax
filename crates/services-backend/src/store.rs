//! Persistence abstraction for APNs signing links.

use std::fmt;

use async_trait::async_trait;

pub const LINK_STATE_PENDING: &str = "pending";
pub const LINK_STATE_SIGNED: &str = "signed";
pub const LINK_STATE_EXPIRED: &str = "expired";
pub const LINK_STATE_DENIED: &str = "denied";

/// Maximum number of wrong code submissions before a code is unusable.
pub const MAX_CODE_ATTEMPTS: u32 = 5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreError(pub String);

impl StoreError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StoreError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewLink {
    pub id: String,
    pub csr_der: Vec<u8>,
    pub csr_sha256: String,
    pub tenant_name: String,
    pub server_origin: String,
    pub poll_token_hash: String,
    pub state: String,
    pub created_at: i64,
    pub expires_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkRecord {
    pub id: String,
    pub csr_der: Vec<u8>,
    pub csr_sha256: String,
    pub tenant_name: String,
    pub server_origin: String,
    pub poll_token_hash: String,
    pub state: String,
    pub plist: Option<Vec<u8>>,
    pub verified_email: Option<String>,
    pub created_at: i64,
    pub expires_at: i64,
    pub signed_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewCode {
    pub id: String,
    pub link_id: String,
    pub email: String,
    /// Hash of the code bound to the link and email; the plaintext is never stored.
    pub code_hash: String,
    pub created_at: i64,
    pub expires_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeRecord {
    pub id: String,
    pub link_id: String,
    pub email: String,
    pub code_hash: String,
    pub attempts: u32,
    pub created_at: i64,
    pub expires_at: i64,
    pub consumed_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewSession {
    pub token_hash: String,
    pub link_id: String,
    pub email: String,
    pub created_at: i64,
    pub expires_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRecord {
    pub token_hash: String,
    pub link_id: String,
    pub email: String,
    pub created_at: i64,
    pub expires_at: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyOutcome {
    /// The code matched and has been consumed.
    Ok,
    /// The code did not match. The attempt was counted.
    Wrong { attempts_left: u32 },
    /// No usable code exists: missing, expired, consumed, or out of attempts.
    Gone,
}

pub type StoreResult<T> = Result<T, StoreError>;

#[async_trait(?Send)]
pub trait ApnsLinkStore: Send + Sync {
    async fn link_create(&self, link: NewLink) -> StoreResult<()>;
    async fn link_get(&self, id: &str) -> StoreResult<Option<LinkRecord>>;
    /// Update the link's state. When `state` is `signed`, store the plist and set
    /// `signed_at` to `now`. Setting `expired` must not change `signed_at`.
    async fn link_set_state(
        &self,
        id: &str,
        state: &str,
        plist: Option<&[u8]>,
        now: i64,
    ) -> StoreResult<()>;
    async fn link_set_verified_email(&self, id: &str, email: &str) -> StoreResult<()>;

    async fn code_create(&self, code: NewCode) -> StoreResult<()>;
    /// Consume all outstanding codes for this link and email, so only the newest works.
    async fn code_invalidate(&self, link_id: &str, email: &str, now: i64) -> StoreResult<()>;
    /// Atomically check the latest outstanding code for this link and email.
    ///
    /// On a match, consume it and return [`VerifyOutcome::Ok`]. On a mismatch, increment
    /// its attempt count and return [`VerifyOutcome::Wrong`] if attempts remain.
    /// Missing, expired, consumed or exhausted codes return [`VerifyOutcome::Gone`].
    async fn code_verify(
        &self,
        link_id: &str,
        email: &str,
        code_hash: &str,
        now: i64,
    ) -> StoreResult<VerifyOutcome>;

    async fn session_create(&self, session: NewSession) -> StoreResult<()>;
    async fn session_get(&self, token_hash: &str) -> StoreResult<Option<SessionRecord>>;

    /// Record a hit against `key`. Returns `true` if the hit is within `limit` per
    /// `window_seconds`, or `false` when the caller is rate limited.
    async fn rate_limit_hit(
        &self,
        key: &str,
        limit: u32,
        window_seconds: i64,
        now: i64,
    ) -> StoreResult<bool>;
}
