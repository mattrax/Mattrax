//! OAuth authorization server records.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{Email, SessionId, Timestamp};

/// Where an OAuth client came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "kebab-case")]
pub enum OAuthClientSource {
    /// An official client built into Mattrax.
    BuiltIn,
    /// A Client ID Metadata Document client.
    Cimd,
    /// A dynamically registered RFC 7591 client.
    Dcr,
}

impl OAuthClientSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BuiltIn => "built-in",
            Self::Cimd => "cimd",
            Self::Dcr => "dcr",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "built-in" => Some(Self::BuiltIn),
            "cimd" => Some(Self::Cimd),
            "dcr" => Some(Self::Dcr),
            _ => None,
        }
    }
}

/// The state of an authorization-code or device-flow request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum OAuthRequestStatus {
    Pending,
    Approved,
    Denied,
    CodeIssued,
    Consumed,
}

impl OAuthRequestStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Denied => "denied",
            Self::CodeIssued => "code_issued",
            Self::Consumed => "consumed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "approved" => Some(Self::Approved),
            "denied" => Some(Self::Denied),
            "code_issued" => Some(Self::CodeIssued),
            "consumed" => Some(Self::Consumed),
            _ => None,
        }
    }
}

/// One pending or completed authorization request or device grant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OAuthRequestRecord {
    pub id: String,
    pub client_id: String,
    pub client_source: OAuthClientSource,
    /// JSON snapshot of the client metadata used for consent and tracing.
    pub client_snapshot: String,
    pub redirect_uri: Option<String>,
    pub scopes: String,
    pub pkce_challenge: Option<String>,
    pub state: Option<String>,
    /// The approving browser session.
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
    pub created_at: Timestamp,
    pub approved_at: Option<Timestamp>,
    pub consumed_at: Option<Timestamp>,
}

impl OAuthRequestRecord {
    /// Scopes split on whitespace.
    pub fn scope_list(&self) -> Vec<String> {
        self.scopes.split_whitespace().map(str::to_owned).collect()
    }
}

/// A new authorization request or device grant.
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

/// A dynamically registered public OAuth client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OAuthClientRecord {
    pub client_id: String,
    /// JSON metadata as registered.
    pub metadata: String,
    /// JSON array of exact redirect URIs.
    pub redirect_uris: String,
    pub registered_ip: Option<String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// A new dynamic OAuth client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewOAuthClient {
    pub client_id: String,
    pub metadata: String,
    pub redirect_uris: String,
    pub registered_ip: Option<String>,
    pub created_at: Timestamp,
}

/// A registered passkey for an account email.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasskeyRecord {
    pub credential_id: String,
    pub email: Email,
    pub public_key: Vec<u8>,
    pub sign_count: u64,
    pub transports: Option<String>,
    pub aaguid: Option<String>,
    pub name: String,
    pub created_at: Timestamp,
    pub last_used_at: Option<Timestamp>,
}

/// A new passkey.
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

/// Whether a session is a browser session or an OAuth grant session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    Browser,
    OAuth,
}

impl SessionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Browser => "browser",
            Self::OAuth => "oauth",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "browser" => Some(Self::Browser),
            "oauth" => Some(Self::OAuth),
            _ => None,
        }
    }
}

/// Who a session or token belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum SessionPrincipal {
    Account,
    User,
}

impl SessionPrincipal {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Account => "account",
            Self::User => "user",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "account" => Some(Self::Account),
            "user" => Some(Self::User),
            _ => None,
        }
    }
}
