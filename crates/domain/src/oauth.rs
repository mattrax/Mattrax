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

impl OAuthRequestStatus {
    /// Terminal statuses never accept further transitions.
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Denied | Self::Consumed)
    }

    pub const fn can_be_approved(self) -> bool {
        matches!(self, Self::Pending)
    }

    pub const fn can_be_consumed(self) -> bool {
        matches!(self, Self::Approved | Self::CodeIssued)
    }

    pub const fn accepts_authorization_code(self) -> bool {
        matches!(self, Self::CodeIssued)
    }

    pub const fn accepts_device_code(self) -> bool {
        matches!(self, Self::Approved)
    }

    /// Target status after approval: issuing a code moves to `CodeIssued`,
    /// while a device approval moves directly to `Approved`.
    pub const fn approved_status(has_code: bool) -> Self {
        if has_code {
            Self::CodeIssued
        } else {
            Self::Approved
        }
    }

    pub const fn after_approval(self, has_code: bool) -> Option<Self> {
        if self.can_be_approved() {
            Some(Self::approved_status(has_code))
        } else {
            None
        }
    }

    pub const fn after_denial(self) -> Option<Self> {
        if self.can_be_approved() {
            Some(Self::Denied)
        } else {
            None
        }
    }

    pub const fn after_consume(self) -> Option<Self> {
        if self.can_be_consumed() {
            Some(Self::Consumed)
        } else {
            None
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oauth_request_status_transitions_only_follow_declared_edges() {
        let all = [
            OAuthRequestStatus::Pending,
            OAuthRequestStatus::Approved,
            OAuthRequestStatus::Denied,
            OAuthRequestStatus::CodeIssued,
            OAuthRequestStatus::Consumed,
        ];
        for status in all {
            assert_eq!(OAuthRequestStatus::parse(status.as_str()), Some(status));
            assert_eq!(
                status.after_approval(false),
                (status == OAuthRequestStatus::Pending).then_some(OAuthRequestStatus::Approved)
            );
            assert_eq!(
                status.after_approval(true),
                (status == OAuthRequestStatus::Pending).then_some(OAuthRequestStatus::CodeIssued)
            );
            assert_eq!(
                status.after_denial(),
                (status == OAuthRequestStatus::Pending).then_some(OAuthRequestStatus::Denied)
            );
            assert_eq!(
                status.after_consume(),
                matches!(
                    status,
                    OAuthRequestStatus::Approved | OAuthRequestStatus::CodeIssued
                )
                .then_some(OAuthRequestStatus::Consumed)
            );
            assert_eq!(
                status.is_terminal(),
                matches!(
                    status,
                    OAuthRequestStatus::Denied | OAuthRequestStatus::Consumed
                )
            );
        }
    }
}
