use async_trait::async_trait;
use std::fmt;
pub const LINK_STATE_PENDING: &str = "pending";
pub const LINK_STATE_SIGNED: &str = "signed";
pub const LINK_STATE_EXPIRED: &str = "expired";
pub const LINK_STATE_DENIED: &str = "denied";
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
macro_rules! store_records {
    ($($name:ident; $($field:ident: $ty:ty),*;)*) => {
        $(
            #[derive(Clone, Debug, PartialEq, Eq)]
            pub struct $name { $(pub $field: $ty),* }
        )*
    };
}
store_records!(
    NewLink; id: String, csr_der: Vec<u8>, csr_sha256: String, tenant_name: String, server_origin: String, poll_token_hash: String, state: String, created_at: i64, expires_at: i64;
    LinkRecord; id: String, csr_der: Vec<u8>, csr_sha256: String, tenant_name: String, server_origin: String, poll_token_hash: String, state: String, plist: Option<Vec<u8>>, verified_email: Option<String>, created_at: i64, expires_at: i64, signed_at: Option<i64>;
    NewCode; id: String, link_id: String, email: String, code_hash: String, created_at: i64, expires_at: i64;
    CodeRecord; id: String, link_id: String, email: String, code_hash: String, attempts: u32, created_at: i64, expires_at: i64, consumed_at: Option<i64>;
    NewSession; token_hash: String, link_id: String, email: String, created_at: i64, expires_at: i64;
    SessionRecord; token_hash: String, link_id: String, email: String, created_at: i64, expires_at: i64;
);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyOutcome {
    Ok,
    Wrong { attempts_left: u32 },
    Gone,
}
pub type StoreResult<T> = Result<T, StoreError>;
#[async_trait(?Send)]
pub trait ApnsLinkStore: Send + Sync {
    async fn link_create(&self, link: NewLink) -> StoreResult<()>;
    async fn link_get(&self, id: &str) -> StoreResult<Option<LinkRecord>>;
    async fn link_set_state(
        &self,
        id: &str,
        state: &str,
        plist: Option<&[u8]>,
        now: i64,
    ) -> StoreResult<()>;
    async fn link_set_verified_email(&self, id: &str, email: &str) -> StoreResult<()>;
    async fn code_create(&self, code: NewCode) -> StoreResult<()>;
    async fn code_invalidate(&self, link_id: &str, email: &str, now: i64) -> StoreResult<()>;
    async fn code_verify(
        &self,
        link_id: &str,
        email: &str,
        code_hash: &str,
        now: i64,
    ) -> StoreResult<VerifyOutcome>;
    async fn session_create(&self, session: NewSession) -> StoreResult<()>;
    async fn session_get(&self, token_hash: &str) -> StoreResult<Option<SessionRecord>>;
    async fn rate_limit_hit(
        &self,
        key: &str,
        limit: u32,
        window_seconds: i64,
        now: i64,
    ) -> StoreResult<bool>;
}
