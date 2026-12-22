//! Who a caller is, and what a tenant's access rules let them do (part 03).
//!
//! This module is the one place that matches callers against access entries.
//! Callers come from the auth guards in `auth.rs`; everything else asks
//! `CompiledAccess::accepts` and `CompiledAccess::permissions`.

use std::collections::BTreeMap;

use mttx_config_schema::{
    AccessEntry, ClaimValue, ConfigIssue, Provider, ResolvedConfig, ServerProvider,
    ServerProviderKind, parse_max_session_age,
};
use mttx_domain::{
    Actor, Email, Permission, PermissionSet, SessionId, Timestamp, is_administrator,
};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

/// The key for the server's own sign-in provider in tenant index rows.
pub const SERVER_KEY: &str = "server";

/// The server's sign-in provider, as the server knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerSignIn {
    pub kind: ServerProviderKind,
    /// Identity key, `oidc:{issuer}#{client_id}` or `saml:…`.
    pub identity: String,
    /// The public origin, the default token audience.
    pub public_url: String,
    /// Default session lifetime, `MATTRAX_SSO_MAX_SESSION_AGE`, in seconds.
    pub max_session_age: u64,
    /// Who may use `/login` and create tenants. `None` in cloud mode.
    pub login_claim: Option<LoginClaim>,
}

/// One rule of `MATTRAX_LOGIN_CLAIM`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginClaim {
    /// A claim equals a value, or an array claim contains it.
    Claim {
        name: String,
        value: ClaimValue,
    },
    Email(String),
    EmailDomain(String),
}

impl LoginClaim {
    /// Parses `name=value`, `email=…` or `email_domain=…`.
    pub fn parse(value: &str) -> Result<Self, String> {
        let (name, expected) = value
            .split_once('=')
            .ok_or_else(|| format!("MATTRAX_LOGIN_CLAIM `{value}` must be name=value"))?;
        let expected = expected.trim();
        if expected.is_empty() {
            return Err(format!("MATTRAX_LOGIN_CLAIM `{value}` has no value"));
        }
        Ok(match name.trim() {
            "email" => Self::Email(expected.to_ascii_lowercase()),
            "email_domain" => Self::EmailDomain(expected.to_ascii_lowercase()),
            name => Self::Claim {
                name: name.to_owned(),
                value: ClaimValue::Text(expected.to_owned()),
            },
        })
    }

    /// Whether `caller` satisfies the rule.
    pub fn matches(&self, caller: &Identity) -> bool {
        match self {
            Self::Email(email) => caller.email_is(email),
            Self::EmailDomain(domain) => caller.email_domain_is(domain),
            Self::Claim { name, value } => caller
                .claims
                .get(name)
                .is_some_and(|actual| claim_matches(actual, value)),
        }
    }
}

/// Who signed in or presented a token, as the provider asserted it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    /// The identity key of the provider.
    pub provider: String,
    /// The provider's subject (`sub` or the NameID).
    pub subject: String,
    /// The verified email address, lowercased.
    pub email: Option<String>,
    /// The verified claims, as JSON.
    pub claims: BTreeMap<String, Value>,
    /// Whether the identity came through the server's provider.
    pub via_server: bool,
}

impl Identity {
    /// The identity as the API reports it to handlers.
    pub fn actor(&self) -> Actor {
        Actor {
            provider: self.provider.clone(),
            subject: self.subject.clone(),
            email: self
                .email
                .as_deref()
                .and_then(|email| Email::parse(email).ok()),
        }
    }

    fn email_is(&self, expected: &str) -> bool {
        self.email.as_deref() == Some(expected)
    }

    fn email_domain_is(&self, domain: &str) -> bool {
        self.email
            .as_deref()
            .and_then(|email| email.rsplit_once('@'))
            .is_some_and(|(_, email_domain)| email_domain == domain)
    }
}

/// A caller's session: its id, origin and when its claims were last checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRef {
    pub id: SessionId,
    /// `server`, `server@<tenant_id>` or `<tenant_id>/<provider_id>`.
    pub origin: String,
    pub claims_checked_at: Timestamp,
}

/// One caller: an identity, and the session it came through. Bearer tokens
/// have no session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    pub identity: Identity,
    pub session: Option<SessionRef>,
}

/// A tenant provider, compiled to its identity key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledProvider {
    pub id: String,
    pub identity: String,
    /// Token providers accept bearer tokens and never sessions.
    pub token: bool,
    pub max_session_age: u64,
}

/// Which provider an access entry names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryProvider {
    /// `provider: server`.
    Server,
    /// A tenant provider, by identity key.
    Tenant(String),
}

/// One access entry, compiled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledEntry {
    pub provider: EntryProvider,
    pub subject: Option<String>,
    pub email: Option<String>,
    pub email_domain: Option<String>,
    pub claims: BTreeMap<String, ClaimValue>,
    /// The permissions this entry's roles grant.
    pub permissions: PermissionSet,
    /// Whether the entry grants an administrator.
    pub administrator: bool,
}

/// A tenant's access rules, ready to evaluate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledAccess {
    pub providers: Vec<CompiledProvider>,
    pub entries: Vec<CompiledEntry>,
    server: ServerSignIn,
}

impl CompiledAccess {
    /// Checks the configuration against the server and compiles its access
    /// entries. `saml_identity` gives the identity key of a SAML provider
    /// whose metadata is inline, which needs its certificates.
    pub fn compile(
        config: &ResolvedConfig,
        server: &ServerSignIn,
        saml_identity: impl Fn(&Provider) -> Result<String, String>,
    ) -> Result<Self, Vec<ConfigIssue>> {
        let issues: Vec<ConfigIssue> = config
            .validate(&ServerProvider::Known {
                kind: server.kind.clone(),
                public_url: server.public_url.clone(),
            })
            .into_iter()
            .filter(|issue| !issue.warning)
            .collect();
        if !issues.is_empty() {
            return Err(issues);
        }

        let mut providers = Vec::new();
        for provider in &config.tenant.providers {
            let identity = match provider
                .saml
                .as_ref()
                .and_then(|saml| saml.metadata.as_ref())
            {
                Some(_) => saml_identity(provider).map_err(|message| {
                    vec![ConfigIssue {
                        code: "provider-missing-settings",
                        pointer: format!("/tenant/providers/{}", provider.id),
                        message,
                        warning: false,
                    }]
                })?,
                None => provider
                    .identity_key(Some(&server.public_url))
                    .ok_or_else(|| {
                        vec![ConfigIssue {
                            code: "provider-missing-settings",
                            pointer: format!("/tenant/providers/{}", provider.id),
                            message: "the provider's settings are incomplete".to_owned(),
                            warning: false,
                        }]
                    })?,
            };
            let max_session_age = provider
                .max_session_age
                .as_deref()
                .and_then(parse_max_session_age)
                .unwrap_or(server.max_session_age);
            providers.push(CompiledProvider {
                id: provider.id.clone(),
                identity,
                token: provider.is_token_provider(),
                max_session_age,
            });
        }

        let mut entries = Vec::new();
        for entry in &config.tenant.access {
            let provider = if entry.provider == "server" {
                EntryProvider::Server
            } else {
                let found = providers
                    .iter()
                    .find(|candidate| candidate.id == entry.provider)
                    .ok_or_else(|| {
                        vec![ConfigIssue {
                            code: "access-unknown-provider",
                            pointer: format!("/tenant/access/{}", entries.len()),
                            message: format!("access names unknown provider `{}`", entry.provider),
                            warning: false,
                        }]
                    })?;
                EntryProvider::Tenant(found.identity.clone())
            };
            let (permissions, administrator) = entry_permissions(config, entry);
            entries.push(CompiledEntry {
                provider,
                subject: entry.subject.clone(),
                email: entry.email.as_ref().map(|email| email.to_ascii_lowercase()),
                email_domain: entry
                    .email_domain
                    .as_ref()
                    .map(|domain| domain.to_ascii_lowercase()),
                claims: entry.claims.clone(),
                permissions,
                administrator,
            });
        }

        Ok(Self {
            providers,
            entries,
            server: server.clone(),
        })
    }

    /// Whether a caller may be accepted by this tenant at all: the rules of
    /// part 02, "A tenant accepts a session when both of these hold". A bearer
    /// token is accepted by its token provider, and needs no session age.
    pub fn accepts(&self, caller: &Who, now: Timestamp) -> bool {
        let identity = &caller.identity;
        match &caller.session {
            None => self
                .providers
                .iter()
                .any(|provider| provider.token && provider.identity == identity.provider),
            Some(session) => {
                let age = now.unix_timestamp() - session.claims_checked_at.unix_timestamp();
                if age < 0 {
                    return false;
                }
                if identity.via_server {
                    let uses_server = self
                        .entries
                        .iter()
                        .any(|entry| entry.provider == EntryProvider::Server);
                    return uses_server
                        && u64::try_from(age).is_ok_and(|age| age <= self.server.max_session_age);
                }
                self.providers.iter().any(|provider| {
                    !provider.token
                        && provider.identity == identity.provider
                        && u64::try_from(age).is_ok_and(|age| age <= provider.max_session_age)
                })
            }
        }
    }

    /// Access rules for a tenant with no active deployment: nobody gets in.
    pub fn empty(server: &ServerSignIn) -> Self {
        Self {
            providers: Vec::new(),
            entries: Vec::new(),
            server: server.clone(),
        }
    }

    /// Whether any access entry names the server's provider.
    pub fn uses_server(&self) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.provider == EntryProvider::Server)
    }

    /// The permissions the caller holds here: the union over every entry that matches them.
    pub fn permissions(&self, caller: &Who) -> PermissionSet {
        let mut granted = PermissionSet::new();
        for entry in &self.entries {
            if self.entry_matches(entry, &caller.identity) {
                granted.extend(entry.permissions.iter().copied());
            }
        }
        granted
    }

    /// Whether any entry that matches the caller grants an administrator.
    pub fn administrator(&self, caller: &Who) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.administrator && self.entry_matches(entry, &caller.identity))
    }

    fn entry_matches(&self, entry: &CompiledEntry, identity: &Identity) -> bool {
        let provider_matches = match &entry.provider {
            EntryProvider::Server => identity.via_server,
            EntryProvider::Tenant(key) => identity.provider == *key,
        };
        provider_matches
            && entry
                .subject
                .as_ref()
                .is_none_or(|subject| *subject == identity.subject)
            && entry
                .email
                .as_ref()
                .is_none_or(|email| identity.email_is(email))
            && entry
                .email_domain
                .as_ref()
                .is_none_or(|domain| identity.email_domain_is(domain))
            && entry.claims.iter().all(|(name, expected)| {
                identity
                    .claims
                    .get(name)
                    .is_some_and(|actual| claim_matches(actual, expected))
            })
    }

    /// The access index rows for this tenant (part 03, "Tenant index"). Each
    /// entry contributes one row, from its most selective condition.
    pub fn index_rows(&self) -> Vec<[u8; 32]> {
        let mut rows: Vec<[u8; 32]> = self
            .entries
            .iter()
            .map(|entry| {
                let provider = match &entry.provider {
                    EntryProvider::Server => SERVER_KEY.to_owned(),
                    EntryProvider::Tenant(key) => key.clone(),
                };
                if let Some(subject) = &entry.subject {
                    return index_hash(&provider, "subject", "", subject);
                }
                if let Some(email) = &entry.email {
                    return index_hash(&provider, "email", "", email);
                }
                if let Some(domain) = &entry.email_domain {
                    return index_hash(&provider, "email_domain", "", domain);
                }
                for (name, expected) in &entry.claims {
                    if let Some(value) = index_value(expected) {
                        return index_hash(&provider, "claim", name, &value);
                    }
                }
                index_hash(&provider, "any", "", "")
            })
            .collect();
        rows.sort_unstable();
        rows.dedup();
        rows
    }
}

/// The index hashes that find tenants a caller might be granted in. The
/// caller looks up its own provider, and `server` when it came through it.
pub fn lookup_hashes(identity: &Identity) -> Vec<[u8; 32]> {
    let mut providers = vec![identity.provider.as_str()];
    if identity.via_server {
        providers.push(SERVER_KEY);
    }
    let mut hashes = Vec::new();
    for provider in providers {
        hashes.push(index_hash(provider, "any", "", ""));
        hashes.push(index_hash(provider, "subject", "", &identity.subject));
        if let Some(email) = &identity.email {
            hashes.push(index_hash(provider, "email", "", email));
            if let Some((_, domain)) = email.rsplit_once('@') {
                hashes.push(index_hash(provider, "email_domain", "", domain));
            }
        }
        for (name, value) in &identity.claims {
            for scalar in scalars(value) {
                hashes.push(index_hash(provider, "claim", name, &scalar));
            }
        }
    }
    hashes.sort_unstable();
    hashes.dedup();
    hashes
}

/// `sha256(provider | kind | name | value)`, the one encoding both sides use.
pub fn index_hash(provider: &str, kind: &str, name: &str, value: &str) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for part in [provider, kind, name, value] {
        hasher.update(part.as_bytes());
        hasher.update([0x1f]);
    }
    hasher.finalize().into()
}

fn index_value(expected: &ClaimValue) -> Option<String> {
    match expected {
        ClaimValue::Text(text) => Some(text.clone()),
        ClaimValue::Integer(number) => Some(number.to_string()),
        ClaimValue::Bool(flag) => Some(flag.to_string()),
        ClaimValue::Array(items) => items.first().and_then(index_value),
        ClaimValue::Object(_) => None,
    }
}

/// The scalar strings a JSON claim can be matched by: arrays flatten.
fn scalars(value: &Value) -> Vec<String> {
    match value {
        Value::String(text) => vec![text.clone()],
        Value::Number(number) => vec![number.to_string()],
        Value::Bool(flag) => vec![flag.to_string()],
        Value::Array(items) => items.iter().flat_map(scalars).collect(),
        Value::Null | Value::Object(_) => Vec::new(),
    }
}

/// Whether a JSON claim satisfies an expected value. Strings must be equal,
/// numbers compare as decimal strings, arrays must contain every expected
/// item, and nested objects match key by key.
pub fn claim_matches(actual: &Value, expected: &ClaimValue) -> bool {
    match (actual, expected) {
        (Value::Array(items), ClaimValue::Array(wanted)) => wanted
            .iter()
            .all(|expected| items.iter().any(|item| claim_matches(item, expected))),
        (Value::Array(items), scalar) => items.iter().any(|item| claim_matches(item, scalar)),
        (Value::Object(object), ClaimValue::Object(wanted)) => {
            wanted.iter().all(|(key, expected)| {
                object
                    .get(key)
                    .is_some_and(|actual| claim_matches(actual, expected))
            })
        }
        (Value::String(text), ClaimValue::Text(wanted)) => text == wanted,
        (Value::String(text), ClaimValue::Integer(wanted)) => *text == wanted.to_string(),
        (Value::Number(number), ClaimValue::Text(wanted)) => number.to_string() == *wanted,
        (Value::Number(number), ClaimValue::Integer(wanted)) => {
            number.to_string() == wanted.to_string()
        }
        (Value::Bool(flag), ClaimValue::Bool(wanted)) => flag == wanted,
        (Value::Bool(flag), ClaimValue::Text(wanted)) => flag.to_string() == *wanted,
        _ => false,
    }
}

/// The permissions an access entry grants, and whether they make an administrator.
fn entry_permissions(config: &ResolvedConfig, entry: &AccessEntry) -> (PermissionSet, bool) {
    let mut permissions = PermissionSet::new();
    for role in entry.role.iter().chain(entry.roles.iter()) {
        if let Some(built_in) = mttx_domain::built_in_role(role) {
            permissions.extend(built_in.iter().copied());
        } else if let Some(custom) = config.tenant.roles.get(role) {
            permissions.extend(custom.iter().filter_map(|name| Permission::parse(name)));
        }
    }
    let administrator = is_administrator(&permissions);
    (permissions, administrator)
}

/// Whether a JSON claim in a login rule's email field is an email address.
pub fn verified_email(value: &str) -> Option<String> {
    Email::parse(value)
        .ok()
        .map(|email| email.as_str().to_owned())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use serde_json::json;

    fn identity(claims: Value) -> Identity {
        Identity {
            provider: "oidc:https://idp.test#client".to_owned(),
            subject: "user-1".to_owned(),
            email: Some("alice@acme.test".to_owned()),
            claims: claims.as_object().unwrap().clone().into_iter().collect(),
            via_server: false,
        }
    }

    #[test]
    fn arrays_must_contain_the_expected_value() {
        let groups = json!(["it-admins", "staff"]);
        assert!(claim_matches(
            &groups,
            &ClaimValue::Text("it-admins".into())
        ));
        assert!(!claim_matches(&groups, &ClaimValue::Text("finance".into())));
        assert!(claim_matches(
            &groups,
            &ClaimValue::Array(vec![ClaimValue::Text("staff".into())])
        ));
        assert!(!claim_matches(
            &groups,
            &ClaimValue::Array(vec![
                ClaimValue::Text("staff".into()),
                ClaimValue::Text("finance".into())
            ])
        ));
    }

    #[test]
    fn numbers_compare_as_decimal_strings_and_nested_objects_match_key_by_key() {
        assert!(claim_matches(
            &json!(123456789),
            &ClaimValue::Text("123456789".into())
        ));
        assert!(claim_matches(
            &json!("123456789"),
            &ClaimValue::Integer(123_456_789)
        ));
        let aws = json!({"https://sts.amazonaws.com/": {"account": "123456789012", "role": "deploy", "extra": 1}});
        let wanted = ClaimValue::Object(BTreeMap::from([(
            "account".to_owned(),
            ClaimValue::Text("123456789012".into()),
        )]));
        assert!(claim_matches(
            aws.get("https://sts.amazonaws.com/").unwrap(),
            &wanted
        ));
        assert!(!claim_matches(&json!({"account": "1"}), &wanted));
    }

    #[test]
    fn login_claim_rules_parse_and_match() {
        let caller = identity(json!({"groups": ["it"]}));
        assert!(LoginClaim::parse("groups=it").unwrap().matches(&caller));
        assert!(
            LoginClaim::parse("email=ALICE@acme.test")
                .unwrap()
                .matches(&caller)
        );
        assert!(
            LoginClaim::parse("email_domain=acme.test")
                .unwrap()
                .matches(&caller)
        );
        assert!(
            !LoginClaim::parse("email_domain=other.test")
                .unwrap()
                .matches(&caller)
        );
        assert!(LoginClaim::parse("groups").is_err());
    }

    #[test]
    fn index_hashes_of_a_caller_include_the_rows_of_its_matching_entries() {
        let caller = identity(json!({"repository": "acme/fleet", "groups": ["it"]}));
        let hashes = lookup_hashes(&caller);
        let row = index_hash(&caller.provider, "subject", "", "user-1");
        assert!(hashes.contains(&row));
        let other = index_hash(&caller.provider, "subject", "", "someone-else");
        assert!(!hashes.contains(&other));
    }

    #[test]
    fn email_and_domain_are_compared_ignoring_case() {
        let caller = identity(json!({}));
        assert!(caller.email_is("alice@acme.test"));
        assert!(caller.email_domain_is("acme.test"));
        assert!(!caller.email_domain_is("acme"));
    }
}
