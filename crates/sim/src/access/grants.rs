//! The grants a generated configuration holds: the token providers, SAML provider and access entries a deployment describes. Stored with the deployment model and shared by the configuration and its judges.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::access::people::{Actor, Grant, Role};

/// The public URL the replicas answer for. DPoP proofs name it.
pub const PUBLIC_URL: &str = "http://mattrax.test";
/// The client ID the tenants' `sso` provider is configured with.
pub const CLIENT_ID: &str = "mattrax";
use serde_json::{Value, json};

/// Parts of a generated configuration that other modules own and test.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Extras {
    /// Turn on Apple enrollment.
    #[serde(default)]
    pub apple: bool,
    /// Claim `example.test` as the tenant's domain, for enrollment by email.
    #[serde(default)]
    pub domain: bool,
    /// Token providers and the roles they grant.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ci: Vec<CiGrant>,
    /// A SAML sign-in provider and the roles it grants.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saml: Option<SamlGrant>,
}

impl Extras {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Where a CI token comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CiIssuer {
    /// GitHub Actions, RS256.
    Github,
    /// AWS IAM outbound identity federation, ES384, with nested claims.
    Aws,
    /// Any other OIDC issuer, ES256.
    Custom,
    /// An issuer the network knows and no configuration names.
    Unknown,
}

impl CiIssuer {
    pub(crate) fn host(self) -> &'static str {
        match self {
            Self::Github => "token.actions.githubusercontent.com",
            Self::Aws => "a1b2c3d4-0000-4000-8000-000000000000.tokens.sts.global.api.aws",
            Self::Custom => "ci.example.test",
            Self::Unknown => "rogue.example.test",
        }
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Github => "github",
            Self::Aws => "aws",
            Self::Custom => "custom",
            Self::Unknown => "unknown",
        }
    }

    pub(crate) fn url(self) -> String {
        format!("https://{}", self.host())
    }

    /// The issuers a configuration may name.
    pub(crate) const CONFIGURABLE: [Self; 3] = [Self::Github, Self::Aws, Self::Custom];
}

/// The audience of a token, or of a token provider.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CiAudience {
    /// `MATTRAX_PUBLIC_URL`, a token provider's default.
    #[default]
    Default,
    /// An audience a token provider names explicitly.
    Custom,
    /// An audience no provider names.
    Wrong,
    /// The tenants' `sso` client ID: an ID token issued for sign-in.
    SignIn,
}

impl CiAudience {
    pub(crate) fn value(self) -> String {
        match self {
            Self::Default => PUBLIC_URL.to_owned(),
            Self::Custom => CUSTOM_AUDIENCE.to_owned(),
            Self::Wrong => WRONG_AUDIENCE.to_owned(),
            Self::SignIn => CLIENT_ID.to_owned(),
        }
    }
}

/// A token's `sub`, from a small pool so entries and tokens overlap often.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CiSubject {
    /// A workflow on the main branch.
    Main,
    /// A workflow on a pull request.
    Branch,
    /// The AWS deploy role.
    Deploy,
    /// Another AWS role.
    Other,
    /// A person's email, as a token's subject.
    Person(Actor),
}

impl CiSubject {
    pub(crate) fn value(self) -> String {
        match self {
            Self::Main => "repo:acme/fleet:ref:refs/heads/main".to_owned(),
            Self::Branch => "repo:acme/fleet:pull_request".to_owned(),
            Self::Deploy => format!("arn:aws:iam::{AWS_ACCOUNT}:role/deploy"),
            Self::Other => format!("arn:aws:iam::{AWS_ACCOUNT}:role/other"),
            Self::Person(actor) => actor.email().to_string(),
        }
    }

    pub(crate) fn pool(issuer: CiIssuer) -> Vec<Self> {
        let people = Actor::ALL.map(Self::Person);
        match issuer {
            CiIssuer::Github => vec![Self::Main, Self::Branch],
            CiIssuer::Aws => vec![Self::Deploy, Self::Other],
            CiIssuer::Custom => [&[Self::Main][..], &people].concat(),
            CiIssuer::Unknown => people.to_vec(),
        }
    }
}

/// The permissions the oracle tracks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Permission {
    DeploymentsRead,
    DeploymentsWrite,
    DeploymentsApprove,
    SelfEnroll,
    Other,
}

/// A role a CI entry grants.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CiRole {
    Administrator,
    SelfEnrollment,
    /// `deployments:read`.
    Reader,
    /// `mttx deployment create`: read, write and list secrets.
    Deployer,
    /// Read and approve.
    Approver,
}

impl CiRole {
    pub(crate) const ALL: [CiRole; 5] = [
        CiRole::Administrator,
        CiRole::SelfEnrollment,
        CiRole::Reader,
        CiRole::Deployer,
        CiRole::Approver,
    ];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Administrator => Role::Administrator.name(),
            Self::SelfEnrollment => Role::SelfEnrollment.name(),
            Self::Reader => "ci-reader",
            Self::Deployer => "ci-deployer",
            Self::Approver => "ci-approver",
        }
    }

    /// The permissions a custom role lists, or `None` for a built-in role.
    pub(crate) fn custom(self) -> Option<&'static [&'static str]> {
        match self {
            Self::Administrator | Self::SelfEnrollment => None,
            Self::Reader => Some(&["deployments:read"]),
            Self::Deployer => Some(&["deployments:read", "deployments:write", "secrets:read"]),
            Self::Approver => Some(&["deployments:read", "deployments:approve"]),
        }
    }

    pub(crate) fn permissions(self) -> BTreeSet<Permission> {
        use Permission::*;
        BTreeSet::from_iter(
            match self {
                Self::Administrator => &[
                    DeploymentsRead,
                    DeploymentsWrite,
                    DeploymentsApprove,
                    SelfEnroll,
                    Other,
                ][..],
                Self::SelfEnrollment => &[SelfEnroll][..],
                Self::Reader => &[DeploymentsRead][..],
                Self::Deployer => &[DeploymentsRead, DeploymentsWrite, Other][..],
                Self::Approver => &[DeploymentsRead, DeploymentsApprove][..],
            }
            .iter()
            .copied(),
        )
    }
}

/// One token provider entry of a generated configuration: a token provider
/// (OIDC without `client_id`) and an access entry on it, pinned to a subject
/// and optionally narrowed by the issuer's claim.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiGrant {
    pub issuer: CiIssuer,
    /// `Default` or `Custom`.
    #[serde(default)]
    pub audience: CiAudience,
    pub subject: CiSubject,
    /// Whether the entry also requires the issuer's narrowing claim.
    #[serde(default)]
    pub claim: bool,
    pub role: CiRole,
}

impl CiGrant {
    pub(crate) fn provider_id(&self) -> String {
        match self.audience {
            CiAudience::Custom => format!("ci-{}-aud", self.issuer.name()),
            _ => format!("ci-{}", self.issuer.name()),
        }
    }
}

/// A group the IdP puts its users in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SamlGroup {
    Admins,
    Staff,
}

impl SamlGroup {
    pub(crate) const ALL: [SamlGroup; 2] = [SamlGroup::Admins, SamlGroup::Staff];

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Admins => "it-admins",
            Self::Staff => "staff",
        }
    }
}

/// Who an access entry on the SAML provider names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SamlMatch {
    /// The verified email.
    Email(Actor),
    /// The NameID.
    Subject(Actor),
    /// A value of the groups claim.
    Group(SamlGroup),
    /// Everyone at `example.test`.
    Domain,
}

/// One access entry on the SAML provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SamlEntry {
    pub matches: SamlMatch,
    pub role: Role,
}

/// The provider's `max_session_age`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SamlAge {
    /// Unset: the server's default, 12 hours.
    #[default]
    Default,
    HalfHour,
    Hour,
    Day,
}

impl SamlAge {
    pub(crate) const ALL: [SamlAge; 4] = [
        SamlAge::Default,
        SamlAge::HalfHour,
        SamlAge::Hour,
        SamlAge::Day,
    ];

    pub(crate) fn seconds(self) -> i64 {
        match self {
            Self::Default => DEFAULT_MAX_AGE,
            Self::HalfHour => 1800,
            Self::Hour => 3600,
            Self::Day => 86_400,
        }
    }

    pub(crate) fn config(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::HalfHour => Some("30m"),
            Self::Hour => Some("1h"),
            Self::Day => Some("1d"),
        }
    }
}

/// A tenant SAML provider of a generated configuration: the IdP's inline
/// metadata for one key generation, and the entries that grant roles through it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SamlGrant {
    /// The IdP signing key generation whose certificate the metadata carries.
    pub key: u32,
    #[serde(default)]
    pub max_age: SamlAge,
    pub entries: Vec<SamlEntry>,
}

/// The server provider's default `max_session_age`.
const DEFAULT_MAX_AGE: i64 = 12 * 3600;

/// The audience a token provider names when it isn't the default.
pub(crate) const CUSTOM_AUDIENCE: &str = "https://ci.mattrax.test";

/// An audience no provider names.
pub(crate) const WRONG_AUDIENCE: &str = "https://elsewhere.example";

/// The AWS account a narrowing entry pins.
pub(crate) const AWS_ACCOUNT: &str = "123456789012";

/// The access a deployment grants: the creator stays an administrator.
pub(crate) fn deploy_access(creator: Actor, grants: &[Grant]) -> BTreeMap<Actor, Role> {
    let mut access = BTreeMap::from([(creator, Role::Administrator)]);
    for grant in grants {
        if grant.actor != creator {
            access.insert(grant.actor, grant.role);
        }
    }
    access
}

/// Adds this module's part of a generated configuration.
pub(crate) fn extend_apple(enabled: bool, config: &mut Value) {
    if enabled {
        config["tenant"]["apple"] = json!({ "enrollment": {} });
    }
}

/// Adds this module's part of a generated configuration: one token provider
/// per issuer and audience, the custom roles the entries use, and the entries.
pub(crate) fn extend_ci(grants: &[CiGrant], config: &mut Value) {
    if grants.is_empty() {
        return;
    }
    let tenant = &mut config["tenant"];
    let mut providers = tenant
        .get("providers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut roles = tenant
        .get("roles")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut access = tenant
        .get("access")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for grant in grants {
        let id = grant.provider_id();
        if !providers
            .iter()
            .any(|provider| provider.get("id").and_then(Value::as_str) == Some(id.as_str()))
        {
            let mut oidc = json!({ "issuer": grant.issuer.url() });
            if grant.audience == CiAudience::Custom {
                oidc["audience"] = json!(CUSTOM_AUDIENCE);
            }
            providers.push(json!({ "id": id, "oidc": oidc }));
        }
        if let Some(permissions) = grant.role.custom() {
            roles.insert(grant.role.name().to_owned(), json!(permissions));
        }
        let mut entry = json!({
            "provider": id,
            "subject": grant.subject.value(),
            "role": grant.role.name(),
        });
        if grant.claim
            && let Some(claims) = entry_claims(grant.issuer)
        {
            entry["claims"] = claims;
        }
        access.push(entry);
    }
    tenant["providers"] = Value::Array(providers);
    tenant["roles"] = Value::Object(roles);
    tenant["access"] = Value::Array(access);
}

/// The claim a narrowing entry on `issuer` requires, as configuration JSON.
pub(crate) fn entry_claims(issuer: CiIssuer) -> Option<Value> {
    match issuer {
        CiIssuer::Github => Some(json!({ "repository_id": REPOSITORY_ID })),
        CiIssuer::Aws => Some(json!({ AWS_NAMESPACE: { "aws_account": AWS_ACCOUNT } })),
        CiIssuer::Custom => Some(json!({ "groups": CI_GROUP })),
        CiIssuer::Unknown => None,
    }
}

pub(crate) const REPOSITORY_ID: i64 = 123_456_789;

pub(crate) const AWS_NAMESPACE: &str = "https://sts.amazonaws.com/";

pub(crate) const CI_GROUP: &str = "deployers";
