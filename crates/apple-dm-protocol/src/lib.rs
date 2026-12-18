use serde::{Deserialize, Serialize};
use std::collections::HashMap;
#[derive(Debug, Deserialize)]
#[serde(tag = "MessageType")]
pub enum CheckinRequest {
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
    #[serde(untagged)]
    Unknown(serde_json::Value),
}
impl CheckinRequest {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Authenticate(_) => "Authenticate",
            Self::UserAuthenticate(_) => "UserAuthenticate",
            Self::CheckOut(_) => "CheckOut",
            Self::GetToken(_) => "GetToken",
            Self::TokenUpdate(_) => "TokenUpdate",
            Self::DeclarativeManagement(_) => "DeclarativeManagement",
            Self::GetBootstrapToken(_) => "GetBootstrapToken",
            Self::SetBootstrapToken(_) => "SetBootstrapToken",
            Self::Unknown(_) => "Unknown",
        }
    }
}
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CheckinRequestAuthenticate {
    pub device_name: Option<String>,
    pub model_name: Option<String>,
    pub model: Option<String>,
    pub topic: Option<String>,
    #[serde(rename = "UDID")]
    pub udid: Option<String>,
    #[serde(rename = "EnrollmentID")]
    pub enrollment_id: Option<String>,
    #[serde(rename = "OSVersion")]
    pub os_version: Option<String>,
    pub build_version: Option<String>,
    pub product_name: Option<String>,
    pub serial_number: Option<String>,
    #[serde(rename = "IMEI")]
    pub imei: Option<String>,
    #[serde(rename = "MEID")]
    pub meid: Option<String>,
}
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CheckinRequestUserAuthenticate {
    #[serde(rename = "UDID")]
    pub udid: String,
    #[serde(rename = "UserID")]
    pub user_id: String,
    pub digest_response: String,
}
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CheckinRequestCheckOut {
    pub topic: String,
    #[serde(rename = "UDID")]
    pub udid: String,
    #[serde(rename = "EnrollmentID")]
    pub enrollment_id: Option<String>,
}
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CheckinRequestGetToken {
    pub token_service_type: String,
    pub token_parameters: Option<serde_json::Value>,
    #[serde(rename = "UDID")]
    pub udid: String,
    #[serde(rename = "EnrollmentID")]
    pub enrollment_id: Option<String>,
    #[serde(rename = "EnrollmentUserID")]
    pub enrollment_user_id: Option<String>,
    pub user_short_name: Option<String>,
    #[serde(rename = "UserID")]
    pub user_id: Option<String>,
    pub user_long_name: Option<String>,
}
#[derive(Debug, Clone, Deserialize)]
pub struct CheckinRequestTokenUpdate {
    #[serde(rename = "NotOnConsole", default)]
    pub not_on_console: Option<bool>,
    #[serde(rename = "Topic", default)]
    pub topic: String,
    #[serde(rename = "UDID", default)]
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
#[serde(rename_all = "PascalCase", default)]
pub struct CheckinRequestDeclarativeManagement {
    pub endpoint: String,
    pub data: Option<plist::Data>,
    #[serde(rename = "UDID")]
    pub udid: String,
    #[serde(rename = "EnrollmentID")]
    pub enrollment_id: Option<String>,
    #[serde(rename = "EnrollmentUserID")]
    pub enrollment_user_id: Option<String>,
    pub user_short_name: Option<String>,
    #[serde(rename = "UserID")]
    pub user_id: Option<String>,
    pub user_long_name: Option<String>,
}
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CheckinRequestGetBootstrapToken {
    pub awaiting_configuration: Option<bool>,
}
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CheckinRequestSetBootstrapToken {
    pub bootstrap_token: Option<plist::Data>,
    pub awaiting_configuration: Option<bool>,
}
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct CommandResults {
    #[serde(rename = "UDID")]
    pub udid: Option<String>,
    #[serde(rename = "UserID")]
    pub user_id: Option<String>,
    pub user_short_name: Option<String>,
    pub user_long_name: Option<String>,
    #[serde(rename = "EnrollmentID")]
    pub enrollment_id: Option<String>,
    #[serde(rename = "EnrollmentUserID")]
    pub enrollment_user_id: Option<String>,
    #[serde(rename = "CommandUUID")]
    pub command_uuid: Option<String>,
    pub status: String,
    pub error_chain: Vec<ErrorChain>,
    pub query_responses: Option<HashMap<String, plist::Value>>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ErrorChain {
    pub error_code: usize,
    pub error_domain: String,
    pub localized_description: String,
    #[serde(rename = "USEnglishDescription")]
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
#[serde(rename_all = "PascalCase")]
pub struct CommandCommand {
    pub request_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<plist::Data>,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, plist::Value>,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct BootstrapToken {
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
#[serde(rename_all = "PascalCase")]
pub struct ManifestDeclaration {
    pub identifier: String,
    pub server_token: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct TokensResponse {
    pub sync_tokens: SynchronizationTokens,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct SynchronizationTokens {
    pub declarations_token: String,
    pub timestamp: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct DeclarationResponse {
    pub identifier: String,
    pub server_token: String,
    #[serde(rename = "Type")]
    pub ty: String,
    pub payload: serde_json::Value,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct DeclarationItemsResponse {
    pub declarations_token: String,
    pub declarations: ManifestDeclarationItems,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
pub struct ManifestDeclarationItems {
    pub activations: Vec<ManifestDeclaration>,
    pub assets: Vec<ManifestDeclaration>,
    pub configurations: Vec<ManifestDeclaration>,
    pub management: Vec<ManifestDeclaration>,
}
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
pub struct StatusReport {
    pub errors: Vec<StatusReportError>,
    pub full_report: Option<bool>,
    pub status_items: HashMap<String, plist::Value>,
}
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
pub struct StatusReportError {
    pub reasons: Vec<StatusReason>,
    pub status_item: String,
}
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
pub struct StatusReason {
    pub code: String,
    pub description: Option<String>,
    pub details: Option<plist::Value>,
}
pub const ENROLLMENT_SCEP_PAYLOAD_UUID: &str = "37F7D025-54D5-450C-8B57-B983C775B8BD";
#[derive(Debug, Clone)]
pub struct EnrollmentProfileParams {
    pub organization: String,
    pub server_url: String,
    pub topic: String,
    pub scep_url: String,
    pub scep_challenge: String,
}
pub fn enrollment_profile_plist(params: &EnrollmentProfileParams) -> Result<Vec<u8>, String> {
    let scep = serde_json::json!({
        "PayloadType": "com.apple.security.scep",
        "PayloadIdentifier": "app.mattrax.scep",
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
        "PayloadIdentifier": "app.mattrax.mdm",
        "PayloadUUID": "277F369E-0E62-49C7-8337-D124773E035A",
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
        "PayloadIdentifier": "app.mattrax.profile",
        "PayloadType": "Configuration",
        "PayloadUUID": "0B4C979A-B8B6-449B-BD64-E58EF7EF12C2",
        "PayloadVersion": 1,
        "PayloadContent": [scep, mdm],
    });
    let mut plist = Vec::new();
    plist::to_writer_xml(&mut plist, &profile)
        .map_err(|error| format!("could not encode profile plist: {error}"))?;
    Ok(plist)
}
