//! Who a caller is, and what a tenant's access rules let them do (part 03).
//!
//! This module is the one place that matches callers against access entries.
//! Callers come from the auth guards in `auth.rs`; everything else asks
//! `CompiledAccess::accepts` and `CompiledAccess::permissions`.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;
use std::time::SystemTime;

use mttx_config_schema::{
    AccessEntry, ClaimValue, ConfigIssue, MATTRAX_PROVIDER, Provider, ResolvedConfig,
    ServerContext, parse_max_session_age,
};
use mttx_domain::{
    Actor, Email, Permission, PermissionSet, SessionId, Timestamp, is_administrator,
};
use mttx_domain::{SecretRef, TenantId};
use mttx_services_sdk::{Account, TenantAccess};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::sso::{self, ProviderRuntime};

/// How long a session lasts without a fresh check when its provider doesn't set `max_session_age`.
pub const DEFAULT_MAX_SESSION_AGE: u64 = 12 * 3600;

/// How long a session of `provider` lasts without a fresh check.
pub fn max_session_age(provider: &Provider) -> u64 {
    provider
        .max_session_age
        .as_deref()
        .and_then(parse_max_session_age)
        .unwrap_or(DEFAULT_MAX_SESSION_AGE)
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

/// A caller's sign-in through a sign-in provider: its stored session, none
/// for a Mattrax SSO ID token `mttx` presents, and when its claims were last
/// checked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRef {
    pub id: Option<SessionId>,
    pub claims_checked_at: Timestamp,
}

/// Where a session's sign-in came from: `mattrax`, or `<tenant>/<provider>`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Origin {
    Mattrax,
    Tenant(TenantId, String),
}

impl Origin {
    /// The tenant whose provider this is. Mattrax SSO has none.
    pub fn tenant(&self) -> Option<&TenantId> {
        match self {
            Self::Mattrax => None,
            Self::Tenant(tenant, _) => Some(tenant),
        }
    }

    /// The provider's `id`: `mattrax`, or the tenant provider's ID.
    pub fn provider_id(&self) -> &str {
        match self {
            Self::Mattrax => MATTRAX_PROVIDER,
            Self::Tenant(_, provider) => provider,
        }
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mattrax => f.write_str(MATTRAX_PROVIDER),
            Self::Tenant(tenant, provider) => write!(f, "{tenant}/{provider}"),
        }
    }
}

impl FromStr for Origin {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, String> {
        if value == MATTRAX_PROVIDER {
            return Ok(Self::Mattrax);
        }
        let (tenant, provider) = value
            .split_once('/')
            .ok_or_else(|| format!("'{value}' names no tenant provider"))?;
        let parsed = TenantId::parse(tenant).map_err(|error| error.to_string())?;
        if parsed.as_str() != tenant {
            return Err(format!("'{tenant}' is not a canonical tenant ID"));
        }
        Ok(Self::Tenant(parsed, provider.to_owned()))
    }
}

impl TryFrom<String> for Origin {
    type Error = String;

    fn try_from(value: String) -> Result<Self, String> {
        value.parse()
    }
}

impl From<Origin> for String {
    fn from(origin: Origin) -> Self {
        origin.to_string()
    }
}

/// One caller: an identity, and the sign-in it came through. Bearer tokens
/// from token providers have none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    pub identity: Identity,
    pub session: Option<SessionRef>,
}

/// A provider a tenant accepts, compiled to its identity key: one of its own, or `mattrax` when an access entry names it.
#[derive(Clone, Debug)]
pub struct CompiledProvider {
    pub id: String,
    pub identity: String,
    /// Token providers accept bearer tokens and never sessions.
    pub token: bool,
    pub max_session_age: u64,
    /// How a sign-in provider signs in. `None` for token providers and for `mattrax`, whose runtime the server holds.
    pub runtime: Option<ProviderRuntime>,
}

/// One access entry, compiled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledEntry {
    /// The identity key of the provider the entry names.
    pub provider: String,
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
#[derive(Clone, Debug)]
pub struct CompiledAccess {
    pub providers: Vec<CompiledProvider>,
    pub entries: Vec<CompiledEntry>,
    /// The earliest `validUntil` of the inline SAML metadata these rules use.
    pub valid_until: Option<Timestamp>,
}

impl CompiledAccess {
    /// Checks the configuration against the server and compiles its access
    /// entries. Inline SAML metadata is parsed against `now`.
    pub fn compile(
        config: &ResolvedConfig,
        server: &ServerContext,
        secrets: &BTreeMap<SecretRef, String>,
        now: SystemTime,
    ) -> Result<Self, Vec<ConfigIssue>> {
        let issues: Vec<ConfigIssue> = config
            .validate(server)
            .into_iter()
            .filter(|issue| !issue.warning)
            .collect();
        if !issues.is_empty() {
            return Err(issues);
        }

        let public_url = match server {
            ServerContext::Known { public_url, .. } => Some(public_url.as_str()),
            ServerContext::Unknown => None,
        };
        let mut providers = Vec::new();
        let mut valid_until: Option<Timestamp> = None;
        for provider in &config.tenant.providers {
            let settings_issue = |message: String| {
                vec![ConfigIssue {
                    code: "provider-missing-settings",
                    pointer: format!("/tenant/providers/{}", provider.id),
                    message,
                    warning: false,
                }]
            };
            let compiled = if provider.is_token_provider() {
                let identity = provider.identity_key(public_url).ok_or_else(|| {
                    settings_issue("the provider's settings are incomplete".to_owned())
                })?;
                CompiledProvider {
                    id: provider.id.clone(),
                    identity,
                    token: true,
                    max_session_age: max_session_age(provider),
                    runtime: None,
                }
            } else {
                let (runtime, until) =
                    sso::tenant_runtime(provider, secrets, now).map_err(settings_issue)?;
                valid_until = until.into_iter().chain(valid_until).min();
                CompiledProvider {
                    id: provider.id.clone(),
                    identity: runtime.identity.clone(),
                    token: false,
                    max_session_age: runtime.max_session_age,
                    runtime: Some(runtime),
                }
            };
            providers.push(compiled);
        }

        if config
            .tenant
            .access
            .iter()
            .any(|entry| entry.provider == MATTRAX_PROVIDER)
        {
            let identity = server.mattrax_identity().ok_or_else(|| {
                vec![ConfigIssue {
                    code: "mattrax-unavailable",
                    pointer: "/tenant/access".to_owned(),
                    message: "`provider: mattrax` needs Mattrax Cloud Services".to_owned(),
                    warning: false,
                }]
            })?;
            providers.push(CompiledProvider {
                id: MATTRAX_PROVIDER.to_owned(),
                identity,
                token: false,
                max_session_age: DEFAULT_MAX_SESSION_AGE,
                runtime: None,
            });
        }
        let mut entries = Vec::new();
        for entry in &config.tenant.access {
            let provider = {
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
                found.identity.clone()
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
            valid_until,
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
                self.providers.iter().any(|provider| {
                    !provider.token
                        && provider.identity == identity.provider
                        && u64::try_from(age).is_ok_and(|age| age <= provider.max_session_age)
                })
            }
        }
    }

    /// Access rules for a tenant with no active deployment: nobody gets in.
    pub fn empty() -> Self {
        Self {
            providers: Vec::new(),
            entries: Vec::new(),
            valid_until: None,
        }
    }

    /// Whether an access entry names `mattrax`, so the tenant offers Mattrax SSO.
    pub fn offers_mattrax(&self) -> bool {
        self.providers
            .iter()
            .any(|provider| provider.id == MATTRAX_PROVIDER)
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
        entry.provider == identity.provider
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
                let provider = &entry.provider;
                if let Some(subject) = &entry.subject {
                    return index_hash(provider, "subject", "", subject);
                }
                if let Some(email) = &entry.email {
                    return index_hash(provider, "email", "", email);
                }
                if let Some(domain) = &entry.email_domain {
                    return index_hash(provider, "email_domain", "", domain);
                }
                for (name, expected) in &entry.claims {
                    if let Some(value) = index_value(expected) {
                        return index_hash(provider, "claim", name, &value);
                    }
                }
                index_hash(provider, "any", "", "")
            })
            .collect();
        rows.sort_unstable();
        rows.dedup();
        rows
    }
}

/// The index hashes that find tenants a caller might be granted in, under
/// the caller's own provider.
pub fn lookup_hashes(identity: &Identity) -> Vec<[u8; 32]> {
    let mut hashes = Vec::new();
    let provider = identity.provider.as_str();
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

/// The identity a Mattrax account has on this server: the one a `mattrax` sign-in with
/// those ID token claims would have.
pub fn account_identity(mattrax_identity: &str, account: &Account) -> Identity {
    let claims = serde_json::json!({
        "sub": account.sub,
        "email": account.email,
        "email_verified": account.email_verified,
        "name": account.name,
    });
    crate::sessions::identity_from_claims(mattrax_identity, &account.sub, &claims)
}

/// Every tenant whose access grants the account anything, with its permission names.
pub fn account_access<'a>(
    mattrax_identity: &str,
    account: &Account,
    tenants: impl IntoIterator<Item = (&'a TenantId, &'a str, &'a CompiledAccess)>,
) -> Vec<TenantAccess> {
    let who = Who {
        identity: account_identity(mattrax_identity, account),
        session: None,
    };
    tenants
        .into_iter()
        .filter_map(|(tenant_id, name, access)| {
            let mut permissions: Vec<String> = access
                .permissions(&who)
                .iter()
                .map(|permission| permission.name().to_owned())
                .collect();
            permissions.sort();
            (!permissions.is_empty()).then(|| TenantAccess {
                tenant_id: tenant_id.clone(),
                name: name.to_owned(),
                permissions,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::collections::BTreeSet;

    use super::*;
    use serde_json::json;

    fn identity(claims: Value) -> Identity {
        Identity {
            provider: "oidc:https://idp.test#client".to_owned(),
            subject: "user-1".to_owned(),
            email: Some("alice@acme.test".to_owned()),
            claims: claims.as_object().unwrap().clone().into_iter().collect(),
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

    const MATTRAX: &str = "oidc:https://mattrax.example.test#https://mdm.example.test";
    const NAMES: [&str; 4] = ["ada", "bo", "cy", "émile"];
    const DOMAINS: [&str; 3] = ["example.com", "sub.example.com", "other.test"];

    fn permissions_from(bits: u16) -> PermissionSet {
        Permission::ALL
            .iter()
            .enumerate()
            .filter(|(index, _)| bits & (1 << (index % 16)) != 0)
            .map(|(_, permission)| *permission)
            .collect()
    }

    fn generated_entry(shape: u8, bits: u16) -> CompiledEntry {
        let name = NAMES[usize::from(shape >> 2) % NAMES.len()];
        let domain = DOMAINS[usize::from(shape >> 4) % DOMAINS.len()];
        let mut entry = CompiledEntry {
            provider: if shape & 0x80 == 0 {
                MATTRAX.to_owned()
            } else {
                "oidc:https://idp.example.test#mdm".to_owned()
            },
            subject: None,
            email: None,
            email_domain: None,
            claims: BTreeMap::new(),
            permissions: permissions_from(bits),
            administrator: false,
        };
        match shape % 3 {
            0 => entry.subject = Some(name.to_owned()),
            1 => entry.email = Some(format!("{name}@{domain}")),
            _ => entry.email_domain = Some(domain.to_owned()),
        }
        entry
    }

    #[tear_pbt::test]
    fn an_origin_displays_as_the_string_it_parses_from(
        provider: String,
        tenant: bool,
        text: String,
    ) {
        const TENANT: &str = "tnt_01JH6Z3Q8YV7M2K4D9R5T0W000";
        let origin = if tenant {
            Origin::Tenant(TenantId::parse(TENANT).unwrap(), provider)
        } else {
            Origin::Mattrax
        };
        assert_eq!(origin.to_string().parse::<Origin>(), Ok(origin.clone()));
        let lowercase = TENANT.to_ascii_lowercase();
        for candidate in [
            text.clone(),
            format!("{TENANT}/{text}"),
            format!("{lowercase}/{text}"),
        ] {
            if let Ok(parsed) = candidate.parse::<Origin>() {
                assert_eq!(parsed.to_string(), candidate);
            }
        }
    }

    #[tear_pbt::test]
    fn the_access_answer_is_the_evaluators_permissions_on_every_tenant(
        tenants: Vec<Vec<(u8, u16)>>,
        account: (u8, u8, bool, bool),
    ) {
        let compiled: Vec<(TenantId, String, CompiledAccess)> = tenants
            .iter()
            .enumerate()
            .map(|(index, entries)| {
                (
                    TenantId::parse(format!("tnt_01JH6Z3Q8YV7M2K4D9R5T0W{:03}", index % 1000))
                        .unwrap(),
                    format!("Tenant {index}"),
                    CompiledAccess {
                        providers: Vec::new(),
                        valid_until: None,
                        entries: entries
                            .iter()
                            .map(|(shape, bits)| generated_entry(*shape, *bits))
                            .collect(),
                    },
                )
            })
            .collect();
        let (name, domain, verified, shout) = account;
        let subject = NAMES[usize::from(name) % NAMES.len()];
        let address = format!("{subject}@{}", DOMAINS[usize::from(domain) % DOMAINS.len()]);
        let address = if shout {
            address.to_uppercase()
        } else {
            address
        };
        let who = Who {
            identity: Identity {
                provider: MATTRAX.to_owned(),
                subject: subject.to_owned(),
                email: verified.then(|| address.to_ascii_lowercase()),
                claims: BTreeMap::new(),
            },
            session: None,
        };
        let account = Account {
            sub: subject.to_owned(),
            email: address,
            email_verified: verified,
            name: Some("Someone".to_owned()),
        };
        let answer = account_access(
            MATTRAX,
            &account,
            compiled
                .iter()
                .map(|(id, name, access)| (id, name.as_str(), access)),
        );
        let mut answered = answer.iter();
        for (id, name, access) in &compiled {
            let evaluated: BTreeSet<String> = access
                .permissions(&who)
                .iter()
                .map(|permission| permission.name().to_owned())
                .collect();
            if evaluated.is_empty() {
                continue;
            }
            let entry = answered.next().unwrap();
            assert_eq!((&entry.tenant_id, &entry.name), (id, name));
            assert_eq!(
                entry.permissions.iter().cloned().collect::<BTreeSet<_>>(),
                evaluated
            );
        }
        assert!(answered.next().is_none());
    }
}
