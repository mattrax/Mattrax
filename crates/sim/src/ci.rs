//! CI workloads: bearer tokens from GitHub Actions, AWS, a configured custom
//! issuer, the server's own IdP and an issuer no configuration names. Each
//! issuer is an in-process fake served through `Net`, with discovery, a JWKS
//! and its own signing key (RS256, ES384 or ES256).
//!
//! The oracle is the tenant's active configuration: a token is accepted
//! exactly when one of the tenant's token providers names its issuer and
//! audience and its signature and expiry verify, and it then holds the union
//! of the roles of the entries that match its subject and claims. A token
//! never matches a sign-in provider's entries, and a session never matches a
//! token provider's.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Method, StatusCode};
use mttx_domain::{EntropyRng, TenantId};
use mttx_egress::{Egress, Policy, Request, Response, SendFuture};
use mttx_testkit::TestRequest;
use p256::ecdsa::signature::Signer as _;
use p256::elliptic_curve::Generate as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::actions::{Action, Actor, Extras, Role};
use crate::trial::Prng;
use crate::world::{
    Ctx, DeploymentModel, Failure, Outcome, PUBLIC_URL, Reply, ServerProvider, World,
};

/// The audience a token provider names when it isn't the default.
const CUSTOM_AUDIENCE: &str = "https://ci.mattrax.test";
/// An audience no provider names.
const WRONG_AUDIENCE: &str = "https://elsewhere.example";
/// How long a minted token lives.
const TOKEN_LIFETIME: i64 = 300;
/// The GitHub repository ID a narrowing entry pins.
const REPOSITORY_ID: i64 = 123_456_789;
/// The AWS account a narrowing entry pins.
const AWS_ACCOUNT: &str = "123456789012";
/// The AWS claim namespace.
const AWS_NAMESPACE: &str = "https://sts.amazonaws.com/";
/// The group a custom issuer's narrowing entry pins.
const CI_GROUP: &str = "deployers";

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
    /// The server's own sign-in IdP, as a token issuer. Only with the world's
    /// own OIDC IdP: on Mattrax SSO its default audience overlaps sign-in.
    Server,
    /// An issuer the network knows and no configuration names.
    Unknown,
}

impl CiIssuer {
    fn host(self) -> &'static str {
        match self {
            Self::Github => "token.actions.githubusercontent.com",
            Self::Aws => "a1b2c3d4-0000-4000-8000-000000000000.tokens.sts.global.api.aws",
            Self::Custom => "ci.example.test",
            Self::Server => crate::idp::HOST,
            Self::Unknown => "rogue.example.test",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Github => "github",
            Self::Aws => "aws",
            Self::Custom => "custom",
            Self::Server => "server-idp",
            Self::Unknown => "unknown",
        }
    }

    fn url(self, world: &World) -> String {
        match self {
            Self::Server => world.shared.idp.issuer().to_owned(),
            _ => format!("https://{}", self.host()),
        }
    }

    /// The issuers a configuration may name in this world.
    fn configurable(world: &World) -> Vec<Self> {
        let mut issuers = vec![Self::Github, Self::Aws, Self::Custom];
        if world.config().provider == ServerProvider::Oidc {
            issuers.push(Self::Server);
        }
        issuers
    }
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
    /// The server provider's client ID: an ID token issued for sign-in.
    SignIn,
}

impl CiAudience {
    fn value(self, world: &World) -> String {
        match self {
            Self::Default => PUBLIC_URL.to_owned(),
            Self::Custom => CUSTOM_AUDIENCE.to_owned(),
            Self::Wrong => WRONG_AUDIENCE.to_owned(),
            Self::SignIn => match world.config().provider {
                ServerProvider::Oidc => crate::idp::CLIENT_ID.to_owned(),
                ServerProvider::MattraxSso => PUBLIC_URL.to_owned(),
            },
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
    fn value(self) -> String {
        match self {
            Self::Main => "repo:acme/fleet:ref:refs/heads/main".to_owned(),
            Self::Branch => "repo:acme/fleet:pull_request".to_owned(),
            Self::Deploy => format!("arn:aws:iam::{AWS_ACCOUNT}:role/deploy"),
            Self::Other => format!("arn:aws:iam::{AWS_ACCOUNT}:role/other"),
            Self::Person(actor) => actor.email(),
        }
    }

    fn pool(issuer: CiIssuer) -> Vec<Self> {
        let people = Actor::ALL.map(Self::Person);
        match issuer {
            CiIssuer::Github => vec![Self::Main, Self::Branch],
            CiIssuer::Aws => vec![Self::Deploy, Self::Other],
            CiIssuer::Custom => [&[Self::Main][..], &people].concat(),
            CiIssuer::Server | CiIssuer::Unknown => people.to_vec(),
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
    const ALL: [CiRole; 5] = [
        CiRole::Administrator,
        CiRole::SelfEnrollment,
        CiRole::Reader,
        CiRole::Deployer,
        CiRole::Approver,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Administrator => Role::Administrator.name(),
            Self::SelfEnrollment => Role::SelfEnrollment.name(),
            Self::Reader => "ci-reader",
            Self::Deployer => "ci-deployer",
            Self::Approver => "ci-approver",
        }
    }

    /// The permissions a custom role lists, or `None` for a built-in role.
    fn custom(self) -> Option<&'static [&'static str]> {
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
    fn provider_id(&self) -> String {
        match self.audience {
            CiAudience::Custom => format!("ci-{}-aud", self.issuer.name()),
            _ => format!("ci-{}", self.issuer.name()),
        }
    }
}

/// A token a CI job presents.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiToken {
    pub issuer: CiIssuer,
    pub audience: CiAudience,
    pub subject: CiSubject,
    /// Whether the token carries the value its issuer's narrowing entries pin.
    #[serde(default)]
    pub claim: bool,
    /// Whether `exp` is already past.
    #[serde(default)]
    pub expired: bool,
    /// Whether the payload was changed after signing.
    #[serde(default)]
    pub tampered: bool,
}

/// The tenant route a CI job calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CiRoute {
    /// `GET /tenants/:tenant/deployments`.
    Read,
    /// `POST /tenants/:tenant/deployments` with the active configuration.
    Write,
    /// `POST /tenants/:tenant/deployments/:version/approve`.
    Approve { version: u32, force: bool },
}

/// This module's actions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CiAction {
    /// A CI job calls a tenant route with a bearer token.
    Call {
        tenant: usize,
        replica: usize,
        route: CiRoute,
        token: CiToken,
    },
}

/// How an issuer signs.
enum Signer {
    /// The testkit's RSA key, which the world's own IdP signs with too.
    Rs256,
    Es256(p256::ecdsa::SigningKey),
    Es384(p384::ecdsa::SigningKey),
}

/// One fake issuer: discovery and a JWKS on its host, and the key behind them.
struct FakeIssuer {
    issuer: String,
    signer: Signer,
    kid: &'static str,
    jwks: Value,
    fetches: AtomicU64,
}

impl FakeIssuer {
    fn new(issuer: String, signer: Signer, kid: &'static str) -> Self {
        let jwks = match &signer {
            Signer::Rs256 => mttx_testkit::test_jwks(),
            Signer::Es256(key) => {
                let point = key.verifying_key().to_sec1_point(false);
                ec_jwks(
                    kid,
                    "P-256",
                    "ES256",
                    point.x().map(|x| x.as_slice()),
                    point.y().map(|y| y.as_slice()),
                )
            }
            Signer::Es384(key) => {
                let point = key.verifying_key().to_sec1_point(false);
                ec_jwks(
                    kid,
                    "P-384",
                    "ES384",
                    point.x().map(|x| x.as_slice()),
                    point.y().map(|y| y.as_slice()),
                )
            }
        };
        Self {
            issuer,
            signer,
            kid,
            jwks,
            fetches: AtomicU64::new(0),
        }
    }

    fn sign(&self, claims: &Value) -> String {
        let alg = match self.signer {
            Signer::Rs256 => return mttx_testkit::sign_test_token(claims),
            Signer::Es256(_) => "ES256",
            Signer::Es384(_) => "ES384",
        };
        let header = json!({ "alg": alg, "typ": "JWT", "kid": self.kid });
        let input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let signature = match &self.signer {
            Signer::Rs256 => Vec::new(),
            Signer::Es256(key) => {
                let signature: p256::ecdsa::Signature = key.sign(input.as_bytes());
                signature.to_bytes().to_vec()
            }
            Signer::Es384(key) => {
                let signature: p384::ecdsa::Signature = key.sign(input.as_bytes());
                signature.to_bytes().to_vec()
            }
        };
        format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature))
    }

    fn answer(&self, request: &Request) -> (StatusCode, Value) {
        self.fetches.fetch_add(1, Ordering::Relaxed);
        match (&request.method, request.url.path()) {
            (&Method::GET, "/.well-known/openid-configuration") => (
                StatusCode::OK,
                json!({
                    "issuer": self.issuer,
                    "jwks_uri": format!("{}/.well-known/jwks", self.issuer),
                    "response_types_supported": ["id_token"],
                    "subject_types_supported": ["public"],
                    "id_token_signing_alg_values_supported": ["RS256", "ES256", "ES384"],
                }),
            ),
            (&Method::GET, "/.well-known/jwks") => (StatusCode::OK, self.jwks.clone()),
            _ => (StatusCode::NOT_FOUND, json!({ "error": "not_found" })),
        }
    }
}

fn ec_jwks(kid: &str, curve: &str, alg: &str, x: Option<&[u8]>, y: Option<&[u8]>) -> Value {
    json!({ "keys": [{
        "kty": "EC",
        "use": "sig",
        "alg": alg,
        "kid": kid,
        "crv": curve,
        "x": URL_SAFE_NO_PAD.encode(x.unwrap_or_default()),
        "y": URL_SAFE_NO_PAD.encode(y.unwrap_or_default()),
    }] })
}

impl Egress for FakeIssuer {
    fn send(&self, _policy: Policy, request: Request) -> SendFuture<'_> {
        let (status, body) = self.answer(&request);
        Box::pin(async move {
            let mut headers = HeaderMap::new();
            headers.insert(
                http::header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            Ok(Response {
                status,
                headers,
                body: Bytes::from(body.to_string()),
            })
        })
    }
}

/// This module's part of a world: the fake issuers, by kind. The server's own
/// IdP is the world's, so it isn't here.
pub(crate) struct CiWorld {
    issuers: BTreeMap<CiIssuer, Arc<FakeIssuer>>,
}

impl CiWorld {
    pub(crate) fn new(ctx: &Ctx<'_>) -> Self {
        let mut rng = EntropyRng::new(&**ctx.entropy);
        let url = |issuer: CiIssuer| format!("https://{}", issuer.host());
        let issuers: BTreeMap<CiIssuer, Arc<FakeIssuer>> = [
            (
                CiIssuer::Github,
                FakeIssuer::new(url(CiIssuer::Github), Signer::Rs256, "test-key"),
            ),
            (
                CiIssuer::Aws,
                FakeIssuer::new(
                    url(CiIssuer::Aws),
                    Signer::Es384(p384::ecdsa::SigningKey::generate_from_rng(&mut rng)),
                    "aws-1",
                ),
            ),
            (
                CiIssuer::Custom,
                FakeIssuer::new(
                    url(CiIssuer::Custom),
                    Signer::Es256(p256::ecdsa::SigningKey::generate_from_rng(&mut rng)),
                    "custom-1",
                ),
            ),
            (
                CiIssuer::Unknown,
                FakeIssuer::new(
                    url(CiIssuer::Unknown),
                    Signer::Es256(p256::ecdsa::SigningKey::generate_from_rng(&mut rng)),
                    "rogue-1",
                ),
            ),
        ]
        .into_iter()
        .map(|(kind, issuer)| (kind, Arc::new(issuer)))
        .collect();
        for (kind, issuer) in &issuers {
            ctx.net
                .register(kind.host(), Arc::clone(issuer) as Arc<dyn Egress>);
        }
        Self { issuers }
    }

    pub(crate) fn fetches(&self, issuer: CiIssuer) -> u64 {
        self.issuers
            .get(&issuer)
            .map_or(0, |issuer| issuer.fetches.load(Ordering::Relaxed))
    }
}

/// Labels a bounded run must reach.
pub(crate) const REQUIRED: &[&str] = &[
    "ci-allowed",
    "ci-denied",
    "ci-unknown-issuer-refused",
    "ci-wrong-audience-refused",
];

/// The CI grants of a tenant's active configuration.
pub(crate) fn active_grants(world: &World, tenant: usize) -> Vec<CiGrant> {
    let model = &world.tenants[tenant];
    model
        .active
        .and_then(|version| model.deployment(version))
        .map(|deployment| deployment.extras.ci.clone())
        .unwrap_or_default()
}

/// Picks one of this module's actions, or `None` when none applies now.
pub(crate) fn generate(prng: &mut Prng, world: &World) -> Option<Action> {
    let tenants = world.tenants.len();
    if tenants == 0 {
        return None;
    }
    let granted: Vec<usize> = (0..tenants)
        .filter(|&tenant| !active_grants(world, tenant).is_empty())
        .collect();
    let tenant = if !granted.is_empty() && prng.chance(75) {
        prng.pick(&granted)
    } else {
        prng.below(tenants)
    };
    let grants = active_grants(world, tenant);
    let issuers = CiIssuer::configurable(world);
    let mut token = if !grants.is_empty() && prng.chance(75) {
        let grant = &grants[prng.below(grants.len())];
        CiToken {
            issuer: grant.issuer,
            audience: grant.audience,
            subject: grant.subject,
            claim: true,
            expired: false,
            tampered: false,
        }
    } else {
        let issuer = if prng.chance(20) {
            CiIssuer::Unknown
        } else {
            prng.pick(&issuers)
        };
        CiToken {
            issuer,
            audience: prng.pick(&[CiAudience::Default, CiAudience::Default, CiAudience::Custom]),
            subject: prng.pick(&CiSubject::pool(issuer)),
            claim: prng.chance(60),
            expired: false,
            tampered: false,
        }
    };
    match prng.below(100) {
        0..=11 => token.audience = prng.pick(&[CiAudience::Wrong, CiAudience::SignIn]),
        12..=21 => token.subject = prng.pick(&CiSubject::pool(token.issuer)),
        22..=29 => token.expired = true,
        30..=35 => token.tampered = true,
        36..=43 => token.claim = false,
        44..=51 => token.issuer = CiIssuer::Unknown,
        _ => {}
    }
    let model = &world.tenants[tenant];
    let route = match prng.below(100) {
        0..=44 => CiRoute::Read,
        45..=69 => CiRoute::Write,
        _ => {
            let versions: Vec<u32> = model
                .deployments
                .iter()
                .map(|deployment| deployment.version)
                .collect();
            let version = if versions.is_empty() || prng.chance(10) {
                versions.iter().max().copied().unwrap_or(0) + 1
            } else {
                prng.pick(&versions)
            };
            CiRoute::Approve {
                version,
                force: prng.chance(60),
            }
        }
    };
    Some(Action::Ci(CiAction::Call {
        tenant,
        replica: prng.below(world.replicas()),
        route,
        token,
    }))
}

/// Draws the CI part of a generated configuration for `tenant`.
pub(crate) fn generate_extras(prng: &mut Prng, world: &World, _tenant: usize, extras: &mut Extras) {
    if !prng.chance(25) {
        return;
    }
    let issuers = CiIssuer::configurable(world);
    for _ in 0..1 + prng.below(2) {
        let issuer = prng.pick(&issuers);
        let has_claim = !matches!(issuer, CiIssuer::Server);
        extras.ci.push(CiGrant {
            issuer,
            audience: if prng.chance(75) {
                CiAudience::Default
            } else {
                CiAudience::Custom
            },
            subject: prng.pick(&CiSubject::pool(issuer)),
            claim: has_claim && prng.chance(40),
            role: prng.pick(&CiRole::ALL),
        });
    }
}

/// The claim a narrowing entry on `issuer` requires, as configuration JSON.
fn entry_claims(issuer: CiIssuer) -> Option<Value> {
    match issuer {
        CiIssuer::Github => Some(json!({ "repository_id": REPOSITORY_ID })),
        CiIssuer::Aws => Some(json!({ AWS_NAMESPACE: { "aws_account": AWS_ACCOUNT } })),
        CiIssuer::Custom => Some(json!({ "groups": CI_GROUP })),
        CiIssuer::Server | CiIssuer::Unknown => None,
    }
}

/// Adds this module's part of a generated configuration: one token provider
/// per issuer and audience, the custom roles the entries use, and the entries.
pub(crate) fn extend_config(world: &World, _tenant: &str, extras: &Extras, config: &mut Value) {
    if extras.ci.is_empty() {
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
    for grant in &extras.ci {
        let id = grant.provider_id();
        if !providers
            .iter()
            .any(|provider| provider.get("id").and_then(Value::as_str) == Some(id.as_str()))
        {
            let mut oidc = json!({ "issuer": grant.issuer.url(world) });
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

/// What a configuration's grants give a token: `None` when no token provider
/// accepts it (a `401`), otherwise the union of the matching entries' permissions.
fn token_permissions(grants: &[CiGrant], token: &CiToken) -> Option<BTreeSet<Permission>> {
    let providers: BTreeSet<CiAudience> = grants
        .iter()
        .filter(|grant| grant.issuer == token.issuer)
        .map(|grant| grant.audience)
        .collect();
    if token.issuer == CiIssuer::Unknown
        || token.expired
        || token.tampered
        || !providers.contains(&token.audience)
    {
        return None;
    }
    Some(
        grants
            .iter()
            .filter(|grant| {
                grant.issuer == token.issuer
                    && grant.audience == token.audience
                    && grant.subject == token.subject
                    && (!grant.claim || token.claim)
            })
            .flat_map(|grant| grant.role.permissions())
            .collect(),
    )
}

/// Why the oracle expects a `401`, as a coverage label.
fn refusal_label(grants: &[CiGrant], token: &CiToken) -> &'static str {
    if token.issuer == CiIssuer::Unknown {
        "ci-unknown-issuer-refused"
    } else if !grants.iter().any(|grant| grant.issuer == token.issuer) {
        "ci-unconfigured-issuer-refused"
    } else if !grants
        .iter()
        .any(|grant| grant.issuer == token.issuer && grant.audience == token.audience)
    {
        if token.audience == CiAudience::SignIn {
            "ci-sign-in-token-refused"
        } else {
            "ci-wrong-audience-refused"
        }
    } else if token.tampered {
        "ci-tampered-refused"
    } else {
        "ci-expired-refused"
    }
}

fn code(reply: &Reply) -> Option<&str> {
    reply.body.get("code").and_then(Value::as_str)
}

impl World {
    /// Signs a token as its issuer would, then breaks it as the token asks.
    fn mint(&self, token: &CiToken) -> String {
        let now = self.now_unix();
        let exp = if token.expired {
            now - 30
        } else {
            now + TOKEN_LIFETIME
        };
        let subject = token.subject.value();
        let mut claims = json!({
            "iss": token.issuer.url(self),
            "aud": token.audience.value(self),
            "sub": subject,
            "iat": now - 1,
            "nbf": now - 1,
            "exp": exp,
        });
        if let CiSubject::Person(actor) = token.subject {
            claims["email"] = json!(actor.email());
            claims["email_verified"] = json!(true);
        }
        match token.issuer {
            CiIssuer::Github => {
                claims["repository"] = json!("acme/fleet");
                claims["repository_id"] = json!(if token.claim {
                    REPOSITORY_ID.to_string()
                } else {
                    "987654321".to_owned()
                });
            }
            CiIssuer::Aws => {
                claims[AWS_NAMESPACE] = json!({
                    "aws_account": if token.claim { AWS_ACCOUNT } else { "210987654321" },
                    "source_region": "us-east-1",
                });
            }
            CiIssuer::Custom | CiIssuer::Unknown => {
                claims["groups"] = if token.claim {
                    json!([CI_GROUP, "staff"])
                } else {
                    json!(["staff"])
                };
            }
            CiIssuer::Server => {}
        }
        let sign = |claims: &Value| match self.ci.issuers.get(&token.issuer) {
            Some(issuer) => issuer.sign(claims),
            None => mttx_testkit::sign_test_token(claims),
        };
        let signed = sign(&claims);
        if !token.tampered {
            return signed;
        }
        claims["sub"] = json!(format!("{subject}-forged"));
        let forged = sign(&claims);
        let mut parts: Vec<&str> = signed.split('.').collect();
        let payload = forged.split('.').nth(1).unwrap_or_default();
        if parts.len() == 3 {
            parts[1] = payload;
        }
        parts.join(".")
    }

    async fn bearer_call(
        &self,
        replica: usize,
        method: Method,
        path: &str,
        token: &str,
        body: Option<Value>,
    ) -> Result<Reply, Failure> {
        let replica = self.replica(replica);
        let label = format!("{method} {path} on replica {replica} (CI bearer)");
        let mut request: TestRequest<'_> =
            TestRequest::new(&self.replicas[replica].router, method, path).bearer(token);
        if let Some(body) = body {
            request = request.json(body);
        }
        self.finish(&label, request).await
    }

    /// Whether the depot holds `tenant` as soft-deleted, or not at all.
    pub(crate) async fn tenant_deleted(&self, tenant: usize) -> Result<bool, Failure> {
        let id = TenantId::parse(&self.tenants[tenant].id)
            .map_err(|error| Failure::new("setup", format!("{error:?}")))?;
        Ok(self
            .shared
            .depot
            .tenant_get_any(&id)
            .await
            .map_err(|error| Failure::new("setup", error.to_string()))?
            .is_none_or(|record| record.deleted_at.is_some()))
    }

    pub(crate) async fn act_ci(&mut self, action: &CiAction) -> Result<Outcome, Failure> {
        let CiAction::Call {
            tenant,
            replica,
            route,
            token,
        } = action;
        let Some(tenant) = self.tenant(*tenant) else {
            return Ok(Outcome::Skipped);
        };
        if token.issuer == CiIssuer::Server && self.config().provider != ServerProvider::Oidc {
            return Ok(Outcome::Skipped);
        }
        let deleted = self.tenant_deleted(tenant).await?;
        let model = self.tenants[tenant].clone();
        let active = model
            .active
            .and_then(|version| model.deployment(version))
            .cloned();
        let grants = active
            .as_ref()
            .map(|deployment| deployment.extras.ci.clone())
            .unwrap_or_default();
        let minted = self.mint(token);
        self.secrets.push(minted.clone());
        let id = &model.id;
        let reply = match route {
            CiRoute::Read => {
                self.bearer_call(
                    *replica,
                    Method::GET,
                    &format!("/api/v1/tenants/{id}/deployments"),
                    &minted,
                    None,
                )
                .await?
            }
            CiRoute::Write => {
                let Some(active) = &active else {
                    return Ok(Outcome::Skipped);
                };
                let extras = Extras {
                    apple: false,
                    ..active.extras.clone()
                };
                let config = self.config_with(
                    id,
                    &active.access,
                    active.max_devices,
                    active.android,
                    &extras,
                );
                self.bearer_call(
                    *replica,
                    Method::POST,
                    &format!("/api/v1/tenants/{id}/deployments"),
                    &minted,
                    Some(json!({ "config": config, "message": "ci" })),
                )
                .await?
            }
            CiRoute::Approve { version, force } => {
                self.bearer_call(
                    *replica,
                    Method::POST,
                    &format!("/api/v1/tenants/{id}/deployments/{version}/approve"),
                    &minted,
                    Some(json!({ "force": force })),
                )
                .await?
            }
        };
        let fail = |detail: String| {
            Err(Failure::new(
                "effective-access",
                format!(
                    "CI {route:?} with {token:?} in tenant {tenant} returned {} {}: {detail}",
                    reply.status, reply.body
                ),
            ))
        };
        if deleted {
            if reply.status != 404 {
                return fail("the tenant is deleted".to_owned());
            }
            self.coverage.insert("ci-deleted-tenant");
            return Ok(Outcome::Applied);
        }
        if reply.status == 503
            && code(&reply) == Some("idp-unavailable")
            && token.issuer == CiIssuer::Server
            && self.shared.idp.is_down()
        {
            self.coverage.insert("ci-issuer-unavailable");
            return Ok(Outcome::Applied);
        }
        let Some(permissions) = token_permissions(&grants, token) else {
            if reply.status != 401 {
                return fail("no token provider accepts this token".to_owned());
            }
            self.coverage.insert(refusal_label(&grants, token));
            return Ok(Outcome::Applied);
        };
        if permissions.is_empty() {
            if reply.status != 403 || code(&reply) != Some("not-allowed") {
                return fail("no entry matches this token".to_owned());
            }
            self.coverage.insert("ci-denied");
            if let CiSubject::Person(actor) = token.subject
                && self.role_of(actor, tenant).is_some()
            {
                self.coverage.insert("ci-person-subject-refused");
            }
            return Ok(Outcome::Applied);
        }
        let needed = match route {
            CiRoute::Read => Permission::DeploymentsRead,
            CiRoute::Write => Permission::DeploymentsWrite,
            CiRoute::Approve { .. } => Permission::DeploymentsApprove,
        };
        if !permissions.contains(&needed) {
            if reply.status != 403 || code(&reply) != Some("insufficient-permission") {
                return fail(format!("the token holds {permissions:?}, not {needed:?}"));
            }
            self.coverage.insert("ci-denied");
            return Ok(Outcome::Applied);
        }
        match route {
            CiRoute::Read => {
                let listed = reply
                    .body
                    .get("items")
                    .and_then(Value::as_array)
                    .map(Vec::len);
                if reply.status != 200 || listed != Some(model.deployments.len()) {
                    return fail(format!(
                        "the token may read, and the model has {} deployments",
                        model.deployments.len()
                    ));
                }
                self.coverage.insert("ci-allowed");
            }
            CiRoute::Write => {
                let Some(active) = active else {
                    return Ok(Outcome::Skipped);
                };
                let version = reply
                    .body
                    .get("version")
                    .and_then(Value::as_u64)
                    .and_then(|version| u32::try_from(version).ok());
                let (true, Some(version)) = ((200..300).contains(&reply.status), version) else {
                    return fail("the token may write".to_owned());
                };
                self.tenants[tenant].deployments.push(DeploymentModel {
                    version,
                    extras: Extras {
                        apple: false,
                        ..active.extras.clone()
                    },
                    ..active
                });
                self.coverage.insert("ci-allowed");
                self.coverage.insert("ci-deployed");
            }
            CiRoute::Approve { version, force } => {
                let Some(target) = model.deployment(*version) else {
                    if reply.status != 404 || code(&reply) != Some("deployment-not-found") {
                        return fail("the version doesn't exist".to_owned());
                    }
                    self.coverage.insert("ci-allowed");
                    return Ok(Outcome::Applied);
                };
                let keeps = token_permissions(&target.extras.ci, token)
                    .is_some_and(|after| after.contains(&Permission::DeploymentsApprove));
                if !keeps {
                    if reply.status != 409 || code(&reply) != Some("approver-locked-out") {
                        return fail("the token would lose deployments:approve".to_owned());
                    }
                    self.coverage.insert("ci-approver-locked-out");
                    return Ok(Outcome::Applied);
                }
                let explained = match code(&reply) {
                    _ if (200..300).contains(&reply.status) => {
                        self.tenants[tenant].active = Some(*version);
                        self.coverage.insert("ci-approved");
                        true
                    }
                    Some("already-active") => model.active == Some(*version),
                    Some("unacknowledged-warnings") => !force,
                    Some(_) if target.extras.domain => reply.status == 409 || reply.status == 422,
                    _ => false,
                };
                if !explained {
                    return fail("the token may approve".to_owned());
                }
                self.coverage.insert("ci-allowed");
            }
        }
        Ok(Outcome::Applied)
    }
}
