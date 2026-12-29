//! Who may create tenants (`MATTRAX_TENANT_CREATORS`), and what `POST /tenants`
//! carries to prove it: an operator's setup secret, or a short-lived ES256
//! creation grant signed by Mattrax Cloud Services.

use mttx_authz::{CallerIdentity, Identity};
use mttx_depot::Depot;
use mttx_domain::audit::{Credential, RequestOrigin};
use mttx_domain::{Actor, Clock, Email, Entropy, TenantId};
use mttx_egress::Egress;
use openidconnect::core::{CoreJsonWebKeySet, CoreJwsSigningAlgorithm};
use serde_json::Value;
use std::collections::BTreeMap;

use crate::cloud_link::Services;
use crate::crypto::SecretCrypto;
use crate::identity::oidc::{self, BearerError, Issuers};

/// The JWT `typ` of a creation grant. ID tokens never carry it, so neither can stand in for the other.
pub const GRANT_TYPE: &str = "mattrax-tenant-grant+jwt";
/// The longest a grant may live, `exp - iat`.
pub const MAX_GRANT_LIFETIME_SECONDS: i64 = 600;
/// How far in the future a grant's `iat` may be, for clock skew.
pub const GRANT_CLOCK_LEEWAY_SECONDS: i64 = 60;
/// The provider a setup secret's creator is recorded under.
pub const SETUP_SECRET_PROVIDER: &str = "setup-secret";

/// The SHA-256 of a setup secret, as `MATTRAX_TENANT_CREATORS` lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretHash([u8; 32]);

impl SecretHash {
    /// The hash of `secret`.
    pub fn of(secret: &str) -> Self {
        Self(crate::identity::tokens::hash_secret(secret))
    }

    /// Lowercase hex, as `secret:<hash>` names it.
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    fn parse(value: &str) -> Option<Self> {
        let mut bytes = [0u8; 32];
        hex::decode_to_slice(value, &mut bytes).ok()?;
        Some(Self(bytes))
    }
}

/// A Mattrax account `MATTRAX_TENANT_CREATORS` names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountCreator {
    /// `mattrax:email=<email>`, lowercased.
    Email(String),
    /// `mattrax:email_domain=<domain>`, lowercased.
    EmailDomain(String),
    /// `mattrax:subject=<sub>`.
    Subject(String),
}

impl AccountCreator {
    fn matches(&self, subject: &str, email: Option<&str>) -> bool {
        let email = email.map(str::to_ascii_lowercase);
        match self {
            Self::Email(expected) => email.as_deref() == Some(expected.as_str()),
            Self::EmailDomain(domain) => email
                .as_deref()
                .and_then(|email| email.rsplit_once('@'))
                .is_some_and(|(_, email_domain)| email_domain == domain),
            Self::Subject(expected) => expected == subject,
        }
    }
}

/// Who may create tenants, from `MATTRAX_TENANT_CREATORS`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TenantCreators {
    /// `services`: Cloud Services grants for any Mattrax account.
    pub services: bool,
    /// `mattrax:...`: Cloud Services grants for these accounts.
    pub accounts: Vec<AccountCreator>,
    /// `secret:...`: hashes of the operator's setup secrets.
    pub secrets: Vec<SecretHash>,
    /// Whether Cloud Services is on, so its grants are checked at all.
    pub services_on: bool,
    /// `none`.
    pub off: bool,
}

const ENTRIES: &str = "`secret:<sha256 hex>`, `services`, `mattrax:email=<email>`, `mattrax:email_domain=<domain>`, `mattrax:subject=<sub>` or `none`";

impl TenantCreators {
    /// Who may create tenants from `MATTRAX_TENANT_CREATORS` and whether Cloud
    /// Services is on. A comma-separated list of creator entries, or `none`
    /// alone. Unset or empty is an error, as is a `services` or `mattrax:`
    /// entry with Cloud Services off.
    pub fn resolve(value: Option<&str>, services_on: bool) -> Result<Self, String> {
        let items: Vec<&str> = value
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .collect();
        if items.is_empty() {
            return Err(format!(
                "MATTRAX_TENANT_CREATORS is required: a comma-separated list of {ENTRIES}. Mattrax Cloud sets `services`; `mttx setup-secret` makes a `secret:` entry"
            ));
        }
        let mut creators = Self {
            services_on,
            ..Self::default()
        };
        if items.contains(&"none") {
            return if items.len() == 1 {
                creators.off = true;
                Ok(creators)
            } else {
                Err("MATTRAX_TENANT_CREATORS=none can't be combined with other entries".to_owned())
            };
        }
        for item in items {
            let needs_services = || {
                if services_on {
                    Ok(())
                } else {
                    Err(format!(
                        "MATTRAX_TENANT_CREATORS entry `{item}` needs Cloud Services: unset MATTRAX_SERVICES=off"
                    ))
                }
            };
            if item == "services" {
                needs_services()?;
                creators.services = true;
            } else if let Some(account) = item.strip_prefix("mattrax:") {
                needs_services()?;
                let account = match account.split_once('=') {
                    Some(("email", email)) if email.contains('@') => {
                        AccountCreator::Email(email.to_ascii_lowercase())
                    }
                    Some(("email_domain", domain))
                        if !domain.is_empty() && !domain.contains('@') =>
                    {
                        AccountCreator::EmailDomain(domain.to_ascii_lowercase())
                    }
                    Some(("subject", subject)) if !subject.is_empty() => {
                        AccountCreator::Subject(subject.to_owned())
                    }
                    _ => {
                        return Err(format!(
                            "MATTRAX_TENANT_CREATORS entry `{item}` must be `mattrax:email=<email>`, `mattrax:email_domain=<domain>` or `mattrax:subject=<sub>`"
                        ));
                    }
                };
                if !creators.accounts.contains(&account) {
                    creators.accounts.push(account);
                }
            } else if let Some(hash) = item.strip_prefix("secret:") {
                let hash = SecretHash::parse(hash).ok_or_else(|| {
                    format!(
                        "MATTRAX_TENANT_CREATORS entry `{item}` must be `secret:` and the 64 hex digits `mttx setup-secret` printed"
                    )
                })?;
                if !creators.secrets.contains(&hash) {
                    creators.secrets.push(hash);
                }
            } else {
                return Err(format!(
                    "MATTRAX_TENANT_CREATORS entry `{item}` must be one of {ENTRIES}"
                ));
            }
        }
        Ok(creators)
    }

    /// Whether nobody may create tenants.
    pub fn is_off(&self) -> bool {
        self.off
    }

    /// Whether Cloud Services grants are checked: Cloud Services is on and creation isn't
    /// off. Each grant is then accepted or refused by `allows_account`.
    pub fn accepts_services_grants(&self) -> bool {
        self.services_on && !self.off
    }

    /// Whether the Mattrax account a verified Cloud Services grant names may create a
    /// tenant: `services`, or a `mattrax:` entry that names it.
    pub fn allows_account(&self, subject: &str, email: Option<&str>) -> bool {
        self.accepts_services_grants()
            && (self.services
                || self
                    .accounts
                    .iter()
                    .any(|account| account.matches(subject, email)))
    }

    /// The setup secret's hash when `secret` is one this server lists, compared in constant time.
    pub fn secret_matching(&self, secret: &str) -> Option<SecretHash> {
        let presented = SecretHash::of(secret);
        let mut matched = false;
        for hash in &self.secrets {
            matched |= crate::identity::tokens::constant_time_eq(&hash.0, &presented.0);
        }
        (matched && !self.off).then_some(presented)
    }
}

/// Who a verified grant says is creating the tenant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Creator {
    /// The operator's setup secret, by its hash.
    Secret { hash: String },
    /// A Mattrax account, as Cloud Services asserted it.
    Account {
        subject: String,
        email: Option<String>,
    },
}

/// A creation credential that verified for one tenant on this server. Only the
/// checks in this module build one, and creating a tenant takes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedGrant {
    tenant: TenantId,
    creator: Creator,
}

impl VerifiedGrant {
    pub fn tenant(&self) -> &TenantId {
        &self.tenant
    }

    pub fn creator(&self) -> &Creator {
        &self.creator
    }

    /// The principal the creation request acts as: a setup secret presents a bearer credential, and
    /// a Mattrax account presents its Mattrax SSO token. `origin` is where the request came from.
    pub fn identity(&self, mattrax_identity: &str, origin: Option<RequestOrigin>) -> Identity {
        let credential = match &self.creator {
            Creator::Secret { .. } => Credential::Bearer,
            Creator::Account { .. } => Credential::MattraxToken,
        };
        Identity::new(
            CallerIdentity {
                actor: self.actor(mattrax_identity),
                claims: BTreeMap::new(),
            },
            credential,
            None,
            origin,
            None,
        )
    }

    /// The creator as the tenant records it. A Mattrax account is recorded
    /// under `mattrax_identity`, the identity key of the `mattrax` provider.
    pub fn actor(&self, mattrax_identity: &str) -> Actor {
        match &self.creator {
            Creator::Secret { hash } => Actor {
                provider: SETUP_SECRET_PROVIDER.to_owned(),
                subject: hash.clone(),
                email: None,
            },
            Creator::Account { subject, email } => Actor {
                provider: mattrax_identity.to_owned(),
                subject: subject.clone(),
                email: email.as_deref().and_then(|email| Email::parse(email).ok()),
            },
        }
    }
}

/// Why a grant was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GrantError {
    /// Not an ES256 JWT.
    Malformed,
    /// No key this server trusts signed it.
    Untrusted,
    /// The setup secret isn't one `MATTRAX_TENANT_CREATORS` lists.
    WrongSecret,
    /// The request carried neither a grant nor a setup secret, or both.
    NoCredential,
    /// The signature verified, but a claim or header doesn't hold.
    Invalid(&'static str),
    /// Cloud Services' keys couldn't be fetched.
    Unreachable(String),
    /// This server couldn't read its own server key.
    Internal(String),
    /// The grant verified, but `MATTRAX_TENANT_CREATORS` doesn't allow its Mattrax account.
    NotAllowed,
}

impl std::fmt::Display for GrantError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed => f.write_str("the creation grant is not an ES256 JWT"),
            Self::Untrusted => f.write_str("no creator this server trusts signed the grant"),
            Self::WrongSecret => f.write_str(
                "the setup secret doesn't match any `secret:` entry in this server's MATTRAX_TENANT_CREATORS",
            ),
            Self::NoCredential => f.write_str("send either `grant` or `setup_secret`"),
            Self::Invalid(reason) => write!(f, "the creation grant is invalid: {reason}"),
            Self::Unreachable(message) => write!(
                f,
                "Mattrax Cloud Services is having an issue, try again: {message}"
            ),
            Self::Internal(message) => write!(f, "could not check the creation grant: {message}"),
            Self::NotAllowed => f.write_str(
                "this server's MATTRAX_TENANT_CREATORS doesn't allow your Mattrax account to create tenants: its operator can add `mattrax:email=<your email>` (or `services`)",
            ),
        }
    }
}

/// What every grant must match on this server.
#[derive(Clone, Copy, Debug)]
pub struct GrantCheck<'a> {
    /// This server's key ID.
    pub audience: &'a str,
    pub tenant: &'a TenantId,
    /// Unix seconds.
    pub now: i64,
}

impl From<BearerError> for GrantError {
    fn from(error: BearerError) -> Self {
        match error {
            BearerError::Unreachable(message) => Self::Unreachable(message),
            BearerError::Malformed => Self::Malformed,
            BearerError::Signature | BearerError::Invalid(_) => Self::Untrusted,
        }
    }
}

/// The rules every grant shares once its signature verified: its lifetime,
/// that it hasn't expired, and the tenant it names.
fn check_claims(claims: &Value, check: GrantCheck<'_>) -> Result<(), GrantError> {
    let issued = claims
        .get("iat")
        .and_then(Value::as_i64)
        .ok_or(GrantError::Invalid("no iat"))?;
    let expires = claims
        .get("exp")
        .and_then(Value::as_i64)
        .ok_or(GrantError::Invalid("no exp"))?;
    if issued > check.now.saturating_add(GRANT_CLOCK_LEEWAY_SECONDS) {
        return Err(GrantError::Invalid("issued in the future"));
    }
    if expires <= issued {
        return Err(GrantError::Invalid("expires before it was issued"));
    }
    if expires.saturating_sub(issued) > MAX_GRANT_LIFETIME_SECONDS {
        return Err(GrantError::Invalid("lives longer than 10 minutes"));
    }
    if expires <= check.now {
        return Err(GrantError::Invalid("expired"));
    }
    if claims.get("tenant_id").and_then(Value::as_str) != Some(check.tenant.as_str()) {
        return Err(GrantError::Invalid("for a different tenant"));
    }
    Ok(())
}

/// Checks a setup secret against the hashes `MATTRAX_TENANT_CREATORS` lists.
pub fn verify_secret(
    creators: &TenantCreators,
    secret: &str,
    tenant: &TenantId,
) -> Result<VerifiedGrant, GrantError> {
    let hash = creators
        .secret_matching(secret)
        .ok_or(GrantError::WrongSecret)?;
    Ok(VerifiedGrant {
        tenant: tenant.clone(),
        creator: Creator::Secret {
            hash: hash.to_hex(),
        },
    })
}

/// Verifies a services grant with the Cloud Services key its `kid` named:
/// `iss` is `issuer`, `aud` is this server's key ID, and it names a Mattrax
/// account with a verified email.
pub fn verify_services_grant(
    token: &str,
    keys: &CoreJsonWebKeySet,
    issuer: &str,
    check: GrantCheck<'_>,
) -> Result<VerifiedGrant, GrantError> {
    let (header, claims) =
        oidc::verify_jws(keys, &CoreJwsSigningAlgorithm::EcdsaP256Sha256, token)?;
    let text = |name: &str| claims.get(name).and_then(Value::as_str);
    if header.get("typ").and_then(Value::as_str) != Some(GRANT_TYPE) {
        return Err(GrantError::Invalid("not a creation grant"));
    }
    if header.get("alg").and_then(Value::as_str) != Some("ES256") {
        return Err(GrantError::Malformed);
    }
    if text("iss").map(mttx_config_schema::normalise_issuer)
        != Some(mttx_config_schema::normalise_issuer(issuer))
    {
        return Err(GrantError::Invalid("wrong issuer"));
    }
    if text("aud") != Some(check.audience) {
        return Err(GrantError::Invalid("for a different server key"));
    }
    check_claims(&claims, check)?;
    let subject = text("sub")
        .filter(|subject| !subject.is_empty())
        .ok_or(GrantError::Invalid("no Mattrax account"))?;
    let email = text("email").ok_or(GrantError::Invalid("no email"))?;
    if claims.get("email_verified").and_then(Value::as_bool) != Some(true) {
        return Err(GrantError::Invalid("the email isn't verified"));
    }
    Ok(VerifiedGrant {
        tenant: check.tenant.clone(),
        creator: Creator::Account {
            subject: subject.to_owned(),
            email: Some(email.to_ascii_lowercase()),
        },
    })
}

/// What the server decided about a creation credential before it contacted
/// Cloud Services.
#[derive(Debug)]
pub enum Screened<'a> {
    /// Refused from this server's configuration or the grant's unverified claims.
    /// No signature was checked and no keys were fetched.
    Refused(GrantError),
    /// Accepted from configuration alone: a setup secret this server lists.
    Accepted(VerifiedGrant),
    /// Acceptance depends on the grant's verified claims, so its signature must be
    /// checked with Cloud Services' keys by `ServicesGrant::verify`.
    Verify(ServicesGrant<'a>),
}

/// A services grant this server's configuration may accept. Only `verify` turns
/// it into a `VerifiedGrant`.
#[derive(Debug)]
pub struct ServicesGrant<'a> {
    token: &'a str,
    services_url: &'a str,
    audience: String,
    tenant: TenantId,
    now: i64,
}

/// What a creation grant is checked against: this server's creators, its Cloud Services
/// connection, and the keys, clock and network a services grant is verified with.
pub struct Caps<'a> {
    pub creators: &'a TenantCreators,
    pub services_url: Option<&'a str>,
    pub services: &'a Services,
    pub depot: &'a Depot,
    pub crypto: &'a SecretCrypto,
    pub entropy: &'a dyn Entropy,
    pub clock: &'a dyn Clock,
    pub issuers: &'a Issuers,
    pub egress: &'a dyn Egress,
}

impl ServicesGrant<'_> {
    /// Verifies the grant's signature with the Cloud Services keys its `kid` names,
    /// its claims, and that this server's creators accept its Mattrax account.
    pub async fn verify(self, caps: &Caps<'_>) -> Result<VerifiedGrant, GrantError> {
        let check = GrantCheck {
            audience: &self.audience,
            tenant: &self.tenant,
            now: self.now,
        };
        let grant = oidc::with_keys(
            caps.issuers,
            caps.egress,
            caps.clock.now(),
            mttx_egress::Policy::Trusted,
            self.services_url,
            |cached| verify_services_grant(self.token, &cached.keys, self.services_url, check),
            |error| matches!(error, GrantError::Untrusted),
        )
        .await?;
        let Creator::Account { subject, email } = grant.creator() else {
            return Err(GrantError::Malformed);
        };
        if caps.creators.allows_account(subject, email.as_deref()) {
            Ok(grant)
        } else {
            Err(GrantError::NotAllowed)
        }
    }
}

/// Decides the setup secret or the creation grant a request carries, from this
/// server's configuration, before any signature is verified.
pub async fn screen<'a>(
    caps: &Caps<'a>,
    grant: Option<&'a str>,
    setup_secret: Option<&str>,
    tenant: &TenantId,
) -> Screened<'a> {
    match (grant, setup_secret) {
        (None, Some(secret)) => match verify_secret(caps.creators, secret, tenant) {
            Ok(grant) => Screened::Accepted(grant),
            Err(error) => Screened::Refused(error),
        },
        (Some(token), None) => screen_services(caps, token, tenant).await,
        _ => Screened::Refused(GrantError::NoCredential),
    }
}

async fn screen_services<'a>(caps: &Caps<'a>, token: &'a str, tenant: &TenantId) -> Screened<'a> {
    let audience = match caps
        .services
        .server_key(caps.depot, caps.crypto, caps.entropy)
        .await
    {
        Ok(key) => key.fingerprint(),
        Err(error) => return Screened::Refused(GrantError::Internal(error)),
    };
    let Some(claims) = oidc::unverified_claims(token) else {
        return Screened::Refused(GrantError::Malformed);
    };
    let text = |name: &str| claims.get(name).and_then(Value::as_str);
    let Some(issuer) = text("iss") else {
        return Screened::Refused(GrantError::Malformed);
    };
    match screen_claims(
        caps.creators,
        caps.services_url,
        issuer,
        text("sub"),
        text("email"),
    ) {
        Ok(services_url) => Screened::Verify(ServicesGrant {
            token,
            services_url,
            audience,
            tenant: tenant.clone(),
            now: caps.clock.now().unix_timestamp(),
        }),
        Err(error) => Screened::Refused(error),
    }
}

/// Refuses a services grant from its issuer and account as they are claimed,
/// before any signature is checked, when this server's creators can't accept
/// it. Returns the services URL its signature must verify against otherwise.
/// A grant naming no account is left to verification to refuse.
fn screen_claims<'a>(
    creators: &TenantCreators,
    services_url: Option<&'a str>,
    issuer: &str,
    subject: Option<&str>,
    email: Option<&str>,
) -> Result<&'a str, GrantError> {
    let services_url = services_url
        .filter(|url| {
            creators.accepts_services_grants()
                && mttx_config_schema::normalise_issuer(issuer)
                    == mttx_config_schema::normalise_issuer(url)
        })
        .ok_or(GrantError::Untrusted)?;
    if !creators.services && creators.accounts.is_empty() {
        return Err(GrantError::NotAllowed);
    }
    let names_nobody = subject.is_none() && email.is_none();
    let named = creators
        .accounts
        .iter()
        .any(|account| account.matches(subject.unwrap_or_default(), email));
    if creators.services || names_nobody || named {
        Ok(services_url)
    } else {
        Err(GrantError::NotAllowed)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use p256::ecdsa::signature::Signer as _;
    use p256::ecdsa::{Signature, SigningKey};
    use serde_json::json;
    use sha2::{Digest as _, Sha256};

    const SERVICES: &str = "https://services.example.test";
    const NOW: i64 = 1_800_000_000;
    const SERVER_KEY: &str =
        "sha256:5f3a8d2c9b7e6f1a0d4c3b2a19087f6e5d4c3b2a19087f6e5d4c3b2a19087f6e";

    fn tenant(index: u8) -> TenantId {
        let ids = [
            "tnt_01ARZ3NDEKTSV4RRFFQ69G5FAV",
            "tnt_01BX5ZZKBKACTAV9WEVGEMMVRZ",
        ];
        TenantId::parse(ids[usize::from(index) % ids.len()]).unwrap()
    }

    fn signing_key(seed: u8) -> SigningKey {
        let bytes: [u8; 32] = Sha256::digest([seed, 0x5a]).into();
        SigningKey::from_slice(&bytes).unwrap()
    }

    fn sign(key: &SigningKey, header: &Value, claims: &Value) -> String {
        let input = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header.to_string()),
            URL_SAFE_NO_PAD.encode(claims.to_string())
        );
        let signature: Signature = key.sign(input.as_bytes());
        format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature.to_bytes()))
    }

    #[tear_pbt::test]
    fn a_setup_secret_is_accepted_exactly_when_its_hash_is_listed(
        listed: Vec<String>,
        presented: String,
        off: bool,
    ) {
        let mut creators = TenantCreators::default();
        for secret in &listed {
            let value = format!("secret:{}", SecretHash::of(secret).to_hex());
            let resolved = TenantCreators::resolve(Some(&value), false).unwrap();
            assert_eq!(resolved.secrets, vec![SecretHash::of(secret)]);
            creators.secrets.extend(resolved.secrets);
        }
        creators.off = off;
        let wanted = tenant(0);
        let outcome = verify_secret(&creators, &presented, &wanted);
        assert_eq!(
            outcome.is_ok(),
            !off && listed.contains(&presented),
            "{outcome:?}"
        );
        if let Ok(grant) = outcome {
            assert_eq!(grant.tenant(), &wanted);
            assert_eq!(
                grant.actor(""),
                Actor {
                    provider: SETUP_SECRET_PROVIDER.to_owned(),
                    subject: SecretHash::of(&presented).to_hex(),
                    email: None,
                }
            );
        }
    }

    #[tear_pbt::test]
    fn a_services_grant_is_accepted_exactly_for_a_verified_mattrax_account(
        names: (bool, bool, bool),
        account: (bool, bool, bool),
        audience: Option<bool>,
    ) {
        let (right_typ, right_iss, right_key) = names;
        let right_server = audience == Some(true);
        let (has_sub, has_email, verified) = account;
        let key = signing_key(9);
        let published = signing_key(if right_key { 9 } else { 10 });
        let point = published.verifying_key().to_sec1_point(false);
        let keys: CoreJsonWebKeySet = serde_json::from_value(json!({"keys": [{
            "kty": "EC",
            "crv": "P-256",
            "kid": "services-1",
            "x": URL_SAFE_NO_PAD.encode(point.x().unwrap()),
            "y": URL_SAFE_NO_PAD.encode(point.y().unwrap()),
        }]}))
        .unwrap();
        let wanted = tenant(0);
        let mut claims = json!({
            "iss": if right_iss { SERVICES } else { "https://evil.example.test" },
            "tenant_id": wanted.as_str(),
            "iat": NOW - 10,
            "exp": NOW + 290,
            "email_verified": verified,
        });
        if has_sub {
            claims["sub"] = json!("user-1");
        }
        if has_email {
            claims["email"] = json!("Ada@Example.test");
        }
        if let Some(right) = audience {
            claims["aud"] = json!(if right {
                SERVER_KEY
            } else {
                "https://mdm.example.test"
            });
        }
        let header = json!({
            "alg": "ES256",
            "typ": if right_typ { GRANT_TYPE } else { "JWT" },
            "kid": "services-1",
        });
        let token = sign(&key, &header, &claims);
        let check = GrantCheck {
            audience: SERVER_KEY,
            tenant: &wanted,
            now: NOW,
        };
        let outcome = verify_services_grant(&token, &keys, SERVICES, check);
        let should_accept =
            right_typ && right_iss && right_key && right_server && has_sub && has_email && verified;
        assert_eq!(outcome.is_ok(), should_accept, "{outcome:?}");
        if let Ok(grant) = outcome {
            let identity = format!("oidc:{SERVICES}#{SERVER_KEY}");
            assert_eq!(
                grant.actor(&identity),
                Actor {
                    provider: identity.clone(),
                    subject: "user-1".to_owned(),
                    email: Some(Email::parse("ada@example.test").unwrap()),
                }
            );
        }
    }

    const ACCOUNTS: [&str; 3] = ["ada@example.test", "bo@other.test", "cy@example.test"];

    fn entry(byte: u8) -> String {
        let account = ACCOUNTS[usize::from(byte / 8) % ACCOUNTS.len()];
        match byte % 8 {
            0 => "services".to_owned(),
            1 => "none".to_owned(),
            2 => String::new(),
            3 => format!("mattrax:email={}", account.to_ascii_uppercase()),
            4 => format!(
                "mattrax:email_domain={}",
                account.split('@').nth(1).unwrap()
            ),
            5 => format!("mattrax:subject=sub-{account}"),
            _ => format!("secret:{}", SecretHash::of(account).to_hex()),
        }
    }

    #[tear_pbt::test]
    fn creators_resolve_from_the_setting_and_decide_who_may_create(
        entries: Vec<u8>,
        services_on: bool,
        caller: (u8, bool),
    ) {
        let items: Vec<String> = entries.iter().map(|byte| entry(*byte)).collect();
        let listed: Vec<&String> = items.iter().filter(|item| !item.is_empty()).collect();
        let has_none = listed.iter().any(|item| *item == "none");
        let needs_services = listed
            .iter()
            .any(|item| *item == "services" || item.starts_with("mattrax:"));
        let secrets: Vec<&str> = entries
            .iter()
            .filter(|byte| *byte % 8 >= 6)
            .map(|byte| ACCOUNTS[usize::from(byte / 8) % ACCOUNTS.len()])
            .collect();
        let value = items.join(", ");
        let resolved = TenantCreators::resolve(Some(value.as_str()), services_on);
        let creators = match resolved {
            Err(_) => {
                assert!(
                    listed.is_empty()
                        || (has_none && listed.len() > 1)
                        || (!has_none && needs_services && !services_on)
                );
                return;
            }
            Ok(creators) => creators,
        };
        assert!(!listed.is_empty());
        assert!(!has_none || listed.len() == 1);
        assert!(services_on || !needs_services);
        assert_eq!(creators.secrets.len(), {
            let mut unique = secrets.clone();
            unique.sort_unstable();
            unique.dedup();
            unique.len()
        });
        let (pick, verified) = caller;
        let address = ACCOUNTS[usize::from(pick) % ACCOUNTS.len()];
        let subject = format!("sub-{address}");
        let email = verified.then_some(address);
        let named = listed.iter().any(|item| {
            item.eq_ignore_ascii_case(&format!("mattrax:email={address}")) && verified
                || **item
                    == format!(
                        "mattrax:email_domain={}",
                        address.split('@').nth(1).unwrap()
                    )
                    && verified
                || **item == format!("mattrax:subject={subject}")
        });
        let anyone = listed.iter().any(|item| *item == "services");
        assert_eq!(
            creators.allows_account(&subject, email),
            services_on && !has_none && (anyone || named)
        );
        assert_eq!(creators.is_off(), has_none);
        for account in ACCOUNTS {
            assert_eq!(
                creators.secret_matching(account).is_some(),
                secrets.contains(&account)
            );
        }
        assert_eq!(creators.services, anyone);
    }

    #[tear_pbt::test]
    fn a_services_grant_is_sent_for_verification_exactly_when_a_creator_entry_could_accept_it(
        entries: Vec<u8>,
        services_on: bool,
        named: Option<u8>,
    ) {
        let items: Vec<String> = entries.iter().map(|byte| entry(*byte)).collect();
        let value = items.join(", ");
        let Ok(creators) = TenantCreators::resolve(Some(value.as_str()), services_on) else {
            return;
        };
        let address = named.map(|pick| ACCOUNTS[usize::from(pick) % ACCOUNTS.len()]);
        let subject = address.map(|address| format!("sub-{address}"));
        let subject_text = subject.as_deref().unwrap_or_default();
        let outcome = screen_claims(
            &creators,
            Some(SERVICES),
            SERVICES,
            subject.as_deref(),
            address,
        );
        let could_accept = creators.accepts_services_grants()
            && (creators.services
                || (!creators.accounts.is_empty()
                    && (address.is_none()
                        || creators
                            .accounts
                            .iter()
                            .any(|account| account.matches(subject_text, address)))));
        assert_eq!(outcome.is_ok(), could_accept, "{outcome:?}");
    }

    #[tear_pbt::test]
    fn an_entry_of_no_known_kind_is_refused(entry: String, services_on: bool) {
        let entry = entry.trim();
        if entry.is_empty() || entry.contains(',') || entry == "services" || entry == "none" {
            return;
        }
        if !entry.starts_with("secret:") && !entry.starts_with("mattrax:") {
            assert!(TenantCreators::resolve(Some(entry), services_on).is_err());
        }
    }
}
