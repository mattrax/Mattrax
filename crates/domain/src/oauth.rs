//! OAuth authorization server records.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{Email, SessionId, Timestamp};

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OAuthRequestRecord {
    pub id: String,
    pub client_id: String,
    pub client_source: OAuthClientSource,
    pub client_snapshot: String,
    pub redirect_uri: Option<String>,
    pub scopes: String,
    pub pkce_challenge: Option<String>,
    pub state: Option<String>,
    pub session_id: Option<SessionId>,
    pub approved_by: Option<Email>,
    pub status: OAuthRequestStatus,
    pub code_hash: Option<Vec<u8>>,
    pub code_expires_at: Option<Timestamp>,
    pub device_code_hash: Option<Vec<u8>>,
    pub user_code: Option<String>,
    pub poll_interval: Option<i64>,
    pub last_polled_at: Option<Timestamp>,
    pub issued_session_id: Option<SessionId>,
    pub expires_at: Timestamp,
}

impl OAuthRequestRecord {
    pub fn scope_list(&self) -> Vec<String> {
        self.scopes.split_whitespace().map(str::to_owned).collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewOAuthRequest {
    pub id: String,
    pub client_id: String,
    pub client_source: OAuthClientSource,
    pub client_snapshot: String,
    pub redirect_uri: Option<String>,
    pub scopes: String,
    pub pkce_challenge: Option<String>,
    pub state: Option<String>,
    pub device_code_hash: Option<[u8; 32]>,
    pub user_code: Option<String>,
    pub poll_interval: Option<i64>,
    pub expires_at: Timestamp,
    pub created_at: Timestamp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OAuthClientRecord {
    pub client_id: String,
    pub metadata: String,
    pub redirect_uris: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewOAuthClient {
    pub client_id: String,
    pub metadata: String,
    pub redirect_uris: String,
    pub registered_ip: Option<String>,
    pub created_at: Timestamp,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasskeyRecord {
    pub credential_id: String,
    pub email: Email,
    pub public_key: Vec<u8>,
    pub sign_count: u64,
    pub transports: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewPasskey {
    pub credential_id: String,
    pub email: Email,
    pub public_key: Vec<u8>,
    pub sign_count: u64,
    pub transports: Option<String>,
    pub aaguid: Option<String>,
    pub name: String,
    pub created_at: Timestamp,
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
