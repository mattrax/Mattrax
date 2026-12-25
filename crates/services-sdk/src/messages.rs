use mttx_domain::TenantId;
use serde::{Deserialize, Serialize};

pub const PING: &str = "ping";
pub const PONG: &str = "pong";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub origin: String,
    pub version: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloReply {
    #[serde(default)]
    pub hosted: bool,
    /// The secret the server authenticates with as Mattrax SSO client `client_id` = its key ID.
    pub client_secret: String,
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
pub struct Usage {
    pub tenant_id: TenantId,
    pub active_devices: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostedAllowance {
    pub allowed_devices: Option<u32>,
    pub free_devices: u32,
    pub valid_until: i64,
}

impl HostedAllowance {
    pub fn valid_at(&self, now: i64) -> bool {
        now < self.valid_until
    }

    pub fn admits(&self, active_devices: u32) -> bool {
        self.allowed_devices
            .is_none_or(|allowed| active_devices < allowed)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "AllowanceFields", into = "AllowanceFields")]
pub enum Allowance {
    #[default]
    Unlimited,
    Hosted(HostedAllowance),
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
struct AllowanceFields {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    allowed_devices: Option<Option<u32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    free_devices: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    valid_until: Option<i64>,
}

impl TryFrom<AllowanceFields> for Allowance {
    type Error = &'static str;

    fn try_from(fields: AllowanceFields) -> Result<Self, Self::Error> {
        match (
            fields.allowed_devices.flatten(),
            fields.free_devices,
            fields.valid_until,
        ) {
            (None, None, None) => Ok(Self::Unlimited),
            (allowed_devices, Some(free_devices), Some(valid_until)) => {
                Ok(Self::Hosted(HostedAllowance {
                    allowed_devices,
                    free_devices,
                    valid_until,
                }))
            }
            _ => Err("a hosted allowance has free_devices and valid_until"),
        }
    }
}

impl From<Allowance> for AllowanceFields {
    fn from(allowance: Allowance) -> Self {
        match allowance {
            Allowance::Unlimited => Self::default(),
            Allowance::Hosted(hosted) => Self {
                allowed_devices: Some(hosted.allowed_devices),
                free_devices: Some(hosted.free_devices),
                valid_until: Some(hosted.valid_until),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Purged {
    pub tenant_id: TenantId,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub sub: String,
    pub email: String,
    pub email_verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessRequest {
    pub account: Account,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TenantAccess {
    pub tenant_id: TenantId,
    pub name: String,
    pub permissions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessReply {
    pub tenants: Vec<TenantAccess>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Empty {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "body", rename_all = "snake_case")]
pub enum ServerRequest {
    Hello(Hello),
    Usage(Usage),
    Purged(Purged),
    ApnsSign(ApnsSign),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "body", rename_all = "snake_case")]
pub enum CloudRequest {
    Access(AccessRequest),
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
    Request(RequestFrame<CloudRequest>),
    Response(ResponseFrame),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloudInbound {
    Ping,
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

fn frame_shape(text: &str) -> Result<(serde_json::Value, bool), DecodeError> {
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|error| DecodeError(error.to_string()))?;
    let object = value
        .as_object()
        .ok_or_else(|| DecodeError("a frame is a JSON object".to_owned()))?;
    if !object.contains_key("id") {
        return Err(DecodeError("a frame has an id".to_owned()));
    }
    let request = object.contains_key("type");
    Ok((value, request))
}

fn from_value<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> Result<T, DecodeError> {
    serde_json::from_value(value).map_err(|error| DecodeError(error.to_string()))
}

pub fn decode_server_inbound(text: &str) -> Result<ServerInbound, DecodeError> {
    if text == PONG {
        return Ok(ServerInbound::Pong);
    }
    match frame_shape(text)? {
        (value, true) => from_value(value).map(ServerInbound::Request),
        (value, false) => from_value(value).map(ServerInbound::Response),
    }
}

pub fn decode_cloud_inbound(text: &str) -> Result<CloudInbound, DecodeError> {
    if text == PING {
        return Ok(CloudInbound::Ping);
    }
    match frame_shape(text)? {
        (value, true) => from_value(value).map(CloudInbound::Request),
        (value, false) => from_value(value).map(CloudInbound::Response),
    }
}

pub fn encode<T: Serialize>(frame: &T) -> String {
    serde_json::to_string(frame).unwrap_or_else(|_| unreachable!("frames are plain JSON"))
}
