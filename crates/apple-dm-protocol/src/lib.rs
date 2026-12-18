use serde::{Deserialize, Serialize};
use std::collections::HashMap;
macro_rules! wire {
    ($name:ident { $($(#[$meta:meta])* pub $field:ident: $ty:ty $(,)?)* }) => {
        #[derive(Debug, Clone, Default, Deserialize)]
        #[serde(rename_all = "PascalCase", default)]
        pub struct $name {
            $(
                $(#[$meta])*
                pub $field: $ty,
            )*
        }
    };
    ($($derive:ident),+ ; $name:ident { $($(#[$meta:meta])* pub $field:ident: $ty:ty $(,)?)* }) => {
        #[derive($($derive),+)]
        #[serde(rename_all = "PascalCase")]
        pub struct $name {
            $(
                $(#[$meta])*
                pub $field: $ty,
            )*
        }
    };
}
macro_rules! checkin_request {
    ($($variant:ident($ty:ty) => $name:literal),+ $(,)?) => {
        #[derive(Debug, Deserialize)]
        #[serde(tag = "MessageType")]
        pub enum CheckinRequest {
            $(#[serde(rename = $name)] $variant($ty),)+
            #[serde(untagged)]
            Unknown(serde_json::Value),
        }
        impl CheckinRequest {
            pub fn kind(&self) -> &'static str {
                match self {
                    $(Self::$variant(_) => $name,)+
                    Self::Unknown(_) => "Unknown",
                }
            }
        }
    };
}
checkin_request! {
    Authenticate(CheckinRequestAuthenticate) => "Authenticate",
    UserAuthenticate(CheckinRequestUserAuthenticate) => "UserAuthenticate",
    CheckOut(CheckinRequestCheckOut) => "CheckOut",
    GetToken(CheckinRequestGetToken) => "GetToken",
    TokenUpdate(CheckinRequestTokenUpdate) => "TokenUpdate",
    DeclarativeManagement(CheckinRequestDeclarativeManagement) => "DeclarativeManagement",
    GetBootstrapToken(CheckinRequestGetBootstrapToken) => "GetBootstrapToken",
    SetBootstrapToken(CheckinRequestSetBootstrapToken) => "SetBootstrapToken",
}
wire! { CheckinRequestAuthenticate {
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
} }
wire! { CheckinRequestUserAuthenticate {
    #[serde(rename = "UDID")]
    pub udid: String,
    #[serde(rename = "UserID")]
    pub user_id: String,
    pub digest_response: String,
} }
wire! { CheckinRequestCheckOut {
    pub topic: String,
    #[serde(rename = "UDID")]
    pub udid: String,
    #[serde(rename = "EnrollmentID")]
    pub enrollment_id: Option<String>,
} }
wire! { CheckinRequestGetToken {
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
} }
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct CheckinRequestTokenUpdate {
    pub not_on_console: Option<bool>,
    #[serde(default)]
    pub topic: String,
    #[serde(rename = "UDID", default)]
    pub udid: String,
    #[serde(rename = "EnrollmentID")]
    pub enrollment_id: Option<String>,
    #[serde(rename = "EnrollmentUserID")]
    pub enrollment_user_id: Option<String>,
    pub user_short_name: Option<String>,
    #[serde(rename = "UserID")]
    pub user_id: Option<String>,
    pub user_long_name: Option<String>,
    pub token: plist::Data,
    #[serde(default)]
    pub push_magic: String,
    pub unlock_token: Option<plist::Data>,
    pub awaiting_configuration: Option<bool>,
}
wire! { CheckinRequestDeclarativeManagement {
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
} }
wire! { CheckinRequestGetBootstrapToken {
    pub awaiting_configuration: Option<bool>,
} }
wire! { CheckinRequestSetBootstrapToken {
    pub bootstrap_token: Option<plist::Data>,
    pub awaiting_configuration: Option<bool>,
} }
wire! { CommandResults {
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
} }
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ErrorChain {
    pub error_code: usize,
    pub error_domain: String,
    pub localized_description: String,
    #[serde(rename = "USEnglishDescription")]
    pub us_english_description: Option<String>,
}
wire! { Clone, Debug, Serialize; Command {
    #[serde(rename = "CommandUUID")]
    pub command_uuid: String,
    #[serde(rename = "Command")]
    pub command: CommandCommand,
} }
wire! { Clone, Debug, Serialize; CommandCommand {
    pub request_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<plist::Data>,
    #[serde(flatten)]
    pub extra: std::collections::BTreeMap<String, plist::Value>,
} }
wire! { Clone, Debug, Serialize; BootstrapToken {
    pub bootstrap_token: plist::Data,
} }
pub const EMPTY_DIGEST_CHALLENGE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>DigestChallenge</key>
	<string></string>
</dict>
</plist>"#;
wire! { Clone, Debug, Serialize, Deserialize, PartialEq, Eq; ManifestDeclaration {
    pub identifier: String,
    pub server_token: String,
} }
wire! { Clone, Debug, Serialize, Deserialize, PartialEq, Eq; TokensResponse {
    pub sync_tokens: SynchronizationTokens,
} }
wire! { Clone, Debug, Serialize, Deserialize, PartialEq, Eq; SynchronizationTokens {
    pub declarations_token: String,
    pub timestamp: String,
} }
wire! { Clone, Debug, Serialize, Deserialize, PartialEq; DeclarationResponse {
    pub identifier: String,
    pub server_token: String,
    #[serde(rename = "Type")]
    pub ty: String,
    pub payload: serde_json::Value,
} }
wire! { Clone, Debug, Serialize, Deserialize, PartialEq, Eq; DeclarationItemsResponse {
    pub declarations_token: String,
    pub declarations: ManifestDeclarationItems,
} }
wire! { Clone, Debug, Serialize, Deserialize, PartialEq, Eq; ManifestDeclarationItems {
    pub activations: Vec<ManifestDeclaration>,
    pub assets: Vec<ManifestDeclaration>,
    pub configurations: Vec<ManifestDeclaration>,
    pub management: Vec<ManifestDeclaration>,
} }
wire! { StatusReport {
    pub errors: Vec<StatusReportError>,
    pub full_report: Option<bool>,
    pub status_items: HashMap<String, plist::Value>,
} }
wire! { StatusReportError {
    pub reasons: Vec<StatusReason>,
    pub status_item: String,
} }
wire! { StatusReason {
    pub code: String,
    pub description: Option<String>,
    pub details: Option<plist::Value>,
} }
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
        "PayloadType": "com.apple.security.scep", "PayloadIdentifier": "app.mattrax.scep",
        "PayloadUUID": ENROLLMENT_SCEP_PAYLOAD_UUID, "PayloadVersion": 1, "Key Type": "RSA",
        "Challenge": params.scep_challenge, "Key Usage": 5, "Keysize": 2048, "URL": params.scep_url,
        "Subject": [[["C", "mattrax.app"]]],
    });
    let mdm = serde_json::json!({
        "PayloadType": "com.apple.mdm", "PayloadIdentifier": "app.mattrax.mdm",
        "PayloadUUID": "277F369E-0E62-49C7-8337-D124773E035A", "PayloadVersion": 1,
        "AccessRights": 8191, "CheckOutWhenRemoved": true, "IdentityCertificateUUID": ENROLLMENT_SCEP_PAYLOAD_UUID,
        "ServerCapabilities": ["com.apple.mdm.per-user-connections", "com.apple.mdm.bootstraptoken",
            "com.apple.mdm.token"],
        "ServerURL": params.server_url, "SignMessage": true, "Topic": params.topic,
    });
    let profile = serde_json::json!({
        "PayloadDisplayName": params.organization, "PayloadIdentifier": "app.mattrax.profile",
        "PayloadType": "Configuration", "PayloadUUID": "0B4C979A-B8B6-449B-BD64-E58EF7EF12C2",
        "PayloadVersion": 1, "PayloadContent": [scep, mdm],
    });
    let mut plist = Vec::new();
    plist::to_writer_xml(&mut plist, &profile)
        .map_err(|error| format!("could not encode profile plist: {error}"))?;
    Ok(plist)
}
