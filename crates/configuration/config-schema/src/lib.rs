//! The resolved configuration schema.
//!
//! These types are shared by the CLI and the server: the CLI validates against
//! them to produce source diagnostics, and the server validates the resolved
//! JSON document before storing a deployment.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

pub use mttx_domain::normalise_hostname;
use mttx_domain::{
    Domain, Email, Issue, Permission, PermissionSet, SecretName, SecretRef as DomainSecretRef,
    SecretVersion, Sha256, TenantId,
};
use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use specta::Type;

/// The JSON Schema for `mattrax.yaml` and files it extends.
pub const MATTRAX_CONFIG_SCHEMA_URL: &str = "https://mattrax.app/schema/mattrax.json";
/// The JSON Schema for Android policy files.
pub const ANDROID_POLICY_SCHEMA_URL: &str = "https://mattrax.app/schema/policy-android.json";
/// The JSON Schema for Apple YAML profile policy files.
pub const APPLE_POLICY_SCHEMA_URL: &str = "https://mattrax.app/schema/policy-apple.json";
/// The JSON Schema for Windows policy files.
pub const WINDOWS_POLICY_SCHEMA_URL: &str = "https://mattrax.app/schema/policy-windows.json";
/// The JSON Schema for Apple declarations.
pub const APPLE_DECLARATION_SCHEMA_URL: &str = "https://mattrax.app/schema/apple-declaration.json";
/// The JSON Schema for one definition file in a definition source.
pub const DEFINITION_SCHEMA_URL: &str = "https://mattrax.app/schema/definition.json";
/// The JSON Schema for a definition source's `definitions.yaml` manifest.
pub const DEFINITION_MANIFEST_SCHEMA_URL: &str =
    "https://mattrax.app/schema/definitions-manifest.json";

#[cfg(feature = "schema")]
mod definition;
#[cfg(feature = "schema")]
mod schema;
#[cfg(feature = "schema")]
pub use definition::config_definition;
#[cfg(feature = "schema")]
pub use schema::{published_schemas, source_config_schema};

/// The fields whose value is an `Asset`, as JSON pointer segments. A `$file` at one of
/// these is a binary asset that must be an image; a `$file` anywhere else must be UTF-8 text.
pub const ASSET_POINTERS: &[&[&str]] = &[&["tenant", "icon"]];

/// Whether `bytes` start with the signature of a PNG, JPEG, GIF or WebP image.
pub fn is_image(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"))
}

/// Other configuration files whose contents are merged into this one before it is
/// resolved. A single path or a list of paths.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum Extends {
    Path(String),
    Paths(Vec<String>),
}

/// The configuration as written in a source file. Policy entries are file paths that
/// the resolver loads into `ResolvedConfig`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SourceConfig {
    /// Other configuration files merged into this one. A key may be defined in only one file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extends: Option<Extends>,
    pub tenant: TenantConfig,
    #[serde(default)]
    pub policies: Vec<PolicySpec>,
    #[serde(default)]
    pub definitions: Vec<DefinitionSourceSpec>,
}

/// One entry in a source file's `policies:` list: a file path, or an object with the path
/// and its options. The two forms deserialise to the same spec.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PolicySpec {
    /// The policy file, relative to the file that lists it.
    pub path: String,
    /// The Apple policy kind. Without it the kind comes from the file extension.
    pub kind: Option<apple_dm_policy::ApplePolicyKind>,
    /// When true, skip signing profiles and send bytes exactly as written.
    pub raw: bool,
    /// Conditions that decide whether the policy applies to a device.
    pub conditions: Option<apple_dm_policy::PolicyConditions>,
    /// Whether the policy is validated before it is deployed.
    pub validate: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
struct PolicyOptions {
    path: String,
    #[serde(default)]
    #[cfg_attr(
        feature = "schema",
        schemars(schema_with = "crate::definition::apple_policy_kind_schema")
    )]
    kind: Option<apple_dm_policy::ApplePolicyKind>,
    #[serde(default)]
    raw: bool,
    #[serde(default)]
    #[cfg_attr(
        feature = "schema",
        schemars(schema_with = "crate::definition::apple_policy_conditions_schema")
    )]
    conditions: Option<apple_dm_policy::PolicyConditions>,
    #[serde(default = "default_true")]
    validate: bool,
}

fn default_true() -> bool {
    true
}

#[cfg(feature = "schema")]
impl schemars::JsonSchema for PolicySpec {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "PolicySpec".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let options = generator.subschema_for::<PolicyOptions>();
        schemars::json_schema!({"anyOf": [{"type": "string"}, options]})
    }
}

impl<'de> Deserialize<'de> for PolicySpec {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct PolicyVisitor;

        impl<'de> Visitor<'de> for PolicyVisitor {
            type Value = PolicySpec;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("a policy file path or an object with a `path`")
            }

            fn visit_str<E: de::Error>(self, path: &str) -> Result<PolicySpec, E> {
                Ok(PolicySpec {
                    path: path.to_owned(),
                    kind: None,
                    raw: false,
                    conditions: None,
                    validate: true,
                })
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<PolicySpec, A::Error> {
                let options =
                    PolicyOptions::deserialize(de::value::MapAccessDeserializer::new(map))?;
                Ok(PolicySpec {
                    path: options.path,
                    kind: options.kind,
                    raw: options.raw,
                    conditions: options.conditions,
                    validate: options.validate,
                })
            }
        }

        deserializer.deserialize_any(PolicyVisitor)
    }
}

/// One entry in a source file's `definitions:` list: a definition source to fetch or read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(untagged, deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum DefinitionSourceSpec {
    /// A GitHub release asset, written `owner/repo@MAJOR.MINOR.PATCH`.
    Github { github: String },
    /// A git repository at an exact tag or commit, with the definitions in `path`.
    Git {
        git: String,
        rev: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    /// A local directory, relative to the file that lists it.
    Path { path: String },
}

impl DefinitionSourceSpec {
    /// Why the spec can't be used, or `None` when it can.
    pub fn problem(&self) -> Option<String> {
        match self {
            Self::Github { github } => parse_github(github).err(),
            Self::Git { git, rev, .. } => {
                if git.trim().is_empty() {
                    Some("`git` must be a repository URL".to_owned())
                } else if rev.trim().is_empty() {
                    Some("`rev` must be an exact tag or commit".to_owned())
                } else {
                    None
                }
            }
            Self::Path { path } => path
                .trim()
                .is_empty()
                .then(|| "`path` must name a directory".to_owned()),
        }
    }
}

/// A GitHub release of a definition source, parsed from `owner/repo@version`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GithubSource {
    pub owner: String,
    pub repo: String,
    pub version: semver::Version,
}

/// Parses `owner/repo@MAJOR.MINOR.PATCH`, the form a `github` definition source takes.
pub fn parse_github(text: &str) -> Result<GithubSource, String> {
    let shape = "write `owner/repo@MAJOR.MINOR.PATCH`, such as `mattrax/configurations@1.0.0`";
    let (repository, version) = text
        .split_once('@')
        .ok_or_else(|| format!("`{text}` has no version; {shape}"))?;
    let (owner, repo) = repository
        .split_once('/')
        .ok_or_else(|| format!("`{repository}` is not owner/repo; {shape}"))?;
    if !is_github_name(owner) || !is_github_name(repo) {
        return Err(format!("`{repository}` is not owner/repo; {shape}"));
    }
    let version = semver::Version::parse(version).map_err(|error| {
        format!("`{version}` is not an exact semantic version ({error}); {shape}")
    })?;
    Ok(GithubSource {
        owner: owner.to_owned(),
        repo: repo.to_owned(),
        version,
    })
}

fn is_github_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        })
}

/// A definition source a configuration uses, with the processed bundle the CLI uploads for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct DefinitionSource {
    /// Where the definitions came from.
    pub spec: DefinitionSourceSpec,
    /// The processed JSON bundle, stored by content hash.
    pub bundle: Asset,
}

/// The root of a resolved tenant configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct ResolvedConfig {
    pub tenant: TenantConfig,
    /// Device management policies referenced by the configuration.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub policies: Vec<PolicyEntry>,
    /// Definition sources the configuration lists, each with its bundle.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub definitions: Vec<DefinitionSource>,
}

/// The server a configuration is validated for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerContext {
    /// Offline (`mttx validate`): the server isn't known, so rules that need it are skipped.
    Unknown,
    /// The server is known.
    Known {
        /// The server's origin. It is the default token audience.
        public_url: String,
        /// Mattrax SSO on this server, or `None` when `MATTRAX_SERVICES=off` and `mattrax` is unavailable.
        mattrax: Option<MattraxSso>,
    },
}

/// Mattrax SSO as one server signs in with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MattraxSso {
    /// Cloud Services' URL, the issuer.
    pub services_url: String,
    /// The server key's ID, the client ID and the audience of its ID tokens.
    pub key_id: String,
}

/// The built-in provider every tenant may name when Cloud Services is on: Mattrax SSO.
pub const MATTRAX_PROVIDER: &str = "mattrax";

/// The identity key of Mattrax SSO on a server: issuer `services_url`, client ID the server key's ID.
pub fn mattrax_identity(services_url: &str, key_id: &str) -> String {
    oidc_identity(services_url, key_id)
}

/// An OIDC issuer as every comparison and identity key uses it: trimmed, without a trailing `/`.
pub fn normalise_issuer(issuer: &str) -> &str {
    issuer.trim().trim_end_matches('/')
}

/// The identity key of an OIDC sign-in provider: `oidc:{issuer}#{client_id}`.
pub fn oidc_identity(issuer: &str, client_id: &str) -> String {
    format!("oidc:{}#{client_id}", normalise_issuer(issuer))
}

/// The identity key of an OIDC token provider: `oidc-token:{issuer}#{audience}`.
pub fn oidc_token_identity(issuer: &str, audience: &str) -> String {
    format!("oidc-token:{}#{audience}", normalise_issuer(issuer))
}

/// The identity key of a provider a session can come through, as the server
/// reports it: `oidc:{issuer}#{client_id}`, `oidc-token:{issuer}#{audience}` or
/// `saml:…`. Parsing checks that shape and that the issuer is normalised, so
/// a value is always the key a server would issue.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct ProviderIdentity(String);

impl ProviderIdentity {
    /// The audience of the ID token the Mattrax account of `services_url` signs
    /// in with through this provider: the server key ID that is its client ID.
    /// `None` unless this is an OIDC sign-in provider whose issuer is that
    /// Cloud Services, so no ID token is minted for a server naming another issuer.
    pub fn audience_for(&self, services_url: &str) -> Option<&str> {
        let (issuer, audience) = self.0.strip_prefix("oidc:")?.rsplit_once('#')?;
        (normalise_issuer(issuer) == normalise_issuer(services_url)).then_some(audience)
    }
}

impl FromStr for ProviderIdentity {
    type Err = String;

    fn from_str(identity: &str) -> Result<Self, String> {
        let well_formed = match identity.split_once(':') {
            Some(("saml", rest)) => !rest.is_empty(),
            Some(("oidc" | "oidc-token", rest)) => {
                rest.rsplit_once('#').is_some_and(|(issuer, client)| {
                    !client.is_empty() && !issuer.is_empty() && normalise_issuer(issuer) == issuer
                })
            }
            _ => false,
        };
        if well_formed {
            Ok(Self(identity.to_owned()))
        } else {
            Err(format!("'{identity}' is not a provider identity"))
        }
    }
}

impl TryFrom<String> for ProviderIdentity {
    type Error = String;

    fn try_from(identity: String) -> Result<Self, String> {
        identity.parse()
    }
}

impl From<ProviderIdentity> for String {
    fn from(identity: ProviderIdentity) -> String {
        identity.0
    }
}

impl fmt::Display for ProviderIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod provider_identity_tests {
    use super::*;

    const ISSUERS: [&str; 3] = [
        "https://mattrax.app",
        "https://mattrax.app/",
        "https://idp.example",
    ];

    #[tear_pbt::test]
    fn provider_identities_round_trip(input: String) {
        if let Ok(identity) = input.parse::<ProviderIdentity>() {
            assert_eq!(identity.to_string(), input);
            assert_eq!(identity.to_string().parse(), Ok(identity));
        }
    }

    #[tear_pbt::test]
    fn audience_is_some_only_for_the_accounts_issuer(issuer: u8, services: u8, client: u8) {
        let issuer = ISSUERS[usize::from(issuer) % ISSUERS.len()];
        let services = ISSUERS[usize::from(services) % ISSUERS.len()];
        let client = if client.is_multiple_of(2) {
            "sha256:aa"
        } else {
            "sha256:bb"
        };
        let identity: ProviderIdentity = oidc_identity(issuer, client)
            .parse()
            .expect("an OIDC identity");
        assert_eq!(
            identity.audience_for(services).is_some(),
            normalise_issuer(issuer) == normalise_issuer(services)
        );
        if let Some(audience) = identity.audience_for(services) {
            assert_eq!(audience, client);
        }
    }
}

/// Parses `max_session_age`, such as `12h`, into seconds. Accepts `s`, `m`, `h` and `d`.
pub fn parse_max_session_age(value: &str) -> Option<u64> {
    let (digits, unit) = value.split_at(value.len().checked_sub(1)?);
    let amount: u64 = digits.parse().ok()?;
    let seconds_per_unit = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3_600,
        "d" => 86_400,
        _ => return None,
    };
    amount
        .checked_mul(seconds_per_unit)
        .filter(|seconds| *seconds > 0)
}

/// The retention a tenant gets when it sets none, in days.
pub const DEFAULT_AUDIT_RETENTION_DAYS: u32 = 90;

/// The longest retention a tenant may set, in days.
const MAX_AUDIT_RETENTION_DAYS: u32 = 3650;

/// Parses an audit retention: a whole number of days and `d`, from 1 to 3650, such as `90d`.
fn parse_audit_retention(value: &str) -> Option<u32> {
    let digits = value.strip_suffix('d')?;
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits
        .parse::<u32>()
        .ok()
        .filter(|days| (1..=MAX_AUDIT_RETENTION_DAYS).contains(days))
}

/// How many days a tenant's audit events are kept. An invalid retention is reported by validation and falls back to the default here.
pub fn audit_retention_days(tenant: &TenantConfig) -> u32 {
    tenant
        .audit
        .as_ref()
        .and_then(|audit| audit.retention.as_deref())
        .and_then(parse_audit_retention)
        .unwrap_or(DEFAULT_AUDIT_RETENTION_DAYS)
}

impl Provider {
    /// Token providers are OIDC providers without a `client_id`. They accept bearer tokens and can't sign people in.
    pub fn is_token_provider(&self) -> bool {
        self.oidc
            .as_ref()
            .is_some_and(|oidc| oidc.client_id.is_none())
    }

    /// The identity key, or `None` when the provider's settings are incomplete.
    /// SAML keys with the certificate fingerprint, so they're computed on the server.
    pub fn identity_key(&self, public_url: Option<&str>) -> Option<String> {
        if let Some(oidc) = &self.oidc {
            return match &oidc.client_id {
                Some(client_id) => Some(oidc_identity(&oidc.issuer, client_id)),
                None => {
                    let audience = oidc.audience.as_deref().or(public_url)?;
                    Some(oidc_token_identity(&oidc.issuer, audience))
                }
            };
        }
        let metadata_url = self.saml.as_ref()?.metadata_url.as_ref()?;
        Some(format!("saml:{}", metadata_url.as_plain()?))
    }
}

/// The secrets and files a configuration references, each once, with the JSON pointer of
/// the `{"$secret": ...}` or `{"$file": ...}` object that names it in the resolved document.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigReferences {
    /// Each secret version, first in document order.
    pub secrets: Vec<(DomainSecretRef, String)>,
    /// Each file, first in document order.
    pub files: Vec<(AssetFile, String)>,
}

impl ConfigReferences {
    fn text(&mut self, text: &Text, pointer: String) {
        if let Some(reference) = text.secret_ref()
            && !self
                .secrets
                .iter()
                .any(|(existing, _)| existing == &reference)
        {
            self.secrets.push((reference, pointer));
        }
    }

    fn file(&mut self, file: &AssetFile, pointer: String) {
        if !self
            .files
            .iter()
            .any(|(existing, _)| existing.sha256 == file.sha256)
        {
            self.files.push((file.clone(), pointer));
        }
    }
}

impl ResolvedConfig {
    /// Whether any policy targets `platform`.
    pub fn has_policies(&self, platform: PolicyPlatform) -> bool {
        self.policies
            .iter()
            .any(|entry| entry.platform() == platform)
    }

    /// The secrets and files the configuration references. Every field is named here, so a new
    /// field is a compile error until it is decided whether it can hold one. Policy payloads
    /// are not walked: they are compiled by their own validators, which take no references.
    pub fn references(&self) -> ConfigReferences {
        let mut references = ConfigReferences::default();
        let Self {
            tenant,
            policies: _,
            definitions,
        } = self;
        let TenantConfig {
            id: _,
            server: _,
            name: _,
            icon,
            domain: _,
            management_host,
            max_devices: _,
            support,
            providers,
            roles: _,
            access: _,
            android: _,
            apple: _,
            audit: _,
        } = tenant;
        if let Some(asset) = icon {
            references.file(&asset.file, "/tenant/icon".to_owned());
        }
        if let Some(text) = management_host {
            references.text(text, "/tenant/management_host".to_owned());
        }
        if let Some(support) = support {
            let Support { name, email } = support;
            references.text(name, "/tenant/support/name".to_owned());
            references.text(email, "/tenant/support/email".to_owned());
        }
        for (index, provider) in providers.iter().enumerate() {
            let Provider {
                id: _,
                name,
                saml,
                oidc,
                max_session_age: _,
            } = provider;
            let base = format!("/tenant/providers/{index}");
            if let Some(name) = name {
                references.text(name, format!("{base}/name"));
            }
            if let Some(SamlConfig {
                metadata,
                metadata_url,
            }) = saml
            {
                if let Some(metadata) = metadata {
                    references.text(metadata, format!("{base}/saml/metadata"));
                }
                if let Some(metadata_url) = metadata_url {
                    references.text(metadata_url, format!("{base}/saml/metadata_url"));
                }
            }
            if let Some(OidcConfig {
                issuer: _,
                client_id: _,
                client_secret,
                audience: _,
                authorization_params: _,
            }) = oidc
                && let Some(client_secret) = client_secret
            {
                references.text(client_secret, format!("{base}/oidc/client_secret"));
            }
        }
        for (index, source) in definitions.iter().enumerate() {
            references.file(&source.bundle.file, format!("/definitions/{index}/bundle"));
        }
        references
    }

    /// The configuration as a source file lists it: definitions as the specs they were written
    /// as, without the bundles the CLI uploads.
    pub fn to_source_value(&self) -> Result<Value, serde_json::Error> {
        let mut value = serde_json::to_value(self)?;
        if let Value::Object(map) = &mut value {
            map.remove("definitions");
            if !self.definitions.is_empty() {
                map.insert(
                    "definitions".to_owned(),
                    serde_json::to_value(
                        self.definitions
                            .iter()
                            .map(|source| &source.spec)
                            .collect::<Vec<_>>(),
                    )?,
                );
            }
        }
        Ok(value)
    }

    /// Check rules the types alone cannot express. The CLI reports these
    /// against the source files and the server refuses deployments that have
    /// any errors (warnings don't block). A configuration without errors comes
    /// back as `Validated`, which keeps what validation resolved so nothing
    /// downstream checks the same rules again. Otherwise the `Err` lists every
    /// issue, warnings included, for diagnostics.
    pub fn validate(&self, server: &ServerContext) -> Result<Validated<'_>, Vec<Issue>> {
        let mut issues = Vec::new();
        let public_url = match server {
            ServerContext::Known { public_url, .. } => Some(public_url.as_str()),
            ServerContext::Unknown => None,
        };
        let mattrax_available = !matches!(server, ServerContext::Known { mattrax: None, .. });
        let mattrax = match server {
            ServerContext::Known {
                mattrax: Some(sso), ..
            } => Some(sso),
            _ => None,
        };

        self.check_tenant(&mut issues);
        self.check_providers(public_url, &mut issues);
        self.check_sign_in_overlaps(public_url, mattrax, &mut issues);
        self.check_policy_sources(&mut issues);
        let role_permissions = self.check_roles(&mut issues);
        let access = self.check_access(mattrax_available, &role_permissions, &mut issues);

        if issues.iter().any(Issue::is_error) {
            return Err(issues);
        }
        let mut providers: Vec<ValidatedProvider<'_>> = self
            .tenant
            .providers
            .iter()
            .map(ValidatedProvider::Tenant)
            .collect();
        if let Some(sso) = mattrax.filter(|_| {
            self.tenant
                .access
                .iter()
                .any(|entry| entry.provider == MATTRAX_PROVIDER)
        }) {
            providers.push(ValidatedProvider::Mattrax(sso.clone()));
        }
        Ok(Validated {
            providers,
            access,
            warnings: issues,
        })
    }

    fn check_tenant(&self, issues: &mut Vec<Issue>) {
        let mut issue = |code: &'static str, pointer: String, message: String| {
            issues.push(Issue::error(code, pointer, message))
        };

        if self.tenant.name.trim().is_empty() {
            issue(
                "missing-name",
                "/tenant/name".to_owned(),
                "tenant name must not be empty".to_owned(),
            );
        }

        if let Some(management_host) = &self.tenant.management_host {
            let pointer = "/tenant/management_host".to_owned();
            let domain = self.tenant.domain.as_ref().map(Domain::as_str);
            match (
                management_host.as_plain().and_then(normalise_hostname),
                domain,
            ) {
                (None, _) if management_host.as_plain().is_none() => issue(
                    "management-host-invalid",
                    pointer,
                    "management_host must be plain text, not a secret reference".to_owned(),
                ),
                (None, _) => issue(
                    "management-host-invalid",
                    pointer,
                    "management_host must be a hostname such as enterpriseenrollment.example.com"
                        .to_owned(),
                ),
                (Some(_), None) => issue(
                    "management-host-needs-domain",
                    pointer,
                    "management_host needs a valid tenant.domain to be a subdomain of".to_owned(),
                ),
                (Some(host), Some(domain))
                    if host != domain && !host.ends_with(&format!(".{domain}")) =>
                {
                    issue(
                        "management-host-outside-domain",
                        pointer,
                        format!(
                            "management_host must be {domain} or a subdomain of it, so the domain's verification covers it"
                        ),
                    )
                }
                (Some(_), Some(_)) => {}
            }
        }

        if let Some(support) = &self.tenant.support {
            if support
                .name
                .as_plain()
                .is_some_and(|name| name.trim().is_empty())
            {
                issue(
                    "support-invalid-name",
                    "/tenant/support/name".to_owned(),
                    "support name must not be empty".to_owned(),
                );
            }
            if support
                .email
                .as_plain()
                .is_some_and(|email| Email::parse(email).is_err())
            {
                issue(
                    "support-invalid-email",
                    "/tenant/support/email".to_owned(),
                    "support email must be an email address".to_owned(),
                );
            }
        }

        if let Some(audit) = &self.tenant.audit
            && let Some(retention) = &audit.retention
            && parse_audit_retention(retention).is_none()
        {
            issue(
                "audit-invalid-retention",
                "/tenant/audit/retention".to_owned(),
                format!(
                    "`{retention}` is not a retention; write whole days and d, from 1d to 3650d, such as 90d"
                ),
            );
        }
    }

    fn check_providers(&self, public_url: Option<&str>, issues: &mut Vec<Issue>) {
        let mut issue = |code: &'static str, pointer: String, message: String| {
            issues.push(Issue::error(code, pointer, message))
        };

        let providers = self.tenant.providers.as_slice();
        for (index, provider) in providers.iter().enumerate() {
            let pointer = format!("/tenant/providers/{index}");
            if provider.id.trim().is_empty() {
                issue(
                    "provider-invalid-id",
                    format!("{pointer}/id"),
                    "provider id must not be empty".to_owned(),
                );
            } else if providers[..index]
                .iter()
                .any(|earlier| earlier.id == provider.id)
            {
                issue(
                    "provider-duplicate-id",
                    format!("{pointer}/id"),
                    format!("provider id `{}` is used more than once", provider.id),
                );
            }
            if provider.id == MATTRAX_PROVIDER {
                issue(
                    "provider-invalid-id",
                    format!("{pointer}/id"),
                    "`mattrax` names the built-in Mattrax SSO provider and can't be a tenant provider id"
                        .to_owned(),
                );
            }

            match (&provider.saml, &provider.oidc) {
                (Some(saml), None) => {
                    if saml.metadata.is_some() == saml.metadata_url.is_some() {
                        issue(
                            "provider-missing-settings",
                            format!("{pointer}/saml"),
                            "give exactly one of `metadata` or `metadata_url`".to_owned(),
                        );
                    }
                }
                (None, Some(oidc)) => {
                    if oidc.issuer.trim().is_empty() {
                        issue(
                            "provider-missing-settings",
                            format!("{pointer}/oidc/issuer"),
                            "an OpenID Connect provider needs an `issuer`".to_owned(),
                        );
                    }
                    if oidc.client_id.is_none() && oidc.client_secret.is_some() {
                        issue(
                            "provider-missing-settings",
                            format!("{pointer}/oidc/client_secret"),
                            "a token provider (no `client_id`) has no client secret".to_owned(),
                        );
                    }
                }
                _ => issue(
                    "provider-missing-settings",
                    pointer.clone(),
                    "a provider needs exactly one of `saml` or `oidc`".to_owned(),
                ),
            }

            if let Some(age) = &provider.max_session_age
                && parse_max_session_age(age).is_none()
            {
                issue(
                    "provider-invalid-max-session-age",
                    format!("{pointer}/max_session_age"),
                    format!(
                        "`{age}` is not a duration; write a number and s, m, h or d, such as 12h"
                    ),
                );
            }
        }
        let mut sign_in_keys: BTreeMap<String, usize> = BTreeMap::new();
        for (index, provider) in providers.iter().enumerate() {
            if !provider.is_token_provider()
                && let Some(key) = provider.identity_key(public_url)
                && sign_in_keys.insert(key, index).is_some()
            {
                issue(
                    "provider-duplicate-identity",
                    format!("/tenant/providers/{index}"),
                    "another provider in this tenant has the same identity (issuer and client, or metadata URL)".to_owned(),
                );
            }
        }
    }

    fn check_sign_in_overlaps(
        &self,
        public_url: Option<&str>,
        mattrax: Option<&MattraxSso>,
        issues: &mut Vec<Issue>,
    ) {
        let mut issue = |code: &'static str, pointer: String, message: String| {
            issues.push(Issue::error(code, pointer, message))
        };

        let providers = self.tenant.providers.as_slice();
        let sign_in: Vec<(&str, &str)> = providers
            .iter()
            .filter_map(|provider| provider.oidc.as_ref())
            .filter_map(|oidc| Some((oidc.issuer.as_str(), oidc.client_id.as_deref()?)))
            .collect();
        for (index, provider) in providers.iter().enumerate() {
            let pointer = format!("/tenant/providers/{index}");
            if let Some(oidc) = provider
                .oidc
                .as_ref()
                .filter(|oidc| oidc.client_id.is_none())
            {
                let Some(audience) = oidc.audience.as_deref().or(public_url) else {
                    continue;
                };
                let issuer = normalise_issuer(&oidc.issuer);
                if let Some(sso) = mattrax
                    && issuer == normalise_issuer(&sso.services_url)
                    && audience == sso.key_id
                {
                    issue(
                        "token-provider-overlaps-sign-in",
                        pointer,
                        "this token provider could have Mattrax SSO's issuer and audience, so ID tokens issued for sign-in would be accepted as bearer tokens".to_owned(),
                    );
                } else if sign_in.iter().any(|&(sign_in_issuer, client_id)| {
                    issuer == normalise_issuer(sign_in_issuer) && audience == client_id
                }) {
                    issue(
                        "token-provider-overlaps-sign-in",
                        pointer,
                        "this token provider's issuer and audience could match a sign-in provider's issuer and client, so sign-in tokens would be accepted as bearer tokens".to_owned(),
                    );
                }
            } else if let Some(sso) = mattrax
                && provider.identity_key(public_url).as_deref()
                    == Some(mattrax_identity(&sso.services_url, &sso.key_id).as_str())
            {
                issue(
                    "provider-is-mattrax",
                    pointer,
                    "this is Mattrax SSO, which is built in; use `provider: mattrax` instead"
                        .to_owned(),
                );
            }
        }
    }

    fn check_policy_sources(&self, issues: &mut Vec<Issue>) {
        let mut issue = |code: &'static str, pointer: String, message: String| {
            issues.push(Issue::error(code, pointer, message))
        };

        let mut policy_sources = BTreeSet::new();
        for (index, entry) in self.policies.iter().enumerate() {
            let source = entry.source();
            if !policy_sources.insert(source) {
                issue(
                    "duplicate-policy-source",
                    format!("/policies/{index}/source"),
                    format!("two policies use the same source key '{source}'"),
                );
            }
        }
    }

    fn check_roles<'a>(&'a self, issues: &mut Vec<Issue>) -> BTreeMap<&'a str, PermissionSet> {
        let mut issue = |code: &'static str, pointer: String, message: String| {
            issues.push(Issue::error(code, pointer, message))
        };

        let mut role_permissions: BTreeMap<&str, PermissionSet> = BTreeMap::new();
        for (name, permissions) in &self.tenant.roles {
            let pointer = format!("/tenant/roles/{name}");
            if mttx_domain::built_in_role(name).is_some() {
                issue(
                    "role-shadows-built-in",
                    pointer.clone(),
                    format!("`{name}` is a built-in role and can't be redefined"),
                );
            }
            let mut set = PermissionSet::new();
            for (index, permission) in permissions.iter().enumerate() {
                match Permission::parse(permission) {
                    Some(permission) => {
                        set.insert(permission);
                    }
                    None => issue(
                        "unknown-permission",
                        format!("{pointer}/{index}"),
                        format!("`{permission}` is not a permission; see the permissions list"),
                    ),
                }
            }
            role_permissions.insert(name.as_str(), set);
        }
        role_permissions
    }

    fn check_access<'a>(
        &'a self,
        mattrax_available: bool,
        role_permissions: &BTreeMap<&str, PermissionSet>,
        issues: &mut Vec<Issue>,
    ) -> Vec<ValidatedEntry<'a>> {
        let mut issue = |code: &'static str, pointer: String, message: String| {
            issues.push(Issue::error(code, pointer, message))
        };

        let providers = self.tenant.providers.as_slice();
        let role_known = |name: &str| {
            mttx_domain::built_in_role(name).is_some() || self.tenant.roles.contains_key(name)
        };
        let mut used_roles: BTreeMap<&str, bool> = self
            .tenant
            .roles
            .keys()
            .map(|k| (k.as_str(), false))
            .collect();
        let mut sign_in_admin = false;
        let mut validated_access = Vec::new();

        // Access.
        for (index, entry) in self.tenant.access.iter().enumerate() {
            let pointer = format!("/tenant/access/{index}");
            let mut roles: Vec<(&str, String)> = Vec::new();
            if let Some(role) = &entry.role {
                roles.push((role.as_str(), format!("{pointer}/role")));
            }
            for (role_index, role) in entry.roles.iter().enumerate() {
                roles.push((role.as_str(), format!("{pointer}/roles/{role_index}")));
            }
            if roles.is_empty() {
                issue(
                    "access-no-role",
                    pointer.clone(),
                    "an access entry must grant `role` or `roles`".to_owned(),
                );
            }
            let mut grants = PermissionSet::new();
            for (role, role_pointer) in &roles {
                if !role_known(role) {
                    issue(
                        "unknown-role",
                        role_pointer.clone(),
                        format!(
                            "`{role}` is neither a built-in role nor defined in `tenant.roles`"
                        ),
                    );
                    continue;
                }
                if let Some(used) = used_roles.get_mut(role) {
                    *used = true;
                }
                let permissions: PermissionSet = match mttx_domain::built_in_role(role) {
                    Some(built_in) => built_in.iter().copied().collect(),
                    None => role_permissions.get(role).cloned().unwrap_or_default(),
                };
                grants.extend(permissions);
            }

            let narrowed = entry.subject.is_some()
                || entry.email.is_some()
                || entry.email_domain.is_some()
                || !entry.claims.is_empty();

            if entry.provider == MATTRAX_PROVIDER {
                if !mattrax_available {
                    issue(
                        "mattrax-unavailable",
                        format!("{pointer}/provider"),
                        "`provider: mattrax` needs Mattrax Cloud Services, which this server has turned off".to_owned(),
                    );
                }
                if narrowed && mttx_domain::is_administrator(&grants) {
                    sign_in_admin = true;
                }
            } else {
                match providers.iter().find(|provider| provider.id == entry.provider) {
                    None => issue(
                        "access-unknown-provider",
                        format!("{pointer}/provider"),
                        format!("`{}` is not a provider in `tenant.providers`; use `mattrax` for Mattrax SSO", entry.provider),
                    ),
                    Some(provider) if provider.is_token_provider() && entry.subject.is_none() => issue(
                        "token-provider-needs-subject",
                        format!("{pointer}/subject"),
                        "entries on a token provider must pin `subject`, the token's exact `sub`; claims alone would match every token from that issuer".to_owned(),
                    ),
                    Some(provider) => {
                        if !provider.is_token_provider()
                            && narrowed
                            && mttx_domain::is_administrator(&grants)
                        {
                            sign_in_admin = true;
                        }
                    }
                }
            }
            if !narrowed {
                issue(
                    "access-not-narrowed",
                    pointer.clone(),
                    "name the people with `subject`, `email`, `email_domain` or `claims`"
                        .to_owned(),
                );
            }
            validated_access.push(ValidatedEntry {
                entry,
                administrator: mttx_domain::is_administrator(&grants),
                permissions: grants,
            });
        }

        if !sign_in_admin {
            issue(
                "sign-in-admin-required",
                "/tenant/access".to_owned(),
                "at least one administrator must be granted, with narrowing, through a sign-in provider (`mattrax` or a tenant sign-in provider)".to_owned(),
            );
        }
        for (name, used) in used_roles {
            if !used {
                issues.push(Issue::warning(
                    "unused-role",
                    format!("/tenant/roles/{name}"),
                    format!("no access entry grants `{name}`"),
                ));
            }
        }
        validated_access
    }
}

/// A configuration that passed validation against a server. Only
/// `ResolvedConfig::validate` makes one.
#[derive(Clone, Debug)]
pub struct Validated<'a> {
    /// The providers the configuration uses: the tenant's own, then `mattrax` when an access entry names it.
    pub providers: Vec<ValidatedProvider<'a>>,
    /// Every access entry, in document order.
    pub access: Vec<ValidatedEntry<'a>>,
    warnings: Vec<Issue>,
}

impl Validated<'_> {
    /// The warnings: risky settings that don't block a deployment.
    pub fn into_warnings(self) -> Vec<Issue> {
        self.warnings
    }
}

/// A provider a validated configuration uses.
#[derive(Clone, Debug)]
pub enum ValidatedProvider<'a> {
    /// Mattrax SSO, with the Cloud Services it signs in through.
    Mattrax(MattraxSso),
    /// One of the tenant's own providers.
    Tenant(&'a Provider),
}

/// An access entry with the permissions its roles grant.
#[derive(Clone, Debug)]
pub struct ValidatedEntry<'a> {
    pub entry: &'a AccessEntry,
    /// The permissions the entry's roles grant.
    pub permissions: PermissionSet,
    /// Whether those permissions make an administrator.
    pub administrator: bool,
}

/// The `tenant.android:` block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AndroidConfig {
    /// Android enrollment settings. Enrollment is off when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enrollment: Option<AndroidEnrollment>,
}

/// The `tenant.android.enrollment:` block.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AndroidEnrollment {
    /// How enrolled Android devices are managed. Defaults to `device_owner`.
    #[serde(default)]
    pub mode: AndroidEnrollmentMode,
}

/// How an Android device is managed. The same modes as `android-dm-policy`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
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
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AppleConfig {
    /// Apple enrollment settings. Enrollment is off when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enrollment: Option<AppleEnrollment>,
}

/// The `tenant.apple.enrollment:` block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AppleEnrollment {}

/// A secret reference in its resolved JSON form: `{"$secret": "name", "version": 1}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct ConfigSecretRef {
    #[serde(rename = "$secret")]
    pub name: SecretName,
    pub version: SecretVersion,
}

/// One entry in `policies:`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(untagged)]
pub enum PolicyEntry {
    Android(AndroidPolicy),
    Apple(ApplePolicy),
    Windows(WindowsPolicy),
}

/// The platform a policy targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PolicyPlatform {
    Android,
    Apple,
    Windows,
}

impl PolicyEntry {
    /// The entry's source key, which identifies it across deployments.
    pub fn source(&self) -> &PolicySource {
        match self {
            Self::Android(policy) => &policy.source,
            Self::Apple(policy) => &policy.source,
            Self::Windows(policy) => &policy.source,
        }
    }

    pub fn platform(&self) -> PolicyPlatform {
        match self {
            Self::Android(_) => PolicyPlatform::Android,
            Self::Apple(_) => PolicyPlatform::Apple,
            Self::Windows(_) => PolicyPlatform::Windows,
        }
    }
}

/// A policy's source key: its path relative to the configuration root, or the
/// explicit `id` of an Android policy. Never empty.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Type)]
#[serde(try_from = "String", into = "String")]
pub struct PolicySource(String);

impl PolicySource {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PolicySource {
    type Error = String;

    fn try_from(value: String) -> Result<Self, String> {
        if value.trim().is_empty() {
            return Err("policy source must not be empty".to_owned());
        }
        Ok(Self(value))
    }
}

impl From<PolicySource> for String {
    fn from(source: PolicySource) -> Self {
        source.0
    }
}

impl fmt::Display for PolicySource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One Apple policy loaded from a file and embedded in the resolved
/// configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct ApplePolicy {
    /// Path relative to the config root; stable identity.
    pub source: PolicySource,
    /// How the policy is compiled into a declaration.
    pub kind: apple_dm_policy::ApplePolicyKind,
    /// When true, skip signing profiles and send bytes exactly as written.
    #[serde(default)]
    pub raw: bool,
    /// Conditions that decide whether the policy applies to a device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conditions: Option<apple_dm_policy::PolicyConditions>,
    /// Validated content bytes.
    pub content: ApplePolicyContent,
    /// Whether Mattrax checks the file. When false, the profile and certificate
    /// checks are skipped and a profile is sent as written.
    #[serde(default = "default_true")]
    pub validate: bool,
}

/// One Windows policy loaded from a file and embedded in the resolved
/// configuration. The server compiles it into SyncML or a declared configuration
/// document when a deployment is created.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct WindowsPolicy {
    /// Path relative to the config root; stable identity.
    pub source: PolicySource,
    /// The policy bytes, validated against the Windows definitions when they are compiled.
    pub windows: WindowsPolicyContent,
    /// Whether Mattrax checks the file before it is deployed.
    #[serde(default = "default_true")]
    pub validate: bool,
}

/// Validated Windows policy bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct WindowsPolicyContent {
    /// The policy bytes, encoded as base64 in JSON.
    #[serde(with = "base64_bytes")]
    #[specta(type = String)]
    pub bytes: Vec<u8>,
}

/// Validated Apple policy bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ApplePolicyContent {
    /// The policy bytes, encoded as base64 in JSON.
    #[serde(with = "base64_bytes")]
    #[specta(type = String)]
    pub bytes: Vec<u8>,
}

impl ApplePolicyContent {
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self { bytes }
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

/// The `tenant:` block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TenantConfig {
    /// The Mattrax tenant identifier. Optional while a repository is being set up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "Option<String>"))]
    pub id: Option<TenantId>,
    /// The Mattrax server URL. Omitted for Mattrax Cloud.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<String>,
    pub name: String,
    /// Image used for branding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<Asset>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(with = "Option<String>"))]
    pub domain: Option<Domain>,
    /// Custom hostname for device management traffic, a subdomain of `domain` (or `domain` itself). Changing it strands Apple devices enrolled with the old one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub management_host: Option<Text>,
    /// Maximum number of enrolled devices across platforms. Unlimited when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_devices: Option<u32>,
    /// Who users are told to contact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub support: Option<Support>,
    /// Identity providers, for people (SAML or OIDC with `client_id`) and for CI (OIDC without one).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub providers: Vec<Provider>,
    /// Custom roles, by name, as lists of permissions. `administrator` and `self-enrollment` are built in.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub roles: BTreeMap<String, Vec<String>>,
    /// Who holds which roles. The first entry that matches a caller grants its roles.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub access: Vec<AccessEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub android: Option<AndroidConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apple: Option<AppleConfig>,
    /// Audit log settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit: Option<AuditConfig>,
}

/// The `audit:` block: how long the tenant's audit log keeps events.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AuditConfig {
    /// How long audit events are kept, such as `90d`. Default `90d`, from `1d` to `3650d`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retention: Option<String>,
}

/// One entry in `tenant.providers`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Provider {
    /// Identifier for the provider, unique within the tenant. Access entries name it.
    pub id: String,
    /// Name shown on the sign-in screen. Defaults to `id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<Text>,
    /// SAML settings. Exactly one of `saml` and `oidc` is set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saml: Option<SamlConfig>,
    /// OpenID Connect settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oidc: Option<OidcConfig>,
    /// How long a session through this provider lasts without a fresh check, such as `12h`. Defaults to `12h`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_session_age: Option<String>,
}

/// SAML settings. Give exactly one of the provider's metadata or its metadata URL.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SamlConfig {
    /// The provider's SAML metadata XML, with exactly one `EntityDescriptor`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Text>,
    /// URL to fetch the provider's SAML metadata from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata_url: Option<Text>,
}

/// OpenID Connect settings. Without `client_id` the provider is a token provider.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OidcConfig {
    /// The provider's issuer URL, used for discovery.
    pub issuer: String,
    /// Client ID registered with the provider. Sign-in providers only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// Client secret registered with the provider. Usually a secret reference.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<Text>,
    /// Token providers only: the `aud` bearer tokens must carry. Defaults to the server's public URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audience: Option<String>,
    /// Extra query parameters for the authorization request, such as `access_type`. They can't change `scope`, `state`, `nonce` or PKCE.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub authorization_params: BTreeMap<String, String>,
}

/// One entry in `tenant.access`: which people (or CI tokens) get which roles.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AccessEntry {
    /// A role to grant, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Roles to grant, by name. Combine with `role`, or use instead of it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<String>,
    /// The tenant provider's `id`, or `mattrax` for Mattrax SSO.
    pub provider: String,
    /// The provider's subject: `sub` for OIDC, the NameID for SAML.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// Only people whose verified email address equals this (ignoring case).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Only people whose verified email address is in this domain (ignoring case).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email_domain: Option<String>,
    /// Claims that must all match. Strings must be equal, arrays must contain the value, and nested objects match key by key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub claims: BTreeMap<String, ClaimValue>,
}

/// A claim value an access entry requires.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(untagged)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum ClaimValue {
    /// A string. Numbers can be written as strings too.
    Text(String),
    /// A number. Matches the claim when its decimal form is the same.
    Integer(i64),
    /// A boolean.
    Bool(bool),
    /// An array. Each entry must be present in the claim.
    Array(Vec<ClaimValue>),
    /// A nested object. Each key must match.
    Object(BTreeMap<String, ClaimValue>),
}

/// The `tenant.support:` block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Support {
    /// Name shown to users who need help.
    pub name: Text,
    /// Address users can write to.
    pub email: Text,
}

/// A string field, which may be written inline or reference a secret version.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(untagged)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub enum Text {
    /// A value written directly in the configuration.
    Plain(String),
    /// A reference to a secret version stored on the server.
    Secret {
        #[serde(rename = "$secret")]
        #[cfg_attr(feature = "schema", schemars(with = "String"))]
        name: SecretName,
        #[cfg_attr(feature = "schema", schemars(with = "std::num::NonZeroU32"))]
        version: SecretVersion,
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

    fn secret_ref(&self) -> Option<DomainSecretRef> {
        match self {
            Self::Plain(_) => None,
            Self::Secret { name, version } => Some(DomainSecretRef::new(name.clone(), *version)),
        }
    }
}

/// A binary asset referenced by the configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Asset {
    /// The file metadata, stored under the reserved `$file` key.
    #[serde(rename = "$file")]
    pub file: AssetFile,
}

/// Metadata for an uploaded asset.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AssetFile {
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub sha256: Sha256,
    /// Size of the asset in bytes.
    pub size: u64,
    /// Original file name, used for display.
    pub name: String,
}

/// One Android policy loaded from a file and embedded in the resolved
/// configuration. The server compiles it into declarations when a deployment
/// is created.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct AndroidPolicy {
    /// Source key: the policy's explicit `id` or its path relative to the
    /// configuration root.
    pub source: PolicySource,
    /// Described as an object of arbitrary JSON values; its fields are checked
    /// by `android-dm-policy` when the configuration is loaded.
    #[specta(type = serde_json::Map<String, Value>)]
    pub document: android_dm_policy::PolicyDocument,
    #[serde(default = "default_true")]
    pub validate: bool,
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use mttx_domain::{SecretName, Sha256};
    use serde_json::json;

    use super::*;

    const SECRETS: [&str; 3] = ["alpha", "beta-token", "gamma"];

    struct Choices {
        bytes: Vec<u8>,
        next: usize,
    }

    impl Choices {
        fn pick(&mut self, options: u8) -> u8 {
            let byte = self.bytes.get(self.next).copied().unwrap_or(0);
            self.next += 1;
            byte % options
        }

        fn present(&mut self) -> bool {
            self.pick(2) == 1
        }

        fn text(&mut self) -> Text {
            if self.present() {
                let name = SecretName::parse(SECRETS[usize::from(self.pick(3))]).expect("name");
                Text::Secret {
                    name,
                    version: SecretVersion::new(u32::from(self.pick(2)) + 1).expect("version"),
                }
            } else {
                Text::Plain("plain".to_owned())
            }
        }

        fn optional_text(&mut self) -> Option<Text> {
            self.present().then(|| self.text())
        }

        fn file(&mut self) -> AssetFile {
            AssetFile {
                sha256: Sha256::from_bytes(&[self.pick(3)]),
                size: 1,
                name: "logo.png".to_owned(),
            }
        }
    }

    fn generated_config(choices: &mut Choices) -> ResolvedConfig {
        let icon = choices.present().then(|| Asset {
            file: choices.file(),
        });
        let management_host = choices.optional_text();
        let support = choices.present().then(|| Support {
            name: choices.text(),
            email: choices.text(),
        });
        let mut providers = Vec::new();
        for index in 0..choices.pick(3) {
            providers.push(Provider {
                id: format!("provider-{index}"),
                name: choices.optional_text(),
                saml: choices.present().then(|| SamlConfig {
                    metadata: choices.optional_text(),
                    metadata_url: choices.optional_text(),
                }),
                oidc: choices.present().then(|| OidcConfig {
                    issuer: "https://issuer.example".to_owned(),
                    client_id: Some("client".to_owned()),
                    client_secret: choices.optional_text(),
                    audience: None,
                    authorization_params: BTreeMap::new(),
                }),
                max_session_age: None,
            });
        }
        let mut definitions = Vec::new();
        for _ in 0..choices.pick(3) {
            definitions.push(DefinitionSource {
                spec: DefinitionSourceSpec::Path {
                    path: "definitions".to_owned(),
                },
                bundle: Asset {
                    file: choices.file(),
                },
            });
        }
        let mut config = base();
        config.definitions = definitions;
        config.tenant.icon = icon;
        config.tenant.management_host = management_host;
        config.tenant.support = support;
        config.tenant.providers = providers;
        config
    }

    fn base() -> ResolvedConfig {
        ResolvedConfig {
            tenant: TenantConfig {
                id: None,
                server: None,
                name: "Tenant".to_owned(),
                icon: None,
                domain: None,
                management_host: None,
                max_devices: None,
                support: None,
                providers: Vec::new(),
                roles: BTreeMap::new(),
                access: Vec::new(),
                android: None,
                apple: None,
                audit: None,
            },
            policies: Vec::new(),
            definitions: Vec::new(),
        }
    }

    #[test]
    fn audit_retention_defaults_to_ninety_days() {
        assert_eq!(audit_retention_days(&base().tenant), 90);
    }

    /// A configuration with a sign-in provider, custom roles and access
    /// entries that validation accepts unless the choices make it invalid.
    fn generated_access_config(choices: &mut Choices) -> ResolvedConfig {
        let mut config = base();
        config.tenant.providers.push(Provider {
            id: "sign-in".to_owned(),
            name: None,
            saml: None,
            oidc: Some(OidcConfig {
                issuer: "https://issuer.example".to_owned(),
                client_id: Some("client".to_owned()),
                client_secret: None,
                audience: None,
                authorization_params: BTreeMap::new(),
            }),
            max_session_age: None,
        });
        let permissions: Vec<&str> = Permission::ALL
            .iter()
            .map(|permission| permission.name())
            .collect();
        for index in 0..choices.pick(3) {
            let granted = (0..choices.pick(4))
                .map(|_| {
                    let pick = choices.pick(u8::try_from(permissions.len()).expect("permissions"));
                    permissions[usize::from(pick)].to_owned()
                })
                .collect();
            config.tenant.roles.insert(format!("role-{index}"), granted);
        }
        let mut role_names = vec!["administrator".to_owned(), "self-enrollment".to_owned()];
        role_names.extend(config.tenant.roles.keys().cloned());
        let entry = |email: String, role: String| AccessEntry {
            role: Some(role),
            roles: Vec::new(),
            provider: "sign-in".to_owned(),
            subject: None,
            email: Some(email),
            email_domain: None,
            claims: BTreeMap::new(),
        };
        config.tenant.access.push(entry(
            "admin@example.com".to_owned(),
            "administrator".to_owned(),
        ));
        for index in 0..choices.pick(4) {
            let pick = choices.pick(u8::try_from(role_names.len()).expect("roles"));
            let role = role_names[usize::from(pick)].clone();
            config
                .tenant
                .access
                .push(entry(format!("person{index}@example.com"), role));
        }
        config
    }

    #[tear_pbt::test]
    fn validated_access_grants_the_union_of_its_roles(bytes: Vec<u8>) {
        let config = generated_access_config(&mut Choices { bytes, next: 0 });
        let Ok(validated) = config.validate(&ServerContext::Unknown) else {
            return;
        };
        assert_eq!(validated.access.len(), config.tenant.access.len());
        for (access, entry) in validated.access.iter().zip(&config.tenant.access) {
            let mut expected = PermissionSet::new();
            for role in entry.role.iter().chain(entry.roles.iter()) {
                match mttx_domain::built_in_role(role) {
                    Some(built_in) => expected.extend(built_in.iter().copied()),
                    None => expected.extend(
                        config
                            .tenant
                            .roles
                            .get(role)
                            .into_iter()
                            .flatten()
                            .filter_map(|name| Permission::parse(name)),
                    ),
                }
            }
            assert_eq!(access.entry, entry);
            assert_eq!(access.permissions, expected);
            assert_eq!(
                access.administrator,
                mttx_domain::is_administrator(&expected)
            );
        }
    }

    #[test]
    fn support_needs_a_name_and_an_email_address() {
        let mut config = base();
        config.tenant.support = Some(Support {
            name: Text::Plain("  ".to_owned()),
            email: Text::Plain("it at example".to_owned()),
        });
        let issues = config
            .validate(&ServerContext::Unknown)
            .err()
            .unwrap_or_default();
        let codes: Vec<_> = issues.iter().map(|issue| issue.code.as_ref()).collect();
        assert!(codes.contains(&"support-invalid-name"));
        assert!(codes.contains(&"support-invalid-email"));
    }

    #[test]
    fn every_asset_pointer_names_an_asset_field() {
        let mut config = base();
        config.tenant.icon = Some(Asset {
            file: AssetFile {
                sha256: Sha256::from_bytes(b"icon"),
                size: 4,
                name: "icon.png".to_owned(),
            },
        });
        let document = serde_json::to_value(&config).expect("serialize");
        for pointer in ASSET_POINTERS {
            let value = document
                .pointer(&format!("/{}", pointer.join("/")))
                .expect("asset pointer names a field");
            serde_json::from_value::<Asset>(value.clone()).expect("the field is an asset");
        }
    }

    #[tear_pbt::test]
    fn source_config_round_trips(bytes: Vec<u8>) {
        let mut choices = Choices { bytes, next: 0 };
        let tenant = generated_config(&mut choices).tenant;
        let policies: Vec<PolicySpec> = (0..choices.pick(3))
            .map(|index| PolicySpec {
                path: format!("policies/{index}.mobileconfig"),
                kind: choices
                    .present()
                    .then_some(apple_dm_policy::ApplePolicyKind::Declaration),
                raw: choices.present(),
                conditions: choices
                    .present()
                    .then(|| apple_dm_policy::PolicyConditions {
                        os: None,
                        os_version: Some(
                            apple_dm_policy::VersionConstraint::parse(">= 17").expect("valid"),
                        ),
                    }),
                validate: choices.present(),
            })
            .collect();
        let definitions = (0..choices.pick(3))
            .map(|index| match choices.pick(3) {
                0 => DefinitionSourceSpec::Github {
                    github: format!("mattrax/configurations@1.{index}.0"),
                },
                1 => DefinitionSourceSpec::Git {
                    git: "https://example.com/acme.git".to_owned(),
                    rev: "v2.0.1".to_owned(),
                    path: choices.present().then(|| "definitions".to_owned()),
                },
                _ => DefinitionSourceSpec::Path {
                    path: format!("definitions/{index}"),
                },
            })
            .collect();
        let source = SourceConfig {
            extends: None,
            tenant,
            policies,
            definitions,
        };
        let json = serde_json::to_value(&source).expect("serialize");
        let back: SourceConfig = serde_json::from_value(json).expect("deserialize");
        assert_eq!(back, source);
    }

    #[tear_pbt::test]
    fn github_definition_sources_take_exactly_a_semantic_version(major: u8, minor: u8, patch: u8) {
        let version = format!("{major}.{minor}.{patch}");
        let parsed = parse_github(&format!("mattrax/configurations@{version}")).expect("valid");
        assert_eq!(parsed.version.to_string(), version);
        assert!(parse_github(&format!("mattrax/configurations@v{version}")).is_err());
    }

    #[tear_pbt::test]
    fn a_policy_path_and_its_object_form_resolve_to_the_same_spec(bytes: Vec<u8>) {
        let path = String::from_utf8_lossy(&bytes).into_owned();
        let bare: PolicySpec = serde_json::from_value(json!(path)).expect("path");
        let object: PolicySpec = serde_json::from_value(json!({ "path": path })).expect("object");
        assert_eq!(bare, object);
        assert!(bare.validate);
    }

    #[tear_pbt::test]
    fn policy_entries_deserialise_as_their_own_variant(bytes: Vec<u8>) {
        let mut choices = Choices { bytes, next: 0 };
        let source =
            PolicySource::try_from(format!("policies/{}.yaml", choices.pick(3))).expect("source");
        let content = vec![choices.pick(255), choices.pick(255)];
        let kinds = [
            apple_dm_policy::ApplePolicyKind::Profile,
            apple_dm_policy::ApplePolicyKind::YamlProfile,
            apple_dm_policy::ApplePolicyKind::Declaration,
            apple_dm_policy::ApplePolicyKind::Certificate,
        ];
        let apple = PolicyEntry::Apple(ApplePolicy {
            source: source.clone(),
            kind: kinds[usize::from(choices.pick(4))],
            raw: choices.present(),
            conditions: None,
            content: ApplePolicyContent::from_bytes(content.clone()),
            validate: choices.present(),
        });
        let windows = PolicyEntry::Windows(WindowsPolicy {
            source,
            windows: WindowsPolicyContent { bytes: content },
            validate: choices.present(),
        });
        for entry in [apple, windows] {
            let json = serde_json::to_value(&entry).expect("serialize");
            let back: PolicyEntry = serde_json::from_value(json).expect("deserialize");
            assert_eq!(back, entry);
        }
    }

    #[tear_pbt::test]
    fn every_reference_is_a_secret_or_file_object_at_its_pointer(bytes: Vec<u8>) {
        let config = generated_config(&mut Choices { bytes, next: 0 });
        let document = serde_json::to_value(&config).expect("serialize");
        let references = config.references();
        for (secret, pointer) in &references.secrets {
            assert_eq!(
                document.pointer(pointer),
                Some(&json!({ "$secret": secret.name.as_str(), "version": secret.version })),
                "{pointer}"
            );
        }
        for (file, pointer) in &references.files {
            assert_eq!(
                document.pointer(pointer),
                Some(&json!({ "$file": file })),
                "{pointer}"
            );
        }
    }
}

#[cfg(test)]
mod audit_retention_tests {
    use super::*;

    #[tear_pbt::test]
    fn retention_is_accepted_exactly_from_one_to_3650_days(days: u32) {
        assert_eq!(
            parse_audit_retention(&format!("{days}d")).is_some(),
            (1..=MAX_AUDIT_RETENTION_DAYS).contains(&days)
        );
    }

    #[test]
    fn retention_must_be_whole_days() {
        assert_eq!(parse_audit_retention("90"), None);
        assert_eq!(parse_audit_retention("36h"), None);
        assert_eq!(parse_audit_retention("-1d"), None);
        assert_eq!(parse_audit_retention("d"), None);
    }
}
