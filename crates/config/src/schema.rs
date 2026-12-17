//! The resolved configuration schema.
//!
//! These types are shared by the CLI and the server: the CLI validates against
//! them to produce source diagnostics, and the server validates the resolved
//! JSON document before storing a deployment.

use mttx_domain::{SecretName, SecretRef, Sha256, TenantId};
use serde::{Deserialize, Serialize};
use specta::Type;

/// The root of a resolved tenant configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct ResolvedConfig {
    /// The tenant's organisation settings.
    pub tenant: TenantConfig,
    /// People who can administer the tenant.
    #[serde(default)]
    pub accounts: Vec<ConfigAccount>,
    /// Android device management policies referenced by the configuration.
    #[serde(default)]
    pub policies: Vec<AndroidPolicy>,
}

/// The `tenant:` block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct TenantConfig {
    /// The Mattrax tenant identifier. Optional while a repository is being set up.
    #[serde(default)]
    pub id: Option<TenantId>,
    /// The Mattrax server URL. Omitted for Mattrax Cloud.
    #[serde(default)]
    pub server: Option<String>,
    /// Display name for the tenant.
    pub name: String,
    /// Image used for branding.
    #[serde(default)]
    pub icon: Option<Asset>,
    /// Domain associated with the tenant.
    #[serde(default)]
    pub domain: Option<Text>,
    /// Who users are told to contact.
    #[serde(default)]
    pub support: Option<Support>,
    /// Continuous integration settings.
    #[serde(default)]
    pub ci: Option<Ci>,
    /// Identity providers that can sign in the tenant's users.
    #[serde(default)]
    pub sso: Option<SsoConfig>,
}

/// The `tenant.sso:` block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct SsoConfig {
    /// The identity providers.
    #[serde(default)]
    pub providers: Vec<SsoProvider>,
}

/// One identity provider in `tenant.sso.providers`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct SsoProvider {
    /// Identifier for the provider, unique within the tenant.
    pub id: String,
    /// Name shown on the sign-in screen. Defaults to `id`.
    #[serde(default)]
    pub name: Option<Text>,
    /// The protocol the provider speaks.
    pub protocol: SsoProtocol,
    /// Email domains the provider may sign in. Any domain when empty.
    #[serde(default)]
    pub allowed_domains: Vec<String>,
    /// SAML settings. Required when `protocol` is `saml`.
    #[serde(default)]
    pub saml: Option<SamlConfig>,
    /// OpenID Connect settings. Required when `protocol` is `oidc`.
    #[serde(default)]
    pub oidc: Option<OidcConfig>,
}

/// A single sign-on protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum SsoProtocol {
    /// SAML 2.0.
    Saml,
    /// OpenID Connect.
    Oidc,
}

/// SAML settings for an identity provider. Give either the provider's metadata or its issuer, sign-in URL and certificate.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct SamlConfig {
    /// The provider's SAML metadata XML.
    #[serde(default)]
    pub metadata: Option<Text>,
    /// URL to fetch the provider's SAML metadata from.
    #[serde(default)]
    pub metadata_url: Option<Text>,
    /// The provider's entity ID.
    #[serde(default)]
    pub issuer: Option<Text>,
    /// The provider's single sign-on URL.
    #[serde(default)]
    pub sso_url: Option<Text>,
    /// The provider's signing certificate, in PEM format.
    #[serde(default)]
    pub certificate: Option<Text>,
    /// Attribute holding the person's email address. Defaults to `email`.
    #[serde(default)]
    pub email_attribute: Option<String>,
    /// Attribute holding the person's display name.
    #[serde(default)]
    pub name_attribute: Option<String>,
}

/// OpenID Connect settings for an identity provider.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct OidcConfig {
    /// The provider's issuer URL, used for discovery.
    pub issuer: Text,
    /// Client ID registered with the provider.
    pub client_id: Text,
    /// Client secret registered with the provider. Usually a secret reference.
    #[serde(default)]
    pub client_secret: Option<Text>,
    /// Scopes to request. Defaults to `openid`, `email` and `profile`.
    #[serde(default)]
    pub scopes: Vec<String>,
    /// Claim holding the person's email address. Defaults to `email`.
    #[serde(default)]
    pub email_claim: Option<String>,
    /// Claim holding the person's display name.
    #[serde(default)]
    pub name_claim: Option<String>,
}

/// The `tenant.support:` block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct Support {
    /// Name shown to users who need help.
    pub name: Text,
    /// Address users can write to.
    pub email: Text,
}

/// The `tenant.ci:` block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct Ci {
    /// GitHub Actions rules that may act as this tenant.
    #[serde(default)]
    pub github: Vec<GithubRule>,
}

/// One GitHub Actions rule in `tenant.ci.github`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct GithubRule {
    /// Repository in `owner/name` form.
    pub repository: String,
    /// Only match tokens whose `ref` claim equals this value.
    #[serde(rename = "ref", default)]
    pub git_ref: Option<String>,
    /// Only match tokens whose `environment` claim equals this value.
    #[serde(default)]
    pub environment: Option<String>,
}

/// One administrator in `accounts:`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct ConfigAccount {
    /// Display name for the account.
    #[serde(default)]
    pub name: Option<Text>,
    /// Email address used to sign in.
    pub email: Text,
}

/// A string field, which may be written inline or reference a secret version.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(untagged)]
pub enum Text {
    /// A value written directly in the configuration.
    Plain(String),
    /// A reference to a secret version stored on the server.
    Secret {
        /// The secret's name.
        #[serde(rename = "$secret")]
        name: SecretName,
        /// The secret's version.
        version: u32,
    },
}

impl Text {
    /// The inline string, if this value is not a secret reference.
    pub fn as_plain(&self) -> Option<&str> {
        match self {
            Self::Plain(value) => Some(value),
            Self::Secret { .. } => None,
        }
    }

    /// The referenced secret's name, if this value is a secret reference.
    pub fn secret_name(&self) -> Option<&SecretName> {
        match self {
            Self::Plain(_) => None,
            Self::Secret { name, .. } => Some(name),
        }
    }

    /// The referenced secret version, if this value is a secret reference.
    pub fn secret_ref(&self) -> Option<SecretRef> {
        match self {
            Self::Plain(_) => None,
            Self::Secret { name, version } => Some(SecretRef {
                name: name.clone(),
                version: *version,
            }),
        }
    }
}

/// A binary asset referenced by the configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct Asset {
    /// The file metadata, stored under the reserved `$file` key.
    #[serde(rename = "$file")]
    pub file: AssetFile,
}

/// Metadata for an uploaded asset.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct AssetFile {
    /// Content hash of the asset.
    pub sha256: Sha256,
    /// Size of the asset in bytes.
    pub size: u64,
    /// Original file name, used for display.
    pub name: String,
}

/// One Android policy loaded from a file and embedded in the resolved
/// configuration. The server compiles it into declarations when a deployment
/// is created.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AndroidPolicy {
    /// Source key: the policy's explicit `id` or its path relative to the
    /// configuration root.
    pub source: String,
    /// The validated policy document.
    pub document: android_dm_policy::PolicyDocument,
}

impl Type for AndroidPolicy {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Primitive(specta::datatype::Primitive::str)
    }
}
