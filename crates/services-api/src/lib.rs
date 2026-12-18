use serde::{Deserialize, Serialize};
pub const CF_CONNECTING_IP_HEADER: &str = "cf-connecting-ip";
pub const POLL_TOKEN_QUERY: &str = "poll_token";
macro_rules! api_struct {
    ($($name:ident; $($field:ident: $ty:ty),*;)*) => {
        $(
            #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
            pub struct $name { $(pub $field: $ty),* }
        )*
    };
}
api_struct!(
    CreateLinkRequest; csr_der: String, tenant_name: String, server_origin: String;
    CreateLinkResponse; link_id: String, poll_token: String, verification_url: String, expires_at: i64;
    SendEmailRequest; email: String, turnstile_token: String;
    SendEmailResponse; ok: bool, expires_at: i64;
    VerifyCodeRequest; email: String, code: String, turnstile_token: String;
    VerifyCodeResponse; session_token: String, expires_at: i64;
    ApproveRequest; session_token: String;
    ApproveResponse; state: String;
    LinkStatusResponse; id: String, state: String, tenant_name: String, server_origin: String, csr_fingerprint: String, verified_email: Option<String>, expires_at: i64, plist: Option<String>;
    ErrorResponse; code: String, message: String;
);
impl ErrorResponse {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}
