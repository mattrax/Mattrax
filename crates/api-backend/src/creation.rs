//! Who may create tenants (`MATTRAX_TENANT_CREATORS`), and the creation grants
//! `POST /tenants` carries: short-lived ES256 JWTs signed by an operator's
//! creator key or by Mattrax Cloud Services.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use jsonwebtoken::jwk::Jwk;
use jsonwebtoken::{Algorithm, DecodingKey, Header, Validation};
use mttx_domain::{Actor, Email, Permission, TenantId};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::oidc::{self, BearerError};
use crate::state::ApiState;

/// The JWT `typ` of a creation grant. ID tokens never carry it, so neither can stand in for the other.
pub const GRANT_TYPE: &str = "mattrax-tenant-grant+jwt";
/// The longest a grant may live, `exp - iat`.
pub const MAX_GRANT_LIFETIME_SECONDS: i64 = 600;
/// How far in the future a grant's `iat` may be, for clock skew.
pub const GRANT_CLOCK_LEEWAY_SECONDS: i64 = 60;
/// The provider a key grant's creator is recorded under.
pub const CREATOR_KEY_PROVIDER: &str = "creator-key";

/// An operator's P-256 public key that may sign key grants.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatorKey {
    /// Base64url (no padding) of SHA-256 over the 65-byte key.
    pub id: String,
    sec1: Vec<u8>,
}

impl CreatorKey {
    /// A key from its 65-byte uncompressed SEC1 point.
    pub fn from_sec1(sec1: &[u8]) -> Result<Self, String> {
        if sec1.len() != 65 || sec1[0] != 0x04 {
            return Err("a creator key must be a 65-byte uncompressed P-256 point".to_owned());
        }
        p256::PublicKey::from_sec1_bytes(sec1)
            .map_err(|_| "a creator key must be a point on P-256".to_owned())?;
        Ok(Self {
            id: key_id(sec1),
            sec1: sec1.to_vec(),
        })
    }

    fn decoding_key(&self) -> Result<DecodingKey, GrantError> {
        DecodingKey::from_ec_components(
            &URL_SAFE_NO_PAD.encode(&self.sec1[1..33]),
            &URL_SAFE_NO_PAD.encode(&self.sec1[33..65]),
        )
        .map_err(|_| GrantError::Untrusted)
    }
}

/// The key ID of a creator key: base64url (no padding) of SHA-256 over its 65 bytes.
pub fn key_id(sec1: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(sec1))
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
    /// `p256:...`: operator keys for key grants.
    pub keys: Vec<CreatorKey>,
    /// Whether Cloud Services is on, so its grants are checked at all.
    pub services_on: bool,
    /// `none`.
    pub off: bool,
}

const ENTRIES: &str = "`p256:<base64url key>`, `services`, `mattrax:email=<email>`, `mattrax:email_domain=<domain>`, `mattrax:subject=<sub>` or `none`";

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
                "MATTRAX_TENANT_CREATORS is required: a comma-separated list of {ENTRIES}. Mattrax Cloud sets `services`; an operator key comes from `mttx creator-key create`"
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
            } else if let Some(encoded) = item.strip_prefix("p256:") {
                let bytes = URL_SAFE_NO_PAD
                    .decode(encoded.trim_end_matches('='))
                    .map_err(|_| {
                        format!("MATTRAX_TENANT_CREATORS key `{item}` is not base64url")
                    })?;
                let key = CreatorKey::from_sec1(&bytes)
                    .map_err(|error| format!("MATTRAX_TENANT_CREATORS `{item}`: {error}"))?;
                if !creators.keys.contains(&key) {
                    creators.keys.push(key);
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
        self.off || (!self.services_on && self.keys.is_empty())
    }

    /// Whether Cloud Services grants are checked: Cloud Services is on and creation isn't
    /// off. Each grant is then accepted or refused by `allows_account`.
    pub fn accepts_services_grants(&self) -> bool {
        self.services_on && !self.off
    }

    /// Whether the Mattrax account a verified Cloud Services grant names may create a
    /// tenant: `services`, a `mattrax:` entry that names it, or `tenants:write` on an
    /// existing tenant of this server.
    pub fn allows_account(
        &self,
        subject: &str,
        email: Option<&str>,
        holds_tenants_write: bool,
    ) -> bool {
        self.accepts_services_grants()
            && (self.services
                || holds_tenants_write
                || self
                    .accounts
                    .iter()
                    .any(|account| account.matches(subject, email)))
    }

    /// The key IDs, which `GET /api/v1/health` reports.
    pub fn key_ids(&self) -> Vec<String> {
        self.keys.iter().map(|key| key.id.clone()).collect()
    }
}

/// Who a verified grant says is creating the tenant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Creator {
    /// An operator's creator key, by key ID.
    Key { id: String },
    /// A Mattrax account, as Cloud Services asserted it.
    Account {
        subject: String,
        email: Option<String>,
    },
}

/// A creation grant that verified for one tenant on this server. Only the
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

    /// The creator as the tenant records it. A Mattrax account is recorded
    /// under `mattrax_identity`, the identity key of the `mattrax` provider.
    pub fn actor(&self, mattrax_identity: &str) -> Actor {
        match &self.creator {
            Creator::Key { id } => Actor {
                provider: CREATOR_KEY_PROVIDER.to_owned(),
                subject: id.clone(),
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
    /// The server's public origin.
    pub audience: &'a str,
    pub tenant: &'a TenantId,
    /// Unix seconds.
    pub now: i64,
}

fn grant_header(token: &str) -> Result<Header, GrantError> {
    let header = jsonwebtoken::decode_header(token).map_err(|_| GrantError::Malformed)?;
    if header.alg != Algorithm::ES256 {
        return Err(GrantError::Malformed);
    }
    Ok(header)
}

fn signed_claims(
    token: &str,
    key: &DecodingKey,
    issuer: &str,
    audience: &str,
) -> Result<Value, GrantError> {
    let mut validation = Validation::new(Algorithm::ES256);
    validation.set_issuer(&[issuer]);
    validation.set_audience(&[audience]);
    validation.set_required_spec_claims(&["exp", "iss", "aud"]);
    validation.leeway = 0;
    validation.validate_exp = false;
    jsonwebtoken::decode::<Value>(token, key, &validation)
        .map(|data| data.claims)
        .map_err(|error| match error.kind() {
            jsonwebtoken::errors::ErrorKind::InvalidSignature
            | jsonwebtoken::errors::ErrorKind::InvalidEcdsaKey => GrantError::Untrusted,
            jsonwebtoken::errors::ErrorKind::InvalidIssuer => GrantError::Invalid("wrong issuer"),
            jsonwebtoken::errors::ErrorKind::InvalidAudience => {
                GrantError::Invalid("not for this server")
            }
            _ => GrantError::Malformed,
        })
}

/// The rules every grant shares once its signature verified: its `typ`, its
/// lifetime, that it hasn't expired, and the tenant it names.
fn check_claims(header: &Header, claims: &Value, check: GrantCheck<'_>) -> Result<(), GrantError> {
    if header.typ.as_deref() != Some(GRANT_TYPE) {
        return Err(GrantError::Invalid("not a creation grant"));
    }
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

/// Verifies a key grant against the configured creator keys: `kid` names the
/// key, and `iss` is `key:<kid>`.
pub fn verify_key_grant(
    token: &str,
    keys: &[CreatorKey],
    check: GrantCheck<'_>,
) -> Result<VerifiedGrant, GrantError> {
    let header = grant_header(token)?;
    let kid = header.kid.as_deref().ok_or(GrantError::Untrusted)?;
    let key = keys
        .iter()
        .find(|key| key.id == kid)
        .ok_or(GrantError::Untrusted)?;
    let claims = signed_claims(
        token,
        &key.decoding_key()?,
        &format!("key:{}", key.id),
        check.audience,
    )?;
    check_claims(&header, &claims, check)?;
    Ok(VerifiedGrant {
        tenant: check.tenant.clone(),
        creator: Creator::Key { id: key.id.clone() },
    })
}

/// Verifies a services grant with the Cloud Services key its `kid` named:
/// `iss` is `issuer`, `server_key` is this server's key ID, and it names a
/// Mattrax account with a verified email.
pub fn verify_services_grant(
    token: &str,
    jwk: &Jwk,
    issuer: &str,
    server_key: &str,
    check: GrantCheck<'_>,
) -> Result<VerifiedGrant, GrantError> {
    let header = grant_header(token)?;
    let key = DecodingKey::from_jwk(jwk).map_err(|_| GrantError::Untrusted)?;
    let claims = signed_claims(token, &key, issuer, check.audience)?;
    check_claims(&header, &claims, check)?;
    if claims.get("server_key").and_then(Value::as_str) != Some(server_key) {
        return Err(GrantError::Invalid("for a different server key"));
    }
    let subject = claims
        .get("sub")
        .and_then(Value::as_str)
        .filter(|subject| !subject.is_empty())
        .ok_or(GrantError::Invalid("no Mattrax account"))?;
    let email = claims
        .get("email")
        .and_then(Value::as_str)
        .ok_or(GrantError::Invalid("no email"))?;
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

/// Verifies a creation grant for `tenant` with the creators this server trusts.
pub async fn verify(
    state: &ApiState,
    token: &str,
    tenant: &TenantId,
) -> Result<VerifiedGrant, GrantError> {
    let check = GrantCheck {
        audience: state.base_url(),
        tenant,
        now: state.now().unix_timestamp(),
    };
    let creators = &state.tenant_creators;
    let issuer = oidc::unverified_issuer(token).ok_or(GrantError::Malformed)?;
    if issuer.starts_with("key:") {
        return verify_key_grant(token, &creators.keys, check);
    }
    let services_url = match state.services_url() {
        Some(url)
            if creators.accepts_services_grants()
                && mttx_config_schema::normalise_issuer(&issuer)
                    == mttx_config_schema::normalise_issuer(url) =>
        {
            url
        }
        _ => return Err(GrantError::Untrusted),
    };
    let header = grant_header(token)?;
    let jwk = oidc::issuer_key(
        &state.issuers,
        &*state.egress,
        state.now(),
        mttx_egress::Policy::Trusted,
        services_url,
        header.kid.as_deref(),
        header.alg,
    )
    .await
    .map_err(|error| match error {
        BearerError::Unreachable(message) => GrantError::Unreachable(message),
        BearerError::Malformed => GrantError::Malformed,
        BearerError::NoKey | BearerError::Invalid => GrantError::Untrusted,
    })?;
    let server_key = crate::services::server_key(state)
        .await
        .map_err(GrantError::Internal)?
        .fingerprint();
    let grant = verify_services_grant(token, &jwk, services_url, &server_key, check)?;
    let Creator::Account { subject, email } = grant.creator() else {
        return Err(GrantError::Malformed);
    };
    if creators.allows_account(subject, email.as_deref(), false)
        || creators.allows_account(
            subject,
            email.as_deref(),
            holds_tenants_write(state, subject, email.as_deref()).await?,
        )
    {
        Ok(grant)
    } else {
        Err(GrantError::NotAllowed)
    }
}

async fn holds_tenants_write(
    state: &ApiState,
    subject: &str,
    email: Option<&str>,
) -> Result<bool, GrantError> {
    let request = mttx_services_sdk::AccessRequest {
        account: mttx_services_sdk::Account {
            sub: subject.to_owned(),
            email: email.unwrap_or_default().to_owned(),
            email_verified: email.is_some(),
            name: None,
        },
    };
    let reply = crate::services::access(state, &request)
        .await
        .map_err(GrantError::Internal)?;
    Ok(reply.tenants.iter().any(|tenant| {
        tenant
            .permissions
            .iter()
            .any(|permission| permission == Permission::TenantsWrite.name())
    }))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use p256::ecdsa::signature::Signer as _;
    use p256::ecdsa::{Signature, SigningKey};
    use serde_json::json;

    const AUDIENCE: &str = "https://mdm.example.test";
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

    fn public(key: &SigningKey) -> Vec<u8> {
        key.verifying_key().to_sec1_point(false).as_bytes().to_vec()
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
    fn a_key_grant_is_accepted_exactly_when_every_rule_holds(
        keys: (u8, u8),
        names: (bool, bool, bool, bool),
        times: (u16, u16),
        tenants: (u8, u8),
    ) {
        let (signer, trusted) = (keys.0 % 3, keys.1 % 3);
        let (right_typ, right_kid, right_iss, right_aud) = names;
        let signer_key = signing_key(signer);
        let trusted_keys = vec![CreatorKey::from_sec1(&public(&signing_key(trusted))).unwrap()];
        let signer_id = key_id(&public(&signer_key));
        let header = json!({
            "alg": "ES256",
            "typ": if right_typ { GRANT_TYPE } else { "JWT" },
            "kid": if right_kid { signer_id.clone() } else { key_id(b"another key") },
        });
        let lifetime = i64::from(times.0 % 1400) - 200;
        let iat = NOW + 200 - i64::from(times.1 % 1400);
        let claims = json!({
            "iss": if right_iss { format!("key:{signer_id}") } else { format!("key:{}", key_id(b"x")) },
            "aud": if right_aud { AUDIENCE } else { "https://other.example.test" },
            "tenant_id": tenant(tenants.0).as_str(),
            "iat": iat,
            "exp": iat + lifetime,
        });
        let token = sign(&signer_key, &header, &claims);
        let wanted = tenant(tenants.1);
        let check = GrantCheck {
            audience: AUDIENCE,
            tenant: &wanted,
            now: NOW,
        };
        let should_accept = signer == trusted
            && right_kid
            && right_typ
            && right_iss
            && right_aud
            && lifetime > 0
            && lifetime <= MAX_GRANT_LIFETIME_SECONDS
            && iat <= NOW + GRANT_CLOCK_LEEWAY_SECONDS
            && iat + lifetime > NOW
            && tenant(tenants.0) == wanted;
        let outcome = verify_key_grant(&token, &trusted_keys, check);
        assert_eq!(outcome.is_ok(), should_accept, "{outcome:?}");
        if let Ok(grant) = outcome {
            assert_eq!(grant.tenant(), &wanted);
            assert_eq!(
                grant.creator(),
                &Creator::Key {
                    id: trusted_keys[0].id.clone()
                }
            );
        }
    }

    #[tear_pbt::test]
    fn a_services_grant_is_accepted_exactly_for_a_verified_mattrax_account(
        names: (bool, bool, bool),
        account: (bool, bool, bool),
        server_key: Option<bool>,
    ) {
        let (right_typ, right_iss, right_key) = names;
        let right_server = server_key == Some(true);
        let (has_sub, has_email, verified) = account;
        let key = signing_key(9);
        let published = signing_key(if right_key { 9 } else { 10 });
        let point = published.verifying_key().to_sec1_point(false);
        let jwk: Jwk = serde_json::from_value(json!({
            "kty": "EC",
            "crv": "P-256",
            "kid": "services-1",
            "x": URL_SAFE_NO_PAD.encode(point.x().unwrap()),
            "y": URL_SAFE_NO_PAD.encode(point.y().unwrap()),
        }))
        .unwrap();
        let wanted = tenant(0);
        let mut claims = json!({
            "iss": if right_iss { SERVICES } else { "https://evil.example.test" },
            "aud": AUDIENCE,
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
        if let Some(right) = server_key {
            claims["server_key"] = json!(if right { SERVER_KEY } else { "sha256:00" });
        }
        let header = json!({
            "alg": "ES256",
            "typ": if right_typ { GRANT_TYPE } else { "JWT" },
            "kid": "services-1",
        });
        let token = sign(&key, &header, &claims);
        let check = GrantCheck {
            audience: AUDIENCE,
            tenant: &wanted,
            now: NOW,
        };
        let outcome = verify_services_grant(&token, &jwk, SERVICES, SERVER_KEY, check);
        let should_accept =
            right_typ && right_iss && right_key && right_server && has_sub && has_email && verified;
        assert_eq!(outcome.is_ok(), should_accept, "{outcome:?}");
        if let Ok(grant) = outcome {
            let identity = format!("oidc:{SERVICES}#{AUDIENCE}");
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
            _ => format!(
                "p256:{}",
                URL_SAFE_NO_PAD.encode(public(&signing_key(byte / 8)))
            ),
        }
    }

    #[tear_pbt::test]
    fn creators_resolve_from_the_setting_and_decide_who_may_create(
        entries: Vec<u8>,
        services_on: bool,
        caller: (u8, bool, bool),
    ) {
        let items: Vec<String> = entries.iter().map(|byte| entry(*byte)).collect();
        let listed: Vec<&String> = items.iter().filter(|item| !item.is_empty()).collect();
        let has_none = listed.iter().any(|item| *item == "none");
        let needs_services = listed
            .iter()
            .any(|item| *item == "services" || item.starts_with("mattrax:"));
        let key_ids: Vec<String> = entries
            .iter()
            .filter(|byte| *byte % 8 >= 6)
            .map(|byte| key_id(&public(&signing_key(byte / 8))))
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
        assert_eq!(creators.key_ids().len(), {
            let mut unique = key_ids.clone();
            unique.sort();
            unique.dedup();
            unique.len()
        });
        assert!(creators.key_ids().iter().all(|id| key_ids.contains(id)));
        let (pick, verified, holds_tenants_write) = caller;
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
            creators.allows_account(&subject, email, holds_tenants_write),
            services_on && !has_none && (anyone || named || holds_tenants_write)
        );
        assert_eq!(
            creators.is_off(),
            has_none || (!services_on && key_ids.is_empty())
        );
        assert_eq!(creators.services, anyone);
    }

    #[tear_pbt::test]
    fn an_entry_of_no_known_kind_is_refused(entry: String, services_on: bool) {
        let entry = entry.trim();
        if entry.is_empty() || entry.contains(',') || entry == "services" || entry == "none" {
            return;
        }
        if !entry.starts_with("p256:") && !entry.starts_with("mattrax:") {
            assert!(TenantCreators::resolve(Some(entry), services_on).is_err());
        }
    }
}
