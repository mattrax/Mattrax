use mttx_domain::{SecretName, SecretRef as DomainSecretRef, Sha256, TenantId};
use serde::{Deserialize, Serialize};
use specta::Type;
macro_rules! schema_structs {
    ($( $(#[$meta:meta])* $name:ident { $($(#[$fmeta:meta])* $field:ident: $ty:ty),* $(,)? }; )*) => {
        $(
            $(#[$meta])*
            pub struct $name { $($(#[$fmeta])* pub $field: $ty),* }
        )*
    };
}
schema_structs!(
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)] #[serde(deny_unknown_fields)] ResolvedConfig { tenant: TenantConfig, #[serde(default)] accounts: Vec<ConfigAccount>, #[serde(default)] policies: Vec<PolicyEntry> };
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)] #[serde(deny_unknown_fields)] AndroidConfig { enrollment: Option<AndroidEnrollment> };
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)] #[serde(deny_unknown_fields)] AndroidEnrollment { #[serde(default)] mode: AndroidEnrollmentMode, token_ttl_minutes: Option<u32> };
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)] #[serde(deny_unknown_fields)] AppleConfig { enrollment: Option<AppleEnrollment> };
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)] #[serde(deny_unknown_fields)] AppleEnrollment { code: Option<Text>, max_devices: Option<u32>, asset_tag: Option<bool> };
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)] #[serde(deny_unknown_fields)] ConfigSecretRef { #[serde(rename = "$secret")] name: SecretName, version: u32 };
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)] ApplePolicy { source: String, kind: apple_dm_policy::ApplePolicyKind, #[serde(default)] raw: bool, conditions: Option<apple_dm_policy::PolicyConditions>, content: ApplePolicyContent };
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)] ApplePolicyContent { #[serde(with = "base64_bytes")] bytes: Vec<u8>, sha256: Sha256 };
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)] #[serde(deny_unknown_fields)] TenantConfig { id: Option<TenantId>, server: Option<String>, name: String, icon: Option<Asset>, domain: Option<Text>, support: Option<Support>, ci: Option<Ci>, sso: Option<SsoConfig>, android: Option<AndroidConfig>, apple: Option<AppleConfig> };
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)] #[serde(deny_unknown_fields)] SsoConfig { #[serde(default)] providers: Vec<SsoProvider> };
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)] #[serde(deny_unknown_fields)] SsoProvider { id: String, name: Option<Text>, protocol: SsoProtocol, #[serde(default)] allowed_domains: Vec<String>, saml: Option<SamlConfig>, oidc: Option<OidcConfig> };
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)] #[serde(deny_unknown_fields)] SamlConfig { metadata: Option<Text>, metadata_url: Option<Text>, issuer: Option<Text>, sso_url: Option<Text>, certificate: Option<Text>, email_attribute: Option<String>, name_attribute: Option<String> };
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)] #[serde(deny_unknown_fields)] OidcConfig { issuer: Text, client_id: Text, client_secret: Option<Text>, #[serde(default)] scopes: Vec<String>, email_claim: Option<String>, name_claim: Option<String> };
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)] #[serde(deny_unknown_fields)] Support { name: Text, email: Text };
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)] #[serde(deny_unknown_fields)] Ci { #[serde(default)] github: Vec<GithubRule> };
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)] #[serde(deny_unknown_fields)] GithubRule { repository: String, #[serde(rename = "ref")] git_ref: Option<String>, environment: Option<String> };
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)] #[serde(deny_unknown_fields)] ConfigAccount { name: Option<Text>, email: Text };
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)] #[serde(deny_unknown_fields)] Asset { #[serde(rename = "$file")] file: AssetFile };
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)] #[serde(deny_unknown_fields)] AssetFile { sha256: Sha256, size: u64, name: String };
    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)] AndroidPolicy { source: String, document: android_dm_policy::PolicyDocument };
);
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AndroidEnrollmentMode {
    #[default]
    DeviceOwner,
    WorkProfile,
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
macro_rules! string_type {
    ($($ty:ty),*) => {$(
        impl Type for $ty {
            fn definition(_: &mut specta::Types) -> specta::datatype::DataType {
                specta::datatype::DataType::Primitive(specta::datatype::Primitive::str)
            }
        }
    )*};
}
string_type!(PolicyEntry, ApplePolicy, AndroidPolicy);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum SsoProtocol {
    Saml,
    Oidc,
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
