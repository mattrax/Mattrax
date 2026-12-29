//! Wire types for Apple MDM check-in, commands, declarative management and
//! enrollment profiles.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Message types this server handles; any other is decoded as `Unknown`.
const HANDLED_CHECKIN_TYPES: [&str; 8] = [
    "Authenticate",
    "UserAuthenticate",
    "CheckOut",
    "GetToken",
    "TokenUpdate",
    "DeclarativeManagement",
    "GetBootstrapToken",
    "SetBootstrapToken",
];

/// A check-in request sent by an Apple device.
#[derive(Debug, Deserialize)]
#[serde(tag = "MessageType")]
pub enum CheckinRequest {
    /// https://developer.apple.com/documentation/devicemanagement/authenticaterequest
    #[serde(rename = "Authenticate")]
    Authenticate(CheckinRequestAuthenticate),
    #[serde(rename = "UserAuthenticate")]
    UserAuthenticate(CheckinRequestUserAuthenticate),
    #[serde(rename = "CheckOut")]
    CheckOut(CheckinRequestCheckOut),
    #[serde(rename = "GetToken")]
    GetToken(CheckinRequestGetToken),
    #[serde(rename = "TokenUpdate")]
    TokenUpdate(CheckinRequestTokenUpdate),
    #[serde(rename = "DeclarativeManagement")]
    DeclarativeManagement(CheckinRequestDeclarativeManagement),
    #[serde(rename = "GetBootstrapToken")]
    GetBootstrapToken(CheckinRequestGetBootstrapToken),
    #[serde(rename = "SetBootstrapToken")]
    SetBootstrapToken(CheckinRequestSetBootstrapToken),
    #[serde(skip_deserializing)]
    Unknown(plist::Value),
}

impl CheckinRequest {
    /// Decodes a check-in plist. A handled message type whose fields do not
    /// decode is an error; only an unhandled type becomes `Unknown`.
    pub fn from_plist(bytes: &[u8]) -> Result<Self, plist::Error> {
        let value: plist::Value = plist::from_bytes(bytes)?;
        let message_type = value
            .as_dictionary()
            .and_then(|dict| dict.get("MessageType"))
            .and_then(plist::Value::as_string);
        match message_type {
            Some(message_type) if HANDLED_CHECKIN_TYPES.contains(&message_type) => {
                plist::from_value(&value)
            }
            _ => Ok(Self::Unknown(value)),
        }
    }

    /// The UDID the device claims, if the message type carries one.
    pub fn udid(&self) -> Option<&str> {
        match self {
            Self::Authenticate(message) => message.udid.as_deref(),
            Self::UserAuthenticate(message) => Some(&message.udid),
            Self::CheckOut(message) => Some(&message.udid),
            Self::GetToken(message) => Some(&message.udid),
            Self::TokenUpdate(message) => Some(&message.udid),
            Self::DeclarativeManagement(message) => Some(&message.udid),
            Self::GetBootstrapToken(_) | Self::SetBootstrapToken(_) => None,
            Self::Unknown(message) => message
                .as_dictionary()
                .and_then(|dict| dict.get("UDID"))
                .and_then(plist::Value::as_string),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CheckinRequestAuthenticate {
    #[serde(rename = "DeviceName", default)]
    pub device_name: Option<String>,
    #[serde(rename = "ModelName", default)]
    pub model_name: Option<String>,
    #[serde(rename = "Model", default)]
    pub model: Option<String>,
    #[serde(rename = "Topic", default)]
    pub topic: Option<String>,
    #[serde(rename = "UDID", default)]
    pub udid: Option<String>,
    #[serde(rename = "EnrollmentID", default)]
    pub enrollment_id: Option<String>,
    #[serde(rename = "OSVersion", default)]
    pub os_version: Option<String>,
    #[serde(rename = "BuildVersion", default)]
    pub build_version: Option<String>,
    #[serde(rename = "ProductName", default)]
    pub product_name: Option<String>,
    #[serde(rename = "SerialNumber", default)]
    pub serial_number: Option<String>,
    #[serde(rename = "IMEI", default)]
    pub imei: Option<String>,
    #[serde(rename = "MEID", default)]
    pub meid: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CheckinRequestUserAuthenticate {
    #[serde(rename = "UDID")]
    pub udid: String,
    #[serde(rename = "UserID", default)]
    pub user_id: String,
    #[serde(rename = "DigestResponse", default)]
    pub digest_response: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CheckinRequestCheckOut {
    #[serde(rename = "Topic", default)]
    pub topic: String,
    #[serde(rename = "UDID")]
    pub udid: String,
    #[serde(rename = "EnrollmentID", default)]
    pub enrollment_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CheckinRequestGetToken {
    #[serde(rename = "TokenServiceType", default)]
    pub token_service_type: String,
    #[serde(rename = "TokenParameters", default)]
    pub token_parameters: Option<serde_json::Value>,
    #[serde(rename = "UDID")]
    pub udid: String,
    #[serde(rename = "EnrollmentID", default)]
    pub enrollment_id: Option<String>,
    #[serde(rename = "EnrollmentUserID", default)]
    pub enrollment_user_id: Option<String>,
    #[serde(rename = "UserShortName", default)]
    pub user_short_name: Option<String>,
    #[serde(rename = "UserID", default)]
    pub user_id: Option<String>,
    #[serde(rename = "UserLongName", default)]
    pub user_long_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CheckinRequestTokenUpdate {
    #[serde(rename = "NotOnConsole", default)]
    pub not_on_console: Option<bool>,
    #[serde(rename = "Topic", default)]
    pub topic: String,
    #[serde(rename = "UDID")]
    pub udid: String,
    #[serde(rename = "EnrollmentID", default)]
    pub enrollment_id: Option<String>,
    #[serde(rename = "EnrollmentUserID", default)]
    pub enrollment_user_id: Option<String>,
    #[serde(rename = "UserShortName", default)]
    pub user_short_name: Option<String>,
    #[serde(rename = "UserID", default)]
    pub user_id: Option<String>,
    #[serde(rename = "UserLongName", default)]
    pub user_long_name: Option<String>,
    #[serde(rename = "Token")]
    pub token: plist::Data,
    #[serde(rename = "PushMagic", default)]
    pub push_magic: String,
    #[serde(rename = "UnlockToken", default)]
    pub unlock_token: Option<plist::Data>,
    #[serde(rename = "AwaitingConfiguration", default)]
    pub awaiting_configuration: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CheckinRequestDeclarativeManagement {
    #[serde(rename = "Endpoint", default)]
    pub endpoint: String,
    #[serde(rename = "Data", default)]
    pub data: Option<plist::Data>,
    #[serde(rename = "UDID")]
    pub udid: String,
    #[serde(rename = "EnrollmentID", default)]
    pub enrollment_id: Option<String>,
    #[serde(rename = "EnrollmentUserID", default)]
    pub enrollment_user_id: Option<String>,
    #[serde(rename = "UserShortName", default)]
    pub user_short_name: Option<String>,
    #[serde(rename = "UserID", default)]
    pub user_id: Option<String>,
    #[serde(rename = "UserLongName", default)]
    pub user_long_name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CheckinRequestGetBootstrapToken {
    #[serde(rename = "AwaitingConfiguration", default)]
    pub awaiting_configuration: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CheckinRequestSetBootstrapToken {
    #[serde(rename = "BootstrapToken", default)]
    pub bootstrap_token: Option<plist::Data>,
    #[serde(rename = "AwaitingConfiguration", default)]
    pub awaiting_configuration: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct CommandResults {
    #[serde(rename = "UDID", default)]
    pub udid: Option<String>,
    #[serde(rename = "UserID", default)]
    pub user_id: Option<String>,
    #[serde(rename = "UserShortName", default)]
    pub user_short_name: Option<String>,
    #[serde(rename = "UserLongName", default)]
    pub user_long_name: Option<String>,
    #[serde(rename = "EnrollmentID", default)]
    pub enrollment_id: Option<String>,
    #[serde(rename = "EnrollmentUserID", default)]
    pub enrollment_user_id: Option<String>,
    #[serde(default, rename = "CommandUUID")]
    pub command_uuid: Option<String>,
    #[serde(rename = "Status", default)]
    pub status: String,
    #[serde(default, rename = "ErrorChain")]
    pub error_chain: Vec<ErrorChain>,
    #[serde(default, rename = "QueryResponses")]
    pub query_responses: Option<BTreeMap<String, plist::Value>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ErrorChain {
    #[serde(rename = "ErrorCode", default)]
    pub error_code: usize,
    #[serde(rename = "ErrorDomain", default)]
    pub error_domain: String,
    #[serde(rename = "LocalizedDescription", default)]
    pub localized_description: String,
    #[serde(rename = "USEnglishDescription", default)]
    pub us_english_description: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Command {
    #[serde(rename = "CommandUUID")]
    pub command_uuid: String,
    #[serde(rename = "Command")]
    pub command: CommandCommand,
}

#[derive(Debug, Clone, Serialize)]
pub struct CommandCommand {
    #[serde(rename = "RequestType")]
    pub request_type: String,
    #[serde(
        rename = "Data",
        skip_serializing_if = "Option::is_none",
        serialize_with = "serialize_data"
    )]
    pub data: Option<plist::Data>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, plist::Value>,
}

/// Serialize `Data` as a plain plist `<data>`. `#[serde(flatten)]` turns the
/// struct into a map, and the plist serializer then writes an `Option` in a
/// map as a `{"Some": ...}` dictionary, which devices reject.
fn serialize_data<S: serde::Serializer>(
    data: &Option<plist::Data>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match data {
        Some(data) => data.serialize(serializer),
        None => serializer.serialize_none(),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct BootstrapToken {
    #[serde(rename = "BootstrapToken")]
    pub bootstrap_token: plist::Data,
}

pub const EMPTY_DIGEST_CHALLENGE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>DigestChallenge</key>
	<string></string>
</dict>
</plist>"#;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManifestDeclaration {
    #[serde(rename = "Identifier")]
    pub identifier: String,
    #[serde(rename = "ServerToken")]
    pub server_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TokensResponse {
    #[serde(rename = "SyncTokens")]
    pub sync_tokens: SynchronizationTokens,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SynchronizationTokens {
    #[serde(rename = "DeclarationsToken")]
    pub declarations_token: String,
    #[serde(rename = "Timestamp")]
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DeclarationResponse {
    #[serde(rename = "Identifier")]
    pub identifier: String,
    #[serde(rename = "ServerToken")]
    pub server_token: String,
    #[serde(rename = "Type")]
    pub ty: String,
    #[serde(rename = "Payload")]
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeclarationItemsResponse {
    #[serde(rename = "DeclarationsToken")]
    pub declarations_token: String,
    #[serde(rename = "Declarations")]
    pub declarations: ManifestDeclarationItems,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManifestDeclarationItems {
    #[serde(rename = "Activations")]
    pub activations: Vec<ManifestDeclaration>,
    #[serde(rename = "Assets")]
    pub assets: Vec<ManifestDeclaration>,
    #[serde(rename = "Configurations")]
    pub configurations: Vec<ManifestDeclaration>,
    #[serde(rename = "Management")]
    pub management: Vec<ManifestDeclaration>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StatusReport {
    #[serde(rename = "Errors", default)]
    pub errors: Vec<StatusReportError>,
    #[serde(default, rename = "FullReport")]
    pub full_report: Option<bool>,
    #[serde(rename = "StatusItems", default)]
    pub status_items: BTreeMap<String, plist::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StatusReportError {
    #[serde(default, rename = "Reasons")]
    pub reasons: Vec<StatusReason>,
    #[serde(rename = "StatusItem", default)]
    pub status_item: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StatusReason {
    #[serde(rename = "Code", default)]
    pub code: String,
    #[serde(default, rename = "Description")]
    pub description: Option<String>,
    #[serde(default, rename = "Details")]
    pub details: Option<plist::Value>,
}

pub const ENROLLMENT_PROFILE_IDENTIFIER: &str = "app.mattrax.profile";
pub const ENROLLMENT_PROFILE_UUID: &str = "0B4C979A-B8B6-449B-BD64-E58EF7EF12C2";
pub const ENROLLMENT_SCEP_PAYLOAD_IDENTIFIER: &str = "app.mattrax.scep";
pub const ENROLLMENT_SCEP_PAYLOAD_UUID: &str = "37F7D025-54D5-450C-8B57-B983C775B8BD";
pub const ENROLLMENT_MDM_PAYLOAD_IDENTIFIER: &str = "app.mattrax.mdm";
pub const ENROLLMENT_MDM_PAYLOAD_UUID: &str = "277F369E-0E62-49C7-8337-D124773E035A";

pub const PROFILE_SERVICE_IDENTIFIER: &str = "app.mattrax.profile-service";
pub const PROFILE_SERVICE_UUID: &str = "5E0B3C2A-9F41-4D6B-8E0A-7C1D2B3F4A51";

/// Attributes a device reports to the Profile Service, signed with its Apple
/// device identity.
pub const PROFILE_SERVICE_ATTRIBUTES: &[&str] = &["UDID", "SERIAL", "PRODUCT", "VERSION"];

/// Parameters for the Profile Service profile served by an enrollment link.
#[derive(Debug, Clone)]
pub struct ProfileServiceParams {
    pub organization: String,
    /// Where the device posts its signed attributes.
    pub url: String,
    /// Returned by the device as `CHALLENGE` in its signed attributes.
    pub challenge: String,
}

/// Build the unsigned Profile Service profile. Installing it makes the device
/// post its signed attributes to `url` and install the profile it gets back.
pub fn profile_service_plist(params: &ProfileServiceParams) -> Result<Vec<u8>, String> {
    let profile = serde_json::json!({
        "PayloadDisplayName": params.organization,
        "PayloadDescription": "Enrolls this device in device management.",
        "PayloadIdentifier": PROFILE_SERVICE_IDENTIFIER,
        "PayloadType": "Profile Service",
        "PayloadUUID": PROFILE_SERVICE_UUID,
        "PayloadVersion": 1,
        "PayloadContent": {
            "URL": params.url,
            "DeviceAttributes": PROFILE_SERVICE_ATTRIBUTES,
            "Challenge": params.challenge,
        },
    });
    let mut plist = Vec::new();
    plist::to_writer_xml(&mut plist, &profile)
        .map_err(|error| format!("could not encode profile service plist: {error}"))?;
    Ok(plist)
}

/// The attributes a device posts to the Profile Service.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ProfileServiceAttributes {
    #[serde(rename = "UDID", default)]
    pub udid: Option<String>,
    #[serde(rename = "SERIAL", default)]
    pub serial: Option<String>,
    #[serde(rename = "PRODUCT", default)]
    pub product: Option<String>,
    #[serde(rename = "VERSION", default)]
    pub version: Option<String>,
    #[serde(rename = "CHALLENGE", default)]
    pub challenge: Option<String>,
}

/// Parameters for the signed Apple enrollment profile.
#[derive(Debug, Clone)]
pub struct EnrollmentProfileParams {
    pub organization: String,
    pub server_url: String,
    pub topic: String,
    pub scep_url: String,
    pub scep_challenge: String,
}

/// Build the unsigned enrollment profile plist containing the SCEP and MDM
/// payloads. The server signs it with the tenant CA.
pub fn enrollment_profile_plist(params: &EnrollmentProfileParams) -> Result<Vec<u8>, String> {
    let scep = serde_json::json!({
        "PayloadType": "com.apple.security.scep",
        "PayloadIdentifier": ENROLLMENT_SCEP_PAYLOAD_IDENTIFIER,
        "PayloadUUID": ENROLLMENT_SCEP_PAYLOAD_UUID,
        "PayloadVersion": 1,
        "Key Type": "RSA",
        "Challenge": params.scep_challenge,
        "Key Usage": 5,
        "Keysize": 2048,
        "URL": params.scep_url,
        "Subject": [[["C", "mattrax.app"]]],
    });
    let mdm = serde_json::json!({
        "PayloadType": "com.apple.mdm",
        "PayloadIdentifier": ENROLLMENT_MDM_PAYLOAD_IDENTIFIER,
        "PayloadUUID": ENROLLMENT_MDM_PAYLOAD_UUID,
        "PayloadVersion": 1,
        "AccessRights": 8191,
        "CheckOutWhenRemoved": true,
        "IdentityCertificateUUID": ENROLLMENT_SCEP_PAYLOAD_UUID,
        "ServerCapabilities": [
            "com.apple.mdm.per-user-connections",
            "com.apple.mdm.bootstraptoken",
            "com.apple.mdm.token",
        ],
        "ServerURL": params.server_url,
        "SignMessage": true,
        "Topic": params.topic,
    });
    let profile = serde_json::json!({
        "PayloadDisplayName": params.organization,
        "PayloadIdentifier": ENROLLMENT_PROFILE_IDENTIFIER,
        "PayloadType": "Configuration",
        "PayloadUUID": ENROLLMENT_PROFILE_UUID,
        "PayloadVersion": 1,
        "PayloadContent": [scep, mdm],
    });
    let mut plist = Vec::new();
    plist::to_writer_xml(&mut plist, &profile)
        .map_err(|error| format!("could not encode profile plist: {error}"))?;
    Ok(plist)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn command_data_is_written_as_plist_data_next_to_extra_keys() {
        let mut extra = BTreeMap::new();
        extra.insert(
            "Identifier".to_owned(),
            plist::Value::String("x".to_owned()),
        );
        let command = Command {
            command_uuid: "cmd-1".to_owned(),
            command: CommandCommand {
                request_type: "DeclarativeManagement".to_owned(),
                data: Some(plist::Data::new(b"{}".to_vec())),
                extra,
            },
        };
        let mut xml = Vec::new();
        plist::to_writer_xml(&mut xml, &command).unwrap();

        let value: plist::Value = plist::from_bytes(&xml).unwrap();
        let inner = value
            .as_dictionary()
            .and_then(|dict| dict.get("Command"))
            .and_then(plist::Value::as_dictionary)
            .unwrap();
        assert_eq!(
            inner.get("Data").and_then(plist::Value::as_data),
            Some(b"{}".as_slice())
        );
        assert_eq!(
            inner.get("Identifier").and_then(plist::Value::as_string),
            Some("x")
        );
    }
}
