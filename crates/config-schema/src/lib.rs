//! The resolved configuration schema.
//!
//! These types are shared by the CLI and the server: the CLI validates against
//! them to produce source diagnostics, and the server validates the resolved
//! JSON document before storing a deployment.

use mttx_domain::{Issue, SecretName, SecretRef as DomainSecretRef, Sha256, TenantId};
use serde::{Deserialize, Serialize};
use specta::Type;

/// The root of a resolved tenant configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct ResolvedConfig {
    pub tenant: TenantConfig,
    /// People who can administer the tenant.
    #[serde(default)]
    pub accounts: Vec<ConfigAccount>,
    /// Device management policies referenced by the configuration.
    #[serde(default)]
    pub policies: Vec<PolicyEntry>,
}

/// A problem with a configuration that deserialised but cannot work as written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigIssue {
    /// Stable machine-readable code.
    pub code: &'static str,
    /// JSON pointer to the offending value.
    pub pointer: String,
    /// Human-readable explanation.
    pub message: String,
}

impl From<ConfigIssue> for Issue {
    fn from(issue: ConfigIssue) -> Self {
        Issue {
            code: issue.code.to_owned(),
            pointer: issue.pointer,
            message: issue.message,
        }
    }
}

impl ResolvedConfig {
    /// Check rules the types alone cannot express. The CLI reports these
    /// against the source files and the server refuses deployments that have
    /// any.
    pub fn validate(&self) -> Vec<ConfigIssue> {
        let mut issues = Vec::new();
        let mut issue = |code, pointer: String, message: String| {
            issues.push(ConfigIssue {
                code,
                pointer,
                message,
            })
        };

        if self.tenant.name.trim().is_empty() {
            issue(
                "missing-name",
                "/tenant/name".to_owned(),
                "tenant name must not be empty".to_owned(),
            );
        }

        if self.accounts.is_empty() {
            issue(
                "missing-accounts",
                "/accounts".to_owned(),
                "list at least one account; without one nobody can approve deployments".to_owned(),
            );
        }

        let rules = self
            .tenant
            .ci
            .as_ref()
            .map(|ci| ci.github.as_slice())
            .unwrap_or_default();
        for (index, rule) in rules.iter().enumerate() {
            for (scope_index, scope) in rule.scopes.iter().flatten().enumerate() {
                let pointer = format!("/tenant/ci/github/{index}/scopes/{scope_index}");
                if CI_FORBIDDEN_SCOPES.contains(&scope.as_str()) {
                    issue(
                        "ci-forbidden-scope",
                        pointer,
                        format!(
                            "GitHub Actions can't be granted `{scope}`; an account must approve, promote and change the tenant"
                        ),
                    );
                } else if !CI_GRANTABLE_SCOPES.contains(&scope.as_str()) {
                    issue(
                        "ci-unknown-scope",
                        pointer,
                        format!(
                            "`{scope}` is not a scope GitHub Actions can have; use one of {}",
                            CI_GRANTABLE_SCOPES.join(", ")
                        ),
                    );
                }
            }
        }

        let providers = self
            .tenant
            .sso
            .as_ref()
            .map(|sso| sso.providers.as_slice())
            .unwrap_or_default();
        for (index, provider) in providers.iter().enumerate() {
            let pointer = format!("/tenant/sso/providers/{index}");
            if provider.id.trim().is_empty() {
                issue(
                    "sso-invalid-provider",
                    format!("{pointer}/id"),
                    "identity provider id must not be empty".to_owned(),
                );
            } else if providers[..index]
                .iter()
                .any(|earlier| earlier.id == provider.id)
            {
                issue(
                    "sso-duplicate-provider",
                    format!("{pointer}/id"),
                    format!(
                        "identity provider id `{}` is used more than once",
                        provider.id
                    ),
                );
            }

            // An empty list allows every domain, so an entry that would be
            // ignored must not silently widen the provider to everyone.
            for (domain_index, domain) in provider.allowed_domains.iter().enumerate() {
                if !is_bare_domain(domain) {
                    issue(
                        "sso-invalid-domain",
                        format!("{pointer}/allowed_domains/{domain_index}"),
                        format!(
                            "`{domain}` is not a domain; write a bare domain such as example.com"
                        ),
                    );
                }
            }

            match provider.protocol {
                SsoProtocol::Saml => match &provider.saml {
                    None => issue(
                        "sso-missing-settings",
                        pointer.clone(),
                        "a SAML identity provider needs a `saml` block".to_owned(),
                    ),
                    Some(saml) => {
                        let has_metadata = saml.metadata.is_some() || saml.metadata_url.is_some();
                        let has_manual = saml.issuer.is_some()
                            && saml.sso_url.is_some()
                            && saml.certificate.is_some();
                        if !has_metadata && !has_manual {
                            issue(
                                "sso-missing-settings",
                                format!("{pointer}/saml"),
                                "give the provider's `metadata` or `metadata_url`, or its `issuer`, `sso_url` and `certificate`".to_owned(),
                            );
                        }
                    }
                },
                SsoProtocol::Oidc => {
                    if provider.oidc.is_none() {
                        issue(
                            "sso-missing-settings",
                            pointer.clone(),
                            "an OpenID Connect identity provider needs an `oidc` block".to_owned(),
                        );
                    }
                }
            }
        }
        issues
    }
}

fn is_bare_domain(domain: &str) -> bool {
    let domain = domain.trim();
    !domain.is_empty()
        && domain
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}

/// The `tenant.android:` block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct AndroidConfig {
    /// Android enrollment settings. Enrollment is off when absent.
    #[serde(default)]
    pub enrollment: Option<AndroidEnrollment>,
}

/// The `tenant.android.enrollment:` block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct AndroidEnrollment {
    /// How enrolled Android devices are managed. Defaults to `device_owner`.
    #[serde(default)]
    pub mode: AndroidEnrollmentMode,
    /// How long enrollment tokens are valid, in minutes. Defaults to the server's setting when absent.
    #[serde(default)]
    pub token_ttl_minutes: Option<u32>,
}

/// How an Android device is managed. The same modes as `android-dm-policy`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum AndroidEnrollmentMode {
    /// Mattrax manages the whole device.
    #[default]
    DeviceOwner,
    /// Mattrax manages a work profile on a personal device.
    WorkProfile,
}

/// The `tenant.apple:` block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct AppleConfig {
    /// Apple enrollment settings. Enrollment is off when absent.
    #[serde(default)]
    pub enrollment: Option<AppleEnrollment>,
}

/// The `tenant.apple.enrollment:` block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct AppleEnrollment {
    /// Optional code a person must enter before downloading the enrollment profile.
    #[serde(default)]
    pub code: Option<Text>,
    /// Maximum number of enrolled devices. Unlimited when absent.
    #[serde(default)]
    pub max_devices: Option<u32>,
    /// Whether to ask for an asset tag during enrollment.
    #[serde(default)]
    pub asset_tag: Option<bool>,
}

/// A secret reference in its resolved JSON form: `{"$secret": "name", "version": 1}`.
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

/// One entry in `policies:`.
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

/// One Apple policy loaded from a file and embedded in the resolved
/// configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApplePolicy {
    /// Path relative to the config root; stable identity.
    pub source: String,
    /// How the policy is compiled into a declaration.
    pub kind: apple_dm_policy::ApplePolicyKind,
    /// When true, skip signing profiles and send bytes exactly as written.
    #[serde(default)]
    pub raw: bool,
    /// Conditions that decide whether the policy applies to a device.
    #[serde(default)]
    pub conditions: Option<apple_dm_policy::PolicyConditions>,
    /// Validated content bytes and their hash.
    pub content: ApplePolicyContent,
}

/// Validated Apple policy bytes and their SHA-256 hash.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplePolicyContent {
    /// The policy bytes, encoded as base64 in JSON.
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
    pub name: String,
    /// Image used for branding.
    #[serde(default)]
    pub icon: Option<Asset>,
    #[serde(default)]
    pub domain: Option<Text>,
    /// Who users are told to contact.
    #[serde(default)]
    pub support: Option<Support>,
    #[serde(default)]
    pub ci: Option<Ci>,
    /// Identity providers that can sign in the tenant's users.
    #[serde(default)]
    pub sso: Option<SsoConfig>,
    #[serde(default)]
    pub android: Option<AndroidConfig>,
    #[serde(default)]
    pub apple: Option<AppleConfig>,
}

/// The `tenant.sso:` block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct SsoConfig {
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
    /// Email domains the provider may sign in. Any domain when empty. The sign-in page only offers the provider to email addresses from these domains.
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
    /// API scopes a matching workflow gets. Defaults to `deployments:write` and `secrets:read`, which is what `mttx deployment create` needs. `deployments:approve`, `deployments:promote` and `tenants:write` can never be granted.
    #[serde(default)]
    pub scopes: Option<Vec<String>>,
}

/// Scopes a GitHub Actions rule grants when it does not list `scopes`:
/// exactly what `mttx deployment create` needs.
pub const CI_DEFAULT_SCOPES: &[&str] = &["deployments:write", "secrets:read"];

/// Scopes a GitHub Actions rule may list. Any other scope, including ones
/// added later, is denied to CI until it is added here.
pub const CI_GRANTABLE_SCOPES: &[&str] = &[
    "tenants:read",
    "deployments:read",
    "deployments:write",
    "secrets:read",
    "secrets:write",
    "devices:read",
    "devices:manage",
    "enrollments:create",
    "apns:read",
    "apns:write",
];

/// Scopes only an account may hold, because they control what reaches devices
/// or who administers the tenant.
pub const CI_FORBIDDEN_SCOPES: &[&str] = &[
    "deployments:approve",
    "deployments:promote",
    "tenants:write",
];

impl GithubRule {
    /// The scopes this rule grants, limited to [`CI_GRANTABLE_SCOPES`].
    pub fn granted_scopes(&self) -> impl Iterator<Item = &str> {
        let scopes: Box<dyn Iterator<Item = &str>> = match &self.scopes {
            Some(scopes) => Box::new(scopes.iter().map(String::as_str)),
            None => Box::new(CI_DEFAULT_SCOPES.iter().copied()),
        };
        scopes.filter(|scope| CI_GRANTABLE_SCOPES.contains(scope))
    }

    /// Whether this rule grants `scope`.
    pub fn grants(&self, scope: &str) -> bool {
        self.granted_scopes().any(|granted| granted == scope)
    }
}

/// One administrator in `accounts:`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct ConfigAccount {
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
    pub document: android_dm_policy::PolicyDocument,
}

impl Type for AndroidPolicy {
    fn definition(_types: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Primitive(specta::datatype::Primitive::str)
    }
}
