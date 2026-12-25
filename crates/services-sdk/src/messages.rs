use std::collections::BTreeSet;

use mttx_domain::TenantId;
use serde::{Deserialize, Serialize};

pub const PING: &str = "ping";
pub const PONG: &str = "pong";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Challenge {
    pub nonce: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Auth {
    pub public_key: String,
    pub signature: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Handshake {
    Challenge(Challenge),
    Auth(Auth),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub origin: String,
    pub version: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantLimit {
    pub tenant_id: TenantId,
    pub limit: Option<u32>,
    pub version: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloReply {
    pub hosted: bool,
    pub claimed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim_url: Option<String>,
    pub limits: Vec<TenantLimit>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Narrowing {
    Subject(String),
    Email(String),
    EmailDomain(String),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PublishedEntry {
    #[serde(flatten)]
    pub narrowing: Narrowing,
    pub permissions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishedTenant {
    pub id: TenantId,
    pub name: String,
    pub deleted: bool,
    pub access: Vec<PublishedEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tenants {
    pub tenants: Vec<PublishedTenant>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApnsSign {
    pub tenant_id: TenantId,
    pub csr: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApnsSignReply {
    pub plist: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetLimit {
    pub tenant_id: TenantId,
    pub limit: Option<u32>,
    pub version: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Authorize {
    pub id_token: String,
    pub tenant_id: TenantId,
    pub permission: String,
    pub action: String,
}

impl std::fmt::Debug for Authorize {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Authorize")
            .field("tenant_id", &self.tenant_id)
            .field("permission", &self.permission)
            .field("action", &self.action)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizeReply {
    pub allowed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantUsage {
    pub tenant_id: TenantId,
    pub active_devices: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageReply {
    pub tenants: Vec<TenantUsage>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Empty {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "body", rename_all = "snake_case")]
pub enum ServerRequest {
    Hello(Hello),
    Tenants(Tenants),
    ApnsSign(ApnsSign),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RequestKind {
    Hello,
    Tenants,
    ApnsSign,
}

impl ServerRequest {
    pub fn kind(&self) -> RequestKind {
        match self {
            Self::Hello(_) => RequestKind::Hello,
            Self::Tenants(_) => RequestKind::Tenants,
            Self::ApnsSign(_) => RequestKind::ApnsSign,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "body", rename_all = "snake_case")]
pub enum CloudRequest {
    Authorize(Authorize),
    SetLimit(SetLimit),
    Usage(Usage),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestFrame<R> {
    pub id: String,
    #[serde(flatten)]
    pub request: R,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub code: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Ok(serde_json::Value),
    Error(ErrorBody),
}

impl Outcome {
    pub fn ok<T: Serialize>(body: &T) -> Result<Self, serde_json::Error> {
        serde_json::to_value(body).map(Self::Ok)
    }

    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Error(ErrorBody {
            code: code.into(),
            message: message.into(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResponseFrame {
    pub id: String,
    #[serde(flatten)]
    pub outcome: Outcome,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerInbound {
    Pong,
    Challenge(Challenge),
    Request(RequestFrame<CloudRequest>),
    Response(ResponseFrame),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloudInbound {
    Ping,
    Auth(Auth),
    Request(RequestFrame<ServerRequest>),
    Response(ResponseFrame),
}

#[derive(Debug)]
pub struct DecodeError(pub String);

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DecodeError {}

fn frame_shape(text: &str) -> Result<(serde_json::Value, Option<String>, bool), DecodeError> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|error| DecodeError(error.to_string()))?;
    let object = value
        .as_object()
        .ok_or_else(|| DecodeError("a frame is a JSON object".to_owned()))?;
    let kind = object
        .get("type")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let has_id = object.contains_key("id");
    Ok((value, kind, has_id))
}

fn from_value<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> Result<T, DecodeError> {
    serde_json::from_value(value).map_err(|error| DecodeError(error.to_string()))
}

pub fn decode_server_inbound(text: &str) -> Result<ServerInbound, DecodeError> {
    if text == PONG {
        return Ok(ServerInbound::Pong);
    }
    match frame_shape(text)? {
        (value, Some(kind), false) if kind == "challenge" => match from_value(value)? {
            Handshake::Challenge(challenge) => Ok(ServerInbound::Challenge(challenge)),
            Handshake::Auth(_) => Err(DecodeError("unexpected auth frame".to_owned())),
        },
        (value, Some(_), true) => from_value(value).map(ServerInbound::Request),
        (value, None, true) => from_value(value).map(ServerInbound::Response),
        _ => Err(DecodeError("unrecognised frame".to_owned())),
    }
}

pub fn decode_cloud_inbound(text: &str) -> Result<CloudInbound, DecodeError> {
    if text == PING {
        return Ok(CloudInbound::Ping);
    }
    match frame_shape(text)? {
        (value, Some(kind), false) if kind == "auth" => match from_value(value)? {
            Handshake::Auth(auth) => Ok(CloudInbound::Auth(auth)),
            Handshake::Challenge(_) => Err(DecodeError("unexpected challenge frame".to_owned())),
        },
        (value, Some(_), true) => from_value(value).map(CloudInbound::Request),
        (value, None, true) => from_value(value).map(CloudInbound::Response),
        _ => Err(DecodeError("unrecognised frame".to_owned())),
    }
}

pub fn encode<T: Serialize>(frame: &T) -> String {
    serde_json::to_string(frame).unwrap_or_else(|_| unreachable!("frames are plain JSON"))
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub email: String,
    pub email_verified: bool,
}

impl PublishedEntry {
    pub fn matches(&self, account: &Account) -> bool {
        let email = account
            .email_verified
            .then(|| account.email.to_ascii_lowercase());
        match &self.narrowing {
            Narrowing::Subject(subject) => *subject == account.id,
            Narrowing::Email(expected) => email.as_deref() == Some(expected.as_str()),
            Narrowing::EmailDomain(domain) => email
                .as_deref()
                .and_then(|email| email.rsplit_once('@'))
                .is_some_and(|(_, email_domain)| email_domain == domain),
        }
    }
}

pub fn account_permissions(access: &[PublishedEntry], account: &Account) -> BTreeSet<String> {
    access
        .iter()
        .filter(|entry| entry.matches(account))
        .flat_map(|entry| entry.permissions.iter().cloned())
        .collect()
}
