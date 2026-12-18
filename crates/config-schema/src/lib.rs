use mttx_domain::{SecretName, SecretRef as DomainSecretRef, Sha256, TenantId};
use serde::{Deserialize, Serialize};
use specta::Type;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct ResolvedConfig {
    pub tenant: TenantConfig,
    #[serde(default)]
    pub accounts: Vec<ConfigAccount>,
    #[serde(default)]
    pub policies: Vec<PolicyEntry>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct AndroidConfig {
    #[serde(default)]
    pub enrollment: Option<AndroidEnrollment>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct AndroidEnrollment {
    #[serde(default)]
    pub mode: AndroidEnrollmentMode,
    #[serde(default)]
    pub token_ttl_minutes: Option<u32>,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AndroidEnrollmentMode {
    #[default]
    DeviceOwner,
    WorkProfile,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct AppleConfig {
    #[serde(default)]
    pub enrollment: Option<AppleEnrollment>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct AppleEnrollment {
    #[serde(default)]
    pub code: Option<Text>,
    #[serde(default)]
    pub max_devices: Option<u32>,
    #[serde(default)]
    pub asset_tag: Option<bool>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct ConfigSecretRef {
    #[serde(rename = "$secret")]
    pub name: SecretName,
    pub version: u32,
}
impl ConfigSecretRef {
    pub fn to_domain(&self) -> DomainSecretRef {
        DomainSecretRef {
            name: self.name.clone(),
            version: self.version,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PolicyEntry {
    Android(AndroidPolicy),
    Apple(ApplePolicy),
}
impl Type for PolicyEntry {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Primitive(specta::datatype::Primitive::str)
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplePolicy {
    pub source: String,
    pub kind: apple_dm_policy::ApplePolicyKind,
    #[serde(default)]
    pub raw: bool,
    #[serde(default)]
    pub conditions: Option<apple_dm_policy::PolicyConditions>,
    pub content: ApplePolicyContent,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplePolicyContent {
    #[serde(with = "base64_bytes")]
    pub bytes: Vec<u8>,
    pub sha256: Sha256,
}
impl ApplePolicyContent {
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        let sha256 = Sha256::from_bytes(&bytes);
        Self { bytes, sha256 }
    }
}
mod base64_bytes {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        STANDARD.decode(text).map_err(serde::de::Error::custom)
    }
}
impl Type for ApplePolicy {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Primitive(specta::datatype::Primitive::str)
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct TenantConfig {
    #[serde(default)]
    pub id: Option<TenantId>,
    #[serde(default)]
    pub server: Option<String>,
    pub name: String,
    #[serde(default)]
    pub icon: Option<Asset>,
    #[serde(default)]
    pub domain: Option<Text>,
    #[serde(default)]
    pub support: Option<Support>,
    #[serde(default)]
    pub ci: Option<Ci>,
    #[serde(default)]
    pub sso: Option<SsoConfig>,
    #[serde(default)]
    pub android: Option<AndroidConfig>,
    #[serde(default)]
    pub apple: Option<AppleConfig>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct SsoConfig {
    #[serde(default)]
    pub providers: Vec<SsoProvider>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct SsoProvider {
    pub id: String,
    #[serde(default)]
    pub name: Option<Text>,
    pub protocol: SsoProtocol,
    #[serde(default)]
    pub allowed_domains: Vec<String>,
    #[serde(default)]
    pub saml: Option<SamlConfig>,
    #[serde(default)]
    pub oidc: Option<OidcConfig>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum SsoProtocol {
    Saml,
    Oidc,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct SamlConfig {
    #[serde(default)]
    pub metadata: Option<Text>,
    #[serde(default)]
    pub metadata_url: Option<Text>,
    #[serde(default)]
    pub issuer: Option<Text>,
    #[serde(default)]
    pub sso_url: Option<Text>,
    #[serde(default)]
    pub certificate: Option<Text>,
    #[serde(default)]
    pub email_attribute: Option<String>,
    #[serde(default)]
    pub name_attribute: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct OidcConfig {
    pub issuer: Text,
    pub client_id: Text,
    #[serde(default)]
    pub client_secret: Option<Text>,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub email_claim: Option<String>,
    #[serde(default)]
    pub name_claim: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct Support {
    pub name: Text,
    pub email: Text,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct Ci {
    #[serde(default)]
    pub github: Vec<GithubRule>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct GithubRule {
    pub repository: String,
    #[serde(rename = "ref", default)]
    pub git_ref: Option<String>,
    #[serde(default)]
    pub environment: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct ConfigAccount {
    #[serde(default)]
    pub name: Option<Text>,
    pub email: Text,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(untagged)]
pub enum Text {
    Plain(String),
    Secret {
        #[serde(rename = "$secret")]
        name: SecretName,
        version: u32,
    },
}
impl Text {
    pub fn as_plain(&self) -> Option<&str> {
        match self {
            Self::Plain(value) => Some(value),
            Self::Secret { .. } => None,
        }
    }
    pub fn secret_name(&self) -> Option<&SecretName> {
        match self {
            Self::Plain(_) => None,
            Self::Secret { name, .. } => Some(name),
        }
    }
    pub fn secret_ref(&self) -> Option<DomainSecretRef> {
        match self {
            Self::Plain(_) => None,
            Self::Secret { name, version } => Some(DomainSecretRef {
                name: name.clone(),
                version: *version,
            }),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct Asset {
    #[serde(rename = "$file")]
    pub file: AssetFile,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct AssetFile {
    pub sha256: Sha256,
    pub size: u64,
    pub name: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AndroidPolicy {
    pub source: String,
    pub document: android_dm_policy::PolicyDocument,
}
impl Type for AndroidPolicy {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Primitive(specta::datatype::Primitive::str)
    }
}
