//! The resolved configuration schema.
//!
//! These types are shared by the CLI and the server: the CLI validates against
//! them to produce source diagnostics, and the server validates the resolved
//! JSON document before storing a deployment.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use mttx_domain::{
    Issue, Permission, PermissionSet, SecretName, SecretRef as DomainSecretRef, Sha256, TenantId,
};
use serde::{Deserialize, Serialize};
use specta::Type;

/// The root of a resolved tenant configuration.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct ResolvedConfig {
    pub tenant: TenantConfig,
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
    /// A warning reports something risky that doesn't stop a deployment.
    pub warning: bool,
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

fn could_be_equal(left: Option<&str>, right: Option<&str>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => normalise_issuer(left) == normalise_issuer(right),
        _ => true,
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
            let issuer = oidc.issuer.as_plain()?;
            return match &oidc.client_id {
                Some(client_id) => Some(oidc_identity(issuer, client_id.as_plain()?)),
                None => {
                    let audience = match &oidc.audience {
                        Some(audience) => audience.as_plain()?.to_owned(),
                        None => public_url?.to_owned(),
                    };
                    Some(oidc_token_identity(issuer, &audience))
                }
            };
        }
        let metadata_url = self.saml.as_ref()?.metadata_url.as_ref()?;
        Some(format!("saml:{}", metadata_url.as_plain()?))
    }
}

impl ResolvedConfig {
    /// Check rules the types alone cannot express. The CLI reports these
    /// against the source files and the server refuses deployments that have
    /// any errors (warnings don't block).
    pub fn validate(&self, server: &ServerContext) -> Vec<ConfigIssue> {
        let mut issues = Vec::new();
        let mut issue = |code, pointer: String, message: String| {
            issues.push(ConfigIssue {
                code,
                pointer,
                message,
                warning: false,
            })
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
            let domain = self
                .tenant
                .domain
                .as_ref()
                .and_then(Text::as_plain)
                .and_then(normalise_hostname);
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

        let public_url = match server {
            ServerContext::Known { public_url, .. } => Some(public_url.as_str()),
            ServerContext::Unknown => None,
        };
        let mattrax_available = !matches!(server, ServerContext::Known { mattrax: None, .. });

        // Providers.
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
                    if oidc
                        .issuer
                        .as_plain()
                        .is_some_and(|issuer| issuer.trim().is_empty())
                    {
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
        let mattrax = match server {
            ServerContext::Known {
                mattrax: Some(sso), ..
            } => Some(sso),
            _ => None,
        };
        let sign_in_audiences: Vec<(Option<&str>, Option<&str>)> = providers
            .iter()
            .filter(|provider| !provider.is_token_provider())
            .filter_map(|provider| provider.oidc.as_ref())
            .map(|oidc| {
                (
                    oidc.issuer.as_plain(),
                    oidc.client_id.as_ref().and_then(Text::as_plain),
                )
            })
            .collect();
        for (index, provider) in providers.iter().enumerate() {
            let pointer = format!("/tenant/providers/{index}");
            if provider.is_token_provider() {
                let Some(oidc) = &provider.oidc else { continue };
                let issuer = oidc.issuer.as_plain();
                let audience = match &oidc.audience {
                    Some(audience) => Some(audience.as_plain()),
                    None => public_url.map(Some),
                };
                let Some(audience) = audience else { continue };
                if let Some(sso) = mattrax
                    && could_be_equal(issuer, Some(&sso.services_url))
                    && could_be_equal(audience, Some(&sso.key_id))
                {
                    issue(
                        "token-provider-overlaps-sign-in",
                        pointer,
                        "this token provider could have Mattrax SSO's issuer and audience, so ID tokens issued for sign-in would be accepted as bearer tokens".to_owned(),
                    );
                } else if sign_in_audiences.iter().any(|(sign_in_issuer, client_id)| {
                    could_be_equal(issuer, *sign_in_issuer) && could_be_equal(audience, *client_id)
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

        // Roles.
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
                issues.push(ConfigIssue {
                    code: "unused-role",
                    pointer: format!("/tenant/roles/{name}"),
                    message: format!("no access entry grants `{name}`"),
                    warning: true,
                });
            }
        }

        issues
    }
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
pub struct AppleEnrollment {}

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
    /// Custom hostname for device management traffic, a subdomain of `domain` (or `domain` itself). Changing it strands Apple devices enrolled with the old one.
    #[serde(default)]
    pub management_host: Option<Text>,
    /// Maximum number of enrolled devices across platforms. Unlimited when absent.
    #[serde(default)]
    pub max_devices: Option<u32>,
    /// Who users are told to contact.
    #[serde(default)]
    pub support: Option<Support>,
    /// Identity providers, for people (SAML or OIDC with `client_id`) and for CI (OIDC without one).
    #[serde(default)]
    pub providers: Vec<Provider>,
    /// Custom roles, by name, as lists of permissions. `administrator` and `self-enrollment` are built in.
    #[serde(default)]
    pub roles: BTreeMap<String, Vec<String>>,
    /// Who holds which roles. The first entry that matches a caller grants its roles.
    #[serde(default)]
    pub access: Vec<AccessEntry>,
    #[serde(default)]
    pub android: Option<AndroidConfig>,
    #[serde(default)]
    pub apple: Option<AppleConfig>,
}

/// One entry in `tenant.providers`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct Provider {
    /// Identifier for the provider, unique within the tenant. Access entries name it.
    pub id: String,
    /// Name shown on the sign-in screen. Defaults to `id`.
    #[serde(default)]
    pub name: Option<Text>,
    /// SAML settings. Exactly one of `saml` and `oidc` is set.
    #[serde(default)]
    pub saml: Option<SamlConfig>,
    /// OpenID Connect settings.
    #[serde(default)]
    pub oidc: Option<OidcConfig>,
    /// How long a session through this provider lasts without a fresh check, such as `12h`. Defaults to `12h`.
    #[serde(default)]
    pub max_session_age: Option<String>,
}

/// SAML settings. Give exactly one of the provider's metadata or its metadata URL.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct SamlConfig {
    /// The provider's SAML metadata XML, with exactly one `EntityDescriptor`.
    #[serde(default)]
    pub metadata: Option<Text>,
    /// URL to fetch the provider's SAML metadata from.
    #[serde(default)]
    pub metadata_url: Option<Text>,
}

/// OpenID Connect settings. Without `client_id` the provider is a token provider.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct OidcConfig {
    /// The provider's issuer URL, used for discovery.
    pub issuer: Text,
    /// Client ID registered with the provider. Sign-in providers only.
    #[serde(default)]
    pub client_id: Option<Text>,
    /// Client secret registered with the provider. Usually a secret reference.
    #[serde(default)]
    pub client_secret: Option<Text>,
    /// Token providers only: the `aud` bearer tokens must carry. Defaults to the server's public URL.
    #[serde(default)]
    pub audience: Option<Text>,
    /// Extra query parameters for the authorization request, such as `access_type`. They can't change `scope`, `state`, `nonce` or PKCE.
    #[serde(default)]
    pub authorization_params: BTreeMap<String, String>,
}

/// One entry in `tenant.access`: which people (or CI tokens) get which roles.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(deny_unknown_fields)]
pub struct AccessEntry {
    /// A role to grant, by name.
    #[serde(default)]
    pub role: Option<String>,
    /// Roles to grant, by name. Combine with `role`, or use instead of it.
    #[serde(default)]
    pub roles: Vec<String>,
    /// The tenant provider's `id`, or `mattrax` for Mattrax SSO.
    pub provider: String,
    /// The provider's subject: `sub` for OIDC, the NameID for SAML.
    #[serde(default)]
    pub subject: Option<String>,
    /// Only people whose verified email address equals this (ignoring case).
    #[serde(default)]
    pub email: Option<String>,
    /// Only people whose verified email address is in this domain (ignoring case).
    #[serde(default)]
    pub email_domain: Option<String>,
    /// Claims that must all match. Strings must be equal, arrays must contain the value, and nested objects match key by key.
    #[serde(default)]
    pub claims: BTreeMap<String, ClaimValue>,
}

/// A claim value an access entry requires.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(untagged)]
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
pub struct Support {
    /// Name shown to users who need help.
    pub name: Text,
    /// Address users can write to.
    pub email: Text,
}

/// Normalises a hostname: lowercase, without one trailing dot. `None` unless it is
/// dot-separated labels of ASCII letters, digits and hyphens, none starting or ending
/// with a hyphen, within the length limits of DNS.
pub fn normalise_hostname(value: &str) -> Option<String> {
    let value = value.trim();
    let host = value
        .strip_suffix('.')
        .unwrap_or(value)
        .to_ascii_lowercase();
    if host.is_empty() || host.len() > 253 {
        return None;
    }
    host.split('.')
        .all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
        .then_some(host)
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
