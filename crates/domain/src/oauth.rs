use crate::{Email, SessionId, Timestamp};
use serde::{Deserialize, Serialize};
use specta::Type;
macro_rules! string_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        pub enum $name {
            $($variant),+
        }
        impl $name {
            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }
            pub fn parse(value: &str) -> Option<Self> {
                match value {
                    $($text => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }
    };
}
string_enum! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
    #[serde(rename_all = "kebab-case")]
    OAuthClientSource {
        BuiltIn => "built-in",
        Cimd => "cimd",
        Dcr => "dcr",
    }
}
string_enum! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
    #[serde(rename_all = "snake_case")]
    OAuthRequestStatus {
        Pending => "pending",
        Approved => "approved",
        Denied => "denied",
        CodeIssued => "code_issued",
        Consumed => "consumed",
    }
}
macro_rules! records {
    ($($name:ident; $($field:ident: $ty:ty),*;)*) => {
        $(
            #[derive(Clone, Debug, PartialEq, Eq)]
            pub struct $name { $(pub $field: $ty),* }
        )*
    };
}
records!(
    OAuthRequestRecord; id: String, client_id: String, client_source: OAuthClientSource, client_snapshot: String, redirect_uri: Option<String>, scopes: String, pkce_challenge: Option<String>, state: Option<String>, session_id: Option<SessionId>, approved_by: Option<Email>, status: OAuthRequestStatus, code_hash: Option<Vec<u8>>, code_expires_at: Option<Timestamp>, device_code_hash: Option<Vec<u8>>, user_code: Option<String>, poll_interval: Option<i64>, last_polled_at: Option<Timestamp>, issued_session_id: Option<SessionId>, expires_at: Timestamp;
    NewOAuthRequest; id: String, client_id: String, client_source: OAuthClientSource, client_snapshot: String, redirect_uri: Option<String>, scopes: String, pkce_challenge: Option<String>, state: Option<String>, device_code_hash: Option<[u8; 32]>, user_code: Option<String>, poll_interval: Option<i64>, expires_at: Timestamp, created_at: Timestamp;
    OAuthClientRecord; client_id: String, metadata: String, redirect_uris: String;
    NewOAuthClient; client_id: String, metadata: String, redirect_uris: String, registered_ip: Option<String>, created_at: Timestamp;
    PasskeyRecord; credential_id: String, email: Email, public_key: Vec<u8>, sign_count: u64, transports: Option<String>;
    NewPasskey; credential_id: String, email: Email, public_key: Vec<u8>, sign_count: u64, transports: Option<String>, aaguid: Option<String>, name: String, created_at: Timestamp;
);
impl OAuthRequestRecord {
    pub fn scope_list(&self) -> Vec<String> {
        self.scopes.split_whitespace().map(str::to_owned).collect()
    }
}
string_enum! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
    #[serde(rename_all = "snake_case")]
    SessionKind {
        Browser => "browser",
        OAuth => "oauth",
    }
}
string_enum! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
    #[serde(rename_all = "snake_case")]
    SessionPrincipal {
        Account => "account",
        User => "user",
    }
}
